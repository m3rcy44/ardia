use std::path::{Path, PathBuf};

use super::{Failure, INSTALLER_PREFIX, QuitInstall, read_capped, reopens_after};

const BLOCKED_SUFFIX: &str = ".blocked";
const MAX_BLOCKED_NOTE_BYTES: u64 = 16;
const UNPACK_FAILED: i32 = -1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Block {
    Unsigned,
    Unchecked,
    Reputation,
    Policy,
}

fn block_of(code: i32) -> Option<Block> {
    match code {
        4551 => Some(Block::Unsigned),
        4559 | 4581 => Some(Block::Unchecked),
        4556 | 4557 | 4558 | 4580 | 4582 => Some(Block::Reputation),
        786 | 1260 => Some(Block::Policy),
        _ => None,
    }
}

pub(super) fn launch_failure(error: &std::io::Error) -> Failure {
    match error.raw_os_error() {
        Some(code) if block_of(code).is_some() => Failure::Blocked(code),
        _ => Failure::Launch(error.to_string()),
    }
}

fn blocked_note(installer: &Path) -> PathBuf {
    let mut name = installer.as_os_str().to_owned();
    name.push(BLOCKED_SUFFIX);
    PathBuf::from(name)
}

pub(super) fn note_block(installer: &Path, failure: &Failure) {
    if let Failure::Blocked(code) = failure
        && let Err(problem) = ardia_fs::durable::replace(
            &blocked_note(installer),
            code.to_string().as_bytes(),
            ardia_fs::durable::Options::PLAIN,
        )
    {
        log::warn!("[updater] couldn't note why the update was blocked: {problem}");
    }
}

fn noted_build(name: &str) -> Option<u64> {
    let digits = name
        .strip_prefix(INSTALLER_PREFIX)?
        .strip_suffix(BLOCKED_SUFFIX)?
        .strip_suffix(".exe")?;
    let build = digits.parse::<u64>().ok()?;
    (build.to_string() == digits).then_some(build)
}

pub fn take_blocked_note(folder: &Path, installed: u64) -> Option<(u64, i32)> {
    let mut newest = None;
    for entry in std::fs::read_dir(folder).ok()?.flatten() {
        let Some(build) = entry.file_name().to_str().and_then(noted_build) else {
            continue;
        };
        let note = entry.path();
        let code = read_capped(&note, MAX_BLOCKED_NOTE_BYTES)
            .and_then(|bytes| String::from_utf8(bytes).ok()?.trim().parse::<i32>().ok())
            .filter(|code| {
                build > installed && (*code == UNPACK_FAILED || block_of(*code).is_some())
            });
        newest = newest.max(code.map(|code| (build, code)));
        if let Err(problem) = std::fs::remove_file(&note) {
            log::warn!("[updater] couldn't clear the blocked update's note: {problem}");
        }
    }
    newest
}

pub fn reopen_after_refused_install(
    app: &crate::coordinator::AppCoordinator,
    install: QuitInstall,
    session_ending: impl FnOnce() -> bool,
) {
    if !reopens_after(install, session_ending) {
        return;
    }
    let target = crate::relaunch::RelaunchTarget::current(app.config());
    match target
        .ok_or_else(|| std::io::Error::other("no safe restart target"))
        .and_then(|target| target.start())
    {
        Ok(()) => {
            ardia_telemetry::counts::count("windows_update_refused_reopens");
            log::info!(
                "[updater] Ardia reopens once it has quit, since the installer didn't start"
            );
        }
        Err(problem) => {
            ardia_telemetry::counts::count("windows_update_refused_reopen_failures");
            log::warn!("[updater] Ardia won't reopen after the installer didn't start: {problem}");
        }
    }
}

pub fn blocked_notice(code: i32) -> String {
    let shown = code.to_string();
    let slots = [("code", shown.as_str())];
    match block_of(code) {
        Some(Block::Unsigned) => ardia_ui::i18n::tf(
            "Windows blocked this update because Ardia isn't signed yet (error {code}). Your current version still works, and trying again won't help while the block is on. See ardia.dev/docs/windows-blocked",
            &slots,
        ),
        Some(Block::Unchecked) => ardia_ui::i18n::tf(
            "Windows couldn't check this update, so it blocked it (error {code}). Your current version still works. Check your connection and update again later.",
            &slots,
        ),
        Some(Block::Reputation) => ardia_ui::i18n::tf(
            "Windows blocked this update because of its reputation (error {code}). Your current version still works. The details are in Windows Security > Protection history.",
            &slots,
        ),
        Some(Block::Policy) => ardia_ui::i18n::tf(
            "A policy on this PC blocked this update (error {code}). Your current version still works. On a work or school PC, ask your administrator.",
            &slots,
        ),
        None if code == UNPACK_FAILED => ardia_ui::i18n::t(
            "Ardia couldn't unpack this update, so nothing was changed. Your current version still works. Free some disk space, then update again.",
        ).to_owned(),
        None => install_failure_notice(),
    }
}

pub fn install_failure_notice() -> String {
    "Ardia couldn't start the update installer, so it didn't update. Choose Update to try again."
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_app_control_errors_count_as_a_block() {
        for (code, says) in [
            (4551, "isn't signed yet"),
            (4559, "update again later"),
            (4581, "update again later"),
            (4556, "Protection history"),
            (4557, "Protection history"),
            (4558, "Protection history"),
            (4580, "Protection history"),
            (4582, "Protection history"),
            (786, "policy on this PC"),
            (1260, "policy on this PC"),
        ] {
            let error = std::io::Error::from_raw_os_error(code);
            assert_eq!(launch_failure(&error), Failure::Blocked(code));
            let notice = blocked_notice(code);
            assert!(notice.contains(says), "{notice}");
            assert!(notice.contains(&format!("error {code}")), "{notice}");
        }
        for code in [2, 5, 126, 193, 577, 4550, 4552, 4555, 4560, 4583] {
            let error = std::io::Error::from_raw_os_error(code);
            assert!(matches!(launch_failure(&error), Failure::Launch(_)));
            assert_eq!(blocked_notice(code), install_failure_notice());
        }
    }

    #[test]
    fn the_newest_valid_note_is_told_once_and_every_note_is_consumed() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(take_blocked_note(folder.path(), 7300), None);
        let name = |build: &str| format!("{INSTALLER_PREFIX}{build}.exe{BLOCKED_SUFFIX}");
        let write = |build: &str, text: &str| {
            std::fs::write(folder.path().join(name(build)), text).unwrap();
        };
        let odd = ["07401", "+7402", "7403-old", ""];
        for build in odd {
            write(build, "4551");
        }
        write("7399", "4551");
        write("7400", "4556\r\n");
        for (build, junk) in [
            ("7404", ""),
            ("7405", "5"),
            ("7406", "blocked"),
            ("7407", "4551 and a lot more text"),
        ] {
            write(build, junk);
        }
        assert_eq!(take_blocked_note(folder.path(), 7300), Some((7400, 4556)));
        assert_eq!(take_blocked_note(folder.path(), 7300), None);
        let mut left: Vec<_> = std::fs::read_dir(folder.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        let mut expected = odd.map(name);
        expected.sort();
        assert_eq!(left, expected, "only Ardia's own notes are read or removed");

        write("7400", "-1");
        assert_eq!(take_blocked_note(folder.path(), 7300), Some((7400, -1)));
        assert!(blocked_notice(-1).contains("couldn't unpack"));

        for installed in [7400, 7401] {
            write("7400", "4551");
            assert_eq!(take_blocked_note(folder.path(), installed), None);
            assert!(!folder.path().join(name("7400")).exists());
        }
    }
}
