use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ardia_app::boot::{DRAIN_TIMEOUT_EXIT, DrainBudget, QUIT_DRAIN, SESSION_END_DRAIN};
use ardia_app::coordinator::{AppCoordinator, CoordinatorConfig};
use ardia_app::sync_engine::ui_bridge;
use ardia_engine::{BrowserEngine, MockBrowserEngine};
use ardia_state::actions::{Action, NewTab};
use ardia_state::persistence::session::LoadOptions;
use ardia_state::windows::WindowKind;
use ardia_state::{BrowserStore, DataDir};

const SCENARIO: &str = "ARDIA_SHUTDOWN_SCENARIO";
const DIR: &str = "ARDIA_SHUTDOWN_DIR";
const DRAINING: &str = "draining";
const MARGIN: Duration = Duration::from_millis(1500);
const CHILD_LIMIT: Duration = Duration::from_secs(40);
const LATE_TAB: &str = "https://queued-before-the-quit.example/";

fn open(dir: &Path, sync: bool) -> (Arc<BrowserStore>, Arc<AppCoordinator>) {
    let (store, _) = BrowserStore::open(DataDir::new(dir), LoadOptions::default()).unwrap();
    let store = Arc::new(store);
    let engine: Arc<dyn BrowserEngine> = Arc::new(MockBrowserEngine::started());
    let config = if sync {
        CoordinatorConfig {
            data_dir: Some(dir.to_path_buf()),
            scratch: true,
            ..CoordinatorConfig::default()
        }
    } else {
        CoordinatorConfig::default()
    };
    let app = AppCoordinator::new(store.clone(), engine, config);
    app.start();
    app.pump();
    (store, app)
}

fn queue_a_tab(store: &BrowserStore) {
    let window = store
        .dispatch(Action::OpenWindow {
            kind: WindowKind::Main,
            profile: None,
            url: None,
            frame: None,
        })
        .unwrap()
        .window
        .unwrap();
    store
        .dispatch(Action::NewTab {
            window,
            tab: NewTab {
                url: Some(LATE_TAB.into()),
                ..NewTab::default()
            },
        })
        .unwrap();
}

fn budget_named(name: &str) -> DrainBudget {
    if name.ends_with("session-end") {
        SESSION_END_DRAIN
    } else {
        QUIT_DRAIN
    }
}

fn announce_and_drain(app: &Arc<AppCoordinator>, budget: DrainBudget) -> ! {
    println!("{DRAINING}");
    ardia_app::boot::shut_down_or_exit(app, budget);
    println!("drained");
    std::process::exit(0)
}

fn stalled_store(dir: &Path, budget: DrainBudget) -> ! {
    let (store, app) = open(dir, false);
    let (reached, _resume) = ardia_state::persistence::pause_next_admitted_rename_in(dir);
    queue_a_tab(&store);
    std::thread::spawn(move || store.flush(Duration::from_secs(30)));
    reached
        .recv_timeout(Duration::from_secs(10))
        .expect("the save was admitted and reached its rename");
    announce_and_drain(&app, budget)
}

fn stalled_sync(dir: &Path, budget: DrainBudget) -> ! {
    std::fs::write(
        dir.join("sync.json"),
        r#"{"v": 1, "enabled": false, "deviceId": "dev"}"#,
    )
    .unwrap();
    let (store, app) = open(dir, true);
    let ready = Instant::now() + Duration::from_secs(20);
    while ui_bridge::running(&app).is_none() {
        assert!(Instant::now() < ready, "sync never started");
        app.pump();
        std::thread::sleep(Duration::from_millis(5));
    }
    queue_a_tab(&store);
    app.pump();
    let engine = ui_bridge::running(&app).unwrap();
    let (held, holding) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        engine.edit_doc(|_, _| {
            let _ = held.send(());
            std::thread::sleep(Duration::from_secs(60));
            false
        })
    });
    holding.recv_timeout(Duration::from_secs(10)).unwrap();
    announce_and_drain(&app, budget)
}

