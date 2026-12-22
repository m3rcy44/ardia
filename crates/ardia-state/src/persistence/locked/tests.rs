use super::*;
use crate::persistence::DataDir;
use crate::persistence::session::{
    BACKUP_EVERY_MS, LoadOptions, Loaded, SESSION, SessionData, SessionSource, load,
};
use parking_lot::Mutex;
use serde_json::json;
use std::fs;

const NOW: i64 = 1_795_656_501_578;
const BACKUP: &str = "session-backup-1.json";
const RECOVERY: &str = "session-recovery.json";

type Release = Box<dyn FnOnce() + Send>;
type Lock = fn(&Path) -> Release;

#[cfg(windows)]
fn whole_file(path: &Path) -> Release {
    use std::os::windows::fs::OpenOptionsExt;
    let mut options = fs::OpenOptions::new();
    let file = options.read(true).share_mode(0).open(path).unwrap();
    Box::new(move || drop(file))
}

#[cfg(windows)]
fn every_byte(path: &Path) -> Release {
    let file = File::open(path).unwrap();
    file.lock().unwrap();
    Box::new(move || file.unlock().unwrap())
}

#[cfg(windows)]
const LOCKS: [(Lock, i32); 2] = [(whole_file, 32), (every_byte, 33)];
#[cfg(windows)]
const HELD: fn(&io::Error) -> bool = platform::held_by_another_program;

#[cfg(unix)]
fn no_access(path: &Path) -> Release {
    use std::os::unix::fs::PermissionsExt;
    let set = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    set(path, 0o000);
    let path = path.to_path_buf();
    Box::new(move || set(&path, 0o600))
}

#[cfg(unix)]
const LOCKS: [(Lock, i32); 1] = [(no_access, libc::EACCES)];
#[cfg(unix)]
const HELD: fn(&io::Error) -> bool = |e| e.kind() == io::ErrorKind::PermissionDenied;

fn session(name: &str) -> String {
    json!({
        "version": 11,
        "profiles": {"default": {"id": "default", "name": "Personal", "color": "plum", "createdAt": 0}},
        "profileOrder": ["default"],
        "windows": [{
            "id": "w1",
            "kind": "main",
            "profileId": "default",
            "tabIds": ["t1"],
            "activeTabIds": {"default": "t1"},
            "createdAt": 1,
        }],
        "windowOrder": ["w1"],
        "tabs": [{
            "id": "t1",
            "windowId": "w1",
            "profileId": "default",
            "url": format!("https://{name}.example/"),
            "title": name,
            "page": {"kind": "idle"},
            "createdAt": 1,
            "lastActiveAt": 2,
        }],
    })
    .to_string()
}

fn backup(name: &str) -> String {
    let at = NOW - BACKUP_EVERY_MS / 2;
    format!("{{\"backupAt\":{at},\"session\":{}}}", session(name))
}

struct Locked {
    _dir: tempfile::TempDir,
    data: DataDir,
    release: Arc<Mutex<Option<Release>>>,
    pauses: Arc<Mutex<Vec<Duration>>>,
}

fn locked(files: &[(&str, &str)], name: &str, lock: (Lock, i32), released_at: usize) -> Locked {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        fs::write(dir.path().join(name), text).unwrap();
    }
    let path = dir.path().join(name);
    let release = Arc::new(Mutex::new(Some((lock.0)(&path))));
    assert_eq!(fs::read(&path).unwrap_err().raw_os_error(), Some(lock.1));
    let pauses = Arc::new(Mutex::new(Vec::new()));
    let mut data = DataDir::new(dir.path());
    let (held, seen) = (Arc::clone(&release), Arc::clone(&pauses));
    data.locks = LockWait {
        held: HELD,
        pause: Arc::new(move |pause| {
            let mut seen = seen.lock();
            seen.push(pause);
            if seen.len() == released_at
                && let Some(release) = held.lock().take()
            {
                release();
            }
        }),
    };
    Locked {
        _dir: dir,
        data,
        release,
        pauses,
    }
}

fn open(data: &DataDir) -> (String, Loaded<SessionData>) {
    let loaded = load(data, LoadOptions::default(), NOW, |data| (data, 0));
    assert_eq!(loaded.report.dropped_rows, 0);
    let url = loaded.value.tabs.values().next().unwrap().url.clone();
    (url, loaded)
}

#[test]
fn a_session_locked_for_a_moment_still_opens_and_is_not_replaced() {
    let (newest, older) = (session("newest"), backup("older"));
    let files = [(SESSION, newest.as_str()), (BACKUP, older.as_str())];
    for lock in LOCKS {
        for released_at in [1, PAUSES / 2, PAUSES] {
            let locked = locked(&files, SESSION, lock, released_at);
            let (url, mut loaded) = open(&locked.data);
            assert_eq!(url, "https://newest.example/");
            assert_eq!(loaded.report.source, SessionSource::Primary);
            assert_eq!(locked.pauses.lock().len(), released_at);
            loaded.files.save(&session("next"), NOW).unwrap();
            assert!(locked.data.list("session-unreadable-").is_empty());
        }
    }
}

#[test]
fn a_lock_that_outlasts_the_wait_opens_the_backup_and_keeps_the_session_aside() {
    let (newest, older) = (session("newest"), backup("older"));
    let files = [(SESSION, newest.as_str()), (BACKUP, older.as_str())];
    for lock in LOCKS {
        let locked = locked(&files, SESSION, lock, usize::MAX);
        let (url, mut loaded) = open(&locked.data);
        assert_eq!(url, "https://older.example/");
        assert_eq!(loaded.report.problem, Some("unreadable"));
        let waited: Duration = locked.pauses.lock().iter().sum();
        assert_eq!(waited, Duration::from_secs(1));
        assert!(loaded.files.save(&session("next"), NOW).is_err());
        locked.release.lock().take().unwrap()();
        loaded.files.save(&session("next"), NOW).unwrap();
        let aside = locked.data.list("session-unreadable-");
        assert_eq!(aside.len(), 1);
        let kept = locked.data.read(&aside[0], newest.len()).unwrap();
        assert_eq!(kept, Some(newest.clone().into_bytes()));
    }
}

#[test]
fn backups_and_the_recovery_file_wait_out_a_lock_too() {
    let (recovery, older) = (session("recovery"), backup("older"));
    for lock in LOCKS {
        for (name, text) in [(RECOVERY, &recovery), (BACKUP, &older)] {
            let files = [(SESSION, "{ cut"), (name, text.as_str())];
            let locked = locked(&files, name, lock, 2);
            let (_, loaded) = open(&locked.data);
            assert!(
                matches!(&loaded.report.source, SessionSource::Backup { name: opened, .. } if opened == name)
            );
            assert_eq!(locked.pauses.lock().len(), 2);
        }
    }
}

#[test]
fn only_a_windows_lock_is_waited_out() {
    let wait = LockWait {
        held: platform::held_by_another_program,
        pause: Arc::new(|_| {}),
    };
    for code in 0..2000 {
        let mut attempts = 0;
        let outcome = wait.retry(|| {
            attempts += 1;
            Err::<(), _>(io::Error::from_raw_os_error(code))
        });
        assert_eq!(outcome.unwrap_err().raw_os_error(), Some(code));
        let waits = cfg!(windows) && matches!(code, 32 | 33);
        assert_eq!(attempts, if waits { PAUSES + 1 } else { 1 }, "error {code}");
    }
}
