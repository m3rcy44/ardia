use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::busy_tabs::CpuReading;
use crate::child_cpu::{argv_of, is_gpu_command, is_renderer_command};

#[derive(Clone, Copy)]
struct Branch {
    parent: i32,
    started: Option<(u64, u64)>,
    depth: u8,
}

const PROC_PPID_ONLY: u32 = 6;
const MAX_CHILDREN: usize = 1024;
const STOP_ASKING_AFTER: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Page,
    Other,
    Unread { since: Instant },
}

#[derive(Clone, Copy)]
struct Known {
    started: u64,
    bsd_started: (u64, u64),
    kind: Kind,
}

fn kind_of(before: Option<Kind>, now: Instant, read: impl FnOnce() -> Option<String>) -> Kind {
    let since = match before {
        Some(Kind::Unread { since }) => since,
        Some(settled) => return settled,
        None => now,
    };
    match read() {
        Some(line) if is_renderer_command(&line) => Kind::Page,
        Some(_) => Kind::Other,
        None if now.saturating_duration_since(since) >= STOP_ASKING_AFTER => Kind::Other,
        None => Kind::Unread { since },
    }
}

#[derive(Clone, Copy)]
struct BsdInfo {
    ppid: i32,
    started: (u64, u64),
}

fn known() -> &'static Mutex<HashMap<i32, Known>> {
    static KNOWN: OnceLock<Mutex<HashMap<i32, Known>>> = OnceLock::new();
    KNOWN.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Clone)]
struct KnownGpu {
    started: (u64, u64),
    argv: Option<Vec<String>>,
}

fn known_gpu() -> &'static Mutex<HashMap<i32, KnownGpu>> {
    static KNOWN_GPU: OnceLock<Mutex<HashMap<i32, KnownGpu>>> = OnceLock::new();
    KNOWN_GPU.get_or_init(|| Mutex::new(HashMap::new()))
}

#[repr(C)]
struct Timebase {
    numer: u32,
    denom: u32,
}

unsafe extern "C" {
    fn mach_timebase_info(info: *mut Timebase) -> i32;
}

fn ticks_to_nanos() -> f64 {
    static RATIO: OnceLock<f64> = OnceLock::new();
    *RATIO.get_or_init(|| {
        let mut info = Timebase { numer: 0, denom: 0 };
        let read = unsafe { mach_timebase_info(&mut info) };
        if read != 0 || info.denom == 0 {
            1.0
        } else {
            f64::from(info.numer) / f64::from(info.denom)
        }
    })
}

fn rusage(pid: i32) -> Option<libc::rusage_info_v2> {
    let mut usage: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    let read = unsafe {
        libc::proc_pid_rusage(
            pid,
            libc::RUSAGE_INFO_V2,
            (&raw mut usage).cast::<libc::rusage_info_t>(),
        )
    };
    (read == 0).then_some(usage)
}

fn bsd_info(pid: i32) -> Option<BsdInfo> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    let read =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    (read == size).then_some(BsdInfo {
        ppid: info.pbi_ppid as i32,
        started: (info.pbi_start_tvsec, info.pbi_start_tvusec),
    })
}

fn command_args(pid: i32) -> Option<Vec<String>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size: libc::size_t = 0;
    let probe = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if probe != 0 || size == 0 {
        return None;
    }
    let mut args = vec![0u8; size];
    let read = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            args.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if read != 0 {
        return None;
    }
    args.truncate(size);
    argv_of(&args)
}

fn command_line(pid: i32) -> Option<String> {
    command_args(pid).map(|argv| argv.join(" "))
}

fn children(me: i32) -> Vec<i32> {
    let mut pids = vec![0i32; MAX_CHILDREN];
    let bytes = unsafe {
        libc::proc_listpids(
            PROC_PPID_ONLY,
            me as u32,
            pids.as_mut_ptr().cast(),
            (pids.len() * std::mem::size_of::<i32>()) as i32,
        )
    };
    if bytes <= 0 {
        return Vec::new();
    }
    let count = (bytes as usize / std::mem::size_of::<i32>()).min(pids.len());
    pids.truncate(count);
    pids.retain(|pid| *pid > 0);
    pids
}