#[cfg(windows)]
mod library_exit_code {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows_sys::Win32::Storage::FileSystem::WriteFile;
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_OUTPUT_HANDLE};
    use windows_sys::Win32::System::SystemServices::DLL_PROCESS_DETACH;

    pub const RAN: &str = "library exit code ran";
    static WATCHED: AtomicBool = AtomicBool::new(false);

    #[used]
    #[unsafe(link_section = ".CRT$XLC")]
    static AT_PROCESS_DETACH: unsafe extern "system" fn(*mut c_void, u32, *mut c_void) = note;

    unsafe extern "system" fn note(_: *mut c_void, reason: u32, _: *mut c_void) {
        if reason != DLL_PROCESS_DETACH || !WATCHED.load(Ordering::Acquire) {
            return;
        }
        let mut written = 0;
        unsafe {
            WriteFile(
                GetStdHandle(STD_OUTPUT_HANDLE),
                RAN.as_ptr(),
                RAN.len() as u32,
                &mut written,
                std::ptr::null_mut(),
            )
        };
    }

    pub fn watch() {
        WATCHED.store(true, Ordering::Release);
    }
}

#[cfg(windows)]
#[test]
fn library_exit_scenario_in_a_child_process() {
    let Ok(scenario) = std::env::var(SCENARIO) else {
        return;
    };
    library_exit_code::watch();
    if scenario == "leaves-normally" {
        std::process::exit(DRAIN_TIMEOUT_EXIT);
    }
    let _deadline = ardia_app::boot::arm_shutdown_watchdog(DrainBudget {
        total: Duration::from_millis(50),
        ..QUIT_DRAIN
    });
    std::thread::sleep(CHILD_LIMIT);
    std::process::exit(0)
}