pub fn gpu_processes() -> Vec<(i32, Vec<String>)> {
    let me = std::process::id() as i32;
    let pids = children(me);
    let Ok(mut known) = known_gpu().lock() else {
        return Vec::new();
    };
    let mut alive = HashMap::new();
    let mut found = Vec::new();
    for pid in pids {
        let Some(bsd) = bsd_info(pid).filter(|bsd| bsd.ppid == me) else {
            continue;
        };
        let argv = match known.get(&pid).filter(|k| k.started == bsd.started) {
            Some(seen) => seen.argv.clone(),
            None => match command_args(pid) {
                Some(argv) => is_gpu_command(&argv).then_some(argv),
                None => continue,
            },
        };
        if bsd_info(pid).map(|again| again.started) != Some(bsd.started) {
            continue;
        }
        if let Some(argv) = &argv {
            found.push((pid, argv.clone()));
        }
        alive.insert(
            pid,
            KnownGpu {
                started: bsd.started,
                argv,
            },
        );
    }
    *known = alive;
    found
}

pub fn sample() -> Option<Vec<CpuReading>> {
    let me = std::process::id() as i32;
    let pids = children(me);
    if pids.is_empty() {
        return Some(Vec::new());
    }
    let mut known = known().lock().ok()?;
    let now = Instant::now();
    let mut alive = HashMap::new();
    let mut rows = Vec::new();
    for pid in pids {
        let Some(bsd) = bsd_info(pid) else {
            continue;
        };
        if bsd.ppid != me {
            continue;
        }
        let cached = known
            .get(&pid)
            .copied()
            .filter(|k| k.bsd_started == bsd.started);
        match cached {
            Some(cached) if cached.kind == Kind::Other => {
                alive.insert(pid, cached);
                continue;
            }
            Some(cached) if cached.kind == Kind::Page => {
                let Some(usage) = rusage(pid) else {
                    continue;
                };
                if usage.ri_proc_start_abstime != cached.started {
                    continue;
                }
                alive.insert(pid, cached);
                let ticks = usage.ri_user_time.wrapping_add(usage.ri_system_time);
                rows.push(CpuReading {
                    pid,
                    started: cached.started as f64,
                    cpu_ms: ticks as f64 * ticks_to_nanos() / 1_000_000.0,
                });
                continue;
            }
            _ => {}
        }
        let kind = kind_of(cached.map(|k| k.kind), now, || command_line(pid));
        let Some(usage) = rusage(pid) else {
            continue;
        };
        let Some(after) = bsd_info(pid) else {
            continue;
        };
        if after.ppid != me || after.started != bsd.started {
            continue;
        }
        let started = usage.ri_proc_start_abstime;
        alive.insert(
            pid,
            Known {
                started,
                bsd_started: bsd.started,
                kind,
            },
        );
        if kind != Kind::Page {
            continue;
        }
        let ticks = usage.ri_user_time.wrapping_add(usage.ri_system_time);
        rows.push(CpuReading {
            pid,
            started: started as f64,
            cpu_ms: ticks as f64 * ticks_to_nanos() / 1_000_000.0,
        });
    }
    *known = alive;
    Some(rows)
}