#[cfg(windows)]
#[test]
fn a_quit_ended_by_its_time_limit_runs_no_library_exit_code() {
    for (scenario, runs) in [("leaves-normally", true), ("runs-out-of-time", false)] {
        let ended = Command::new(std::env::current_exe().unwrap())
            .args([
                "shutdown_exit::library_exit_scenario_in_a_child_process",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(SCENARIO, scenario)
            .stderr(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(ended.status.code(), Some(DRAIN_TIMEOUT_EXIT), "{scenario}");
        let said = String::from_utf8_lossy(&ended.stdout);
        assert_eq!(said.contains(library_exit_code::RAN), runs, "{scenario}");
    }
}

fn stalled_before_the_worker(budget: DrainBudget) -> ! {
    let _deadline = ardia_app::boot::arm_shutdown_watchdog(budget);
    println!("{DRAINING}");
    std::thread::sleep(Duration::from_secs(60));
    println!("drained");
    std::process::exit(0)
}

fn healthy_quit(dir: &Path, budget: DrainBudget) -> ! {
    let (store, app) = open(dir, false);
    queue_a_tab(&store);
    println!("{DRAINING}");
    let started = Instant::now();
    ardia_app::boot::shut_down_or_exit(&app, budget);
    println!("drained in {:?}", started.elapsed());
    std::thread::sleep(budget.total + Duration::from_millis(500));
    std::process::exit(0)
}

fn failing_session_save(dir: &Path, budget: DrainBudget) -> ! {
    let (store, app) = open(dir, false);
    assert!(store.flush(Duration::from_secs(5)));
    let session = dir.join("session.json");
    let _ = std::fs::remove_file(&session);
    std::fs::create_dir_all(session.join("in-the-way")).unwrap();
    queue_a_tab(&store);
    println!("{DRAINING}");
    ardia_app::boot::shut_down_or_exit(&app, budget);
    println!("drained");
    std::thread::sleep(budget.total + Duration::from_millis(500));
    std::process::exit(0)
}

#[test]
fn shutdown_scenario_in_a_child_process() {
    let Ok(scenario) = std::env::var(SCENARIO) else {
        return;
    };
    let dir = PathBuf::from(std::env::var(DIR).unwrap());
    let budget = budget_named(&scenario);
    if scenario.starts_with("store") {
        stalled_store(&dir, budget);
    } else if scenario.starts_with("before-worker") {
        stalled_before_the_worker(budget);
    } else if scenario.starts_with("healthy") {
        healthy_quit(&dir, budget);
    } else if scenario.starts_with("failing-save") {
        failing_session_save(&dir, budget);
    } else {
        stalled_sync(&dir, budget);
    }
}

fn run_child(scenario: &str, dir: &Path) -> (Option<i32>, Duration) {
    let limit = Instant::now() + CHILD_LIMIT;
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "shutdown_exit::shutdown_scenario_in_a_child_process",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(SCENARIO, scenario)
        .env(DIR, dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let output = child.stdout.take().unwrap();
    let (drained_tx, drained_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if line.trim_end().ends_with(DRAINING) {
                let _ = drained_tx.send(Instant::now());
            }
        }
    });
    let mut started = None;
    let status = loop {
        if started.is_none() {
            started = drained_rx.try_recv().ok();
        }
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the {scenario} child was still running {CHILD_LIMIT:?} after it was started");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let started = started
        .or_else(|| drained_rx.recv_timeout(Duration::from_secs(1)).ok())
        .expect("the child reached its drain");
    (status.code(), started.elapsed())
}

fn assert_exits_on_time(scenario: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let (code, took) = run_child(scenario, dir.path());
    let budget = budget_named(scenario).total;
    assert_eq!(
        code,
        Some(DRAIN_TIMEOUT_EXIT),
        "{scenario} ended with {code:?}"
    );
    assert!(
        took >= budget.saturating_sub(Duration::from_millis(100)) && took <= budget + MARGIN,
        "{scenario} ended {took:?} after its drain began; its budget is {budget:?}"
    );
    dir
}

#[test]
fn a_save_stuck_after_admission_ends_a_quit_with_exit_7_on_time() {
    assert_exits_on_time("store-quit");
}

#[test]
fn a_save_stuck_after_admission_ends_a_logout_with_exit_7_on_time() {
    assert_exits_on_time("store-session-end");
}

#[test]
fn stalled_sync_ends_the_quit_on_time_and_the_session_is_saved_anyway() {
    let dir = assert_exits_on_time("sync-quit");
    let session = std::fs::read_to_string(dir.path().join("session.json")).unwrap();
    assert!(
        session.contains(LATE_TAB),
        "the session store wasn't saved while sync was stuck"
    );
}

#[test]
fn a_stall_after_the_watchdog_is_armed_but_before_the_drain_starts_ends_on_time() {
    assert_exits_on_time("before-worker-quit");
}

#[test]
fn a_healthy_quit_with_the_watchdog_armed_saves_and_is_never_cut_short() {
    let dir = tempfile::tempdir().unwrap();
    let (code, took) = run_child("healthy-quit", dir.path());
    assert_eq!(code, Some(0), "a healthy quit ended with {code:?}");
    assert!(
        took >= QUIT_DRAIN.total,
        "the child outlived its deadline: {took:?}"
    );
    let session = std::fs::read_to_string(dir.path().join("session.json")).unwrap();
    assert!(
        session.contains(LATE_TAB),
        "the healthy quit didn't save the tab"
    );
}

#[test]
fn a_write_that_finishes_but_fails_still_lets_the_quit_end_with_exit_0() {
    let dir = tempfile::tempdir().unwrap();
    let (code, took) = run_child("failing-save-quit", dir.path());
    assert_eq!(
        code,
        Some(0),
        "a failed but finished save ended the quit with {code:?}"
    );
    assert!(
        took >= QUIT_DRAIN.total,
        "the watchdog cut a settled drain short: {took:?}"
    );
}