pub fn sample_with_footprint() -> (Option<Vec<CpuReading>>, Option<u64>) {
    let me = std::process::id() as i32;
    let pids = children(me);
    let Ok(mut known) = known().lock() else {
        return (None, process_tree_footprint_bytes());
    };
    let now = Instant::now();
    let own = rusage(me).map(|usage| usage.ri_phys_footprint);
    let mut total = own.unwrap_or(0);
    let mut seen = HashSet::new();
    seen.insert(me);
    let mut queue = VecDeque::new();
    let mut alive = HashMap::new();
    let mut rows = Vec::new();
    for pid in pids {
        let counted = seen.len() < MAX_CHILDREN && seen.insert(pid);
        let Some(bsd) = bsd_info(pid).filter(|bsd| bsd.ppid == me) else {
            continue;
        };
        let cached = known
            .get(&pid)
            .copied()
            .filter(|k| k.bsd_started == bsd.started);
        let kind = kind_of(cached.map(|k| k.kind), now, || command_line(pid));
        let Some(usage) = rusage(pid) else {
            continue;
        };
        let Some(after) = bsd_info(pid) else {
            continue;
        };
        if after.ppid != me || after.started != bsd.started {
            continue;
        }
        if counted {
            total = total.saturating_add(usage.ri_phys_footprint);
            queue.push_back(Branch {
                parent: pid,
                started: Some(bsd.started),
                depth: 1,
            });
        }
        let started = usage.ri_proc_start_abstime;
        if cached.is_some_and(|k| k.kind == Kind::Page && k.started != started) {
            continue;
        }
        alive.insert(
            pid,
            Known {
                started,
                bsd_started: bsd.started,
                kind,
            },
        );
        if kind == Kind::Page {
            let ticks = usage.ri_user_time.wrapping_add(usage.ri_system_time);
            rows.push(CpuReading {
                pid,
                started: started as f64,
                cpu_ms: ticks as f64 * ticks_to_nanos() / 1_000_000.0,
            });
        }
    }
    *known = alive;
    drop(known);
    let footprint = own.map(|_| {
        add_descendants(&mut total, &mut seen, queue);
        total
    });
    (Some(rows), footprint)
}

pub fn process_tree_footprint_bytes() -> Option<u64> {
    let me = std::process::id() as i32;
    let mut total = rusage(me)?.ri_phys_footprint;
    let mut seen = HashSet::new();
    seen.insert(me);
    let mut queue = VecDeque::new();
    queue.push_back(Branch {
        parent: me,
        started: None,
        depth: 0,
    });
    add_descendants(&mut total, &mut seen, queue);
    Some(total)
}

fn add_descendants(total: &mut u64, seen: &mut HashSet<i32>, mut queue: VecDeque<Branch>) {
    while let Some(Branch {
        parent,
        started: expected_started,
        depth,
    }) = queue.pop_front()
    {
        if depth >= 3 || seen.len() >= MAX_CHILDREN {
            continue;
        }
        if let Some(started) = expected_started
            && bsd_info(parent).map(|info| info.started) != Some(started)
        {
            continue;
        }
        for pid in children(parent) {
            if seen.len() >= MAX_CHILDREN || !seen.insert(pid) {
                continue;
            }
            let Some(before) = bsd_info(pid).filter(|info| info.ppid == parent) else {
                continue;
            };
            let Some(usage) = rusage(pid) else {
                continue;
            };
            let Some(after) = bsd_info(pid) else {
                continue;
            };
            if after.ppid != parent || after.started != before.started {
                continue;
            }
            *total = total.saturating_add(usage.ri_phys_footprint);
            queue.push_back(Branch {
                parent: pid,
                started: Some(before.started),
                depth: depth + 1,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use super::{Kind, STOP_ASKING_AFTER, kind_of};
    use crate::child_cpu::{
        gpu_processes, process_tree_footprint_bytes, sample, sample_and_share_footprint,
        take_shared_footprint,
    };

    #[test]
    fn sampling_this_process_works_without_children() {
        assert!(sample().is_some());
        assert!(gpu_processes().is_empty());
        assert!(process_tree_footprint_bytes().is_some_and(|bytes| bytes > 0));
    }

    const PAGE: &str = "Ardia Helper --type=renderer";

    #[test]
    fn an_unreadable_command_line_is_asked_again_and_the_asking_ends() {
        let start = Instant::now();
        let unreadable = || None;
        let page = || Some(PAGE.to_owned());
        let never = || -> Option<String> { panic!("asked again") };

        let first = kind_of(None, start, unreadable);
        assert_eq!(first, Kind::Unread { since: start });
        assert_eq!(kind_of(Some(first), start, page), Kind::Page);

        let just_before = start + STOP_ASKING_AFTER - Duration::from_millis(1);
        let still = kind_of(Some(first), just_before, unreadable);
        assert_eq!(still, Kind::Unread { since: start });

        let limit = start + STOP_ASKING_AFTER;
        assert_eq!(kind_of(Some(still), limit, page), Kind::Page);
        let settled = kind_of(Some(still), limit, unreadable);
        assert_eq!(settled, Kind::Other);
        assert_eq!(kind_of(Some(settled), limit, never), Kind::Other);
        assert_eq!(kind_of(Some(Kind::Page), limit, never), Kind::Page);
    }

    static PAGES: Mutex<()> = Mutex::new(());

    #[test]
    fn a_page_first_sampled_while_it_was_starting_is_still_found() {
        let _pages = PAGES.lock().unwrap_or_else(PoisonError::into_inner);
        let samplers: [fn(); 2] = [|| drop(sample()), || drop(super::sample_with_footprint())];
        for sampler in samplers {
            let stop = AtomicBool::new(false);
            let started: Vec<_> = std::thread::scope(|scope| {
                scope.spawn(|| {
                    while !stop.load(Ordering::Relaxed) {
                        sampler();
                    }
                });
                let started = (0..20)
                    .map(|_| {
                        Command::new("/bin/sh")
                            .args(["-c", "read line", "sh", "--type=renderer"])
                            .stdin(Stdio::piped())
                            .spawn()
                    })
                    .collect();
                stop.store(true, Ordering::Relaxed);
                started
            });
            let mut pages: Vec<_> = started
                .into_iter()
                .map(|page| page.expect("a page starts"))
                .collect();
            let deadline = Instant::now() + Duration::from_secs(30);
            let missed = loop {
                let found = sample().expect("this process's children can be read");
                let missed = pages
                    .iter()
                    .filter(|page| found.iter().all(|row| row.pid != page.id() as i32))
                    .count();
                if missed == 0 || Instant::now() >= deadline {
                    break missed;
                }
                std::thread::yield_now();
            };
            for page in &mut pages {
                let _ = page.kill();
                let _ = page.wait();
            }
            assert_eq!(missed, 0, "pages never seen again");
        }
    }

    #[test]
    fn one_shared_pass_reads_the_same_tree_as_the_separate_probes_and_only_pages_are_rows() {
        let _pages = PAGES.lock().unwrap_or_else(PoisonError::into_inner);
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("5")
            .spawn()
            .expect("spawn child");
        let separate_rows = sample().expect("separate sample");
        let separate_bytes = process_tree_footprint_bytes().expect("separate footprint");
        let (rows, shared) = sample_and_share_footprint();
        let shared_bytes = process_tree_footprint_bytes().expect("shared footprint");
        drop(shared);
        let again = sample().expect("sample after the shared pass");
        let _ = child.kill();
        let _ = child.wait();
        let pid = child.id() as i32;
        let rows = rows.expect("shared sample");
        assert!(rows.iter().all(|row| row.pid != pid));
        assert!(again.iter().all(|row| row.pid != pid));
        assert_eq!(rows.len(), separate_rows.len());
        assert!(shared_bytes > 0);
        let drift = shared_bytes.abs_diff(separate_bytes);
        assert!(
            drift < separate_bytes / 2,
            "shared {shared_bytes} vs separate {separate_bytes}"
        );
        assert_eq!(take_shared_footprint(), None);
        let endless_loop = |args: &[&str]| {
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", "while :; do :; done", "sh"]).args(args);
            command
        };
        crate::platform::child_counters::assert_only_the_page_is_read(
            &mut endless_loop(&["--type=renderer"]),
            &mut endless_loop(&[]),
        );
    }

    #[test]
    fn sampling_caches_child_classification_across_ticks() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("5")
            .spawn()
            .expect("spawn child");
        let first = sample().expect("first sample");
        let second = sample().expect("second sample");
        let _ = child.kill();
        let _ = child.wait();
        let pid = child.id() as i32;
        assert!(first.iter().all(|row| row.pid != pid));
        assert!(second.iter().all(|row| row.pid != pid));
    }
}
