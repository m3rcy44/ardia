use super::platform::new_xkb_context;
use std::{
    env,
    ffi::OsString,
    fs,
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    thread,
};
use xkbcommon::xkb::compose::{self, State, Status, Table};

struct OnlyReference(Table);

unsafe impl Send for OnlyReference {}

pub(super) struct Compose {
    keymap_changes: Option<Sender<()>>,
    tables: Receiver<Option<OnlyReference>>,
    awaiting_first: bool,
    state: Option<State>,
}

impl Compose {
    #[cfg(feature = "x11")]
    pub(super) fn load() -> Self {
        Self {
            keymap_changes: None,
            ..Self::load_and_follow_edits()
        }
    }

    pub(super) fn load_and_follow_edits() -> Self {
        let (keymap_changes, requests) = mpsc::channel();
        let (answers, tables) = mpsc::channel();
        let spawned = thread::Builder::new()
            .name("compose-table".into())
            .spawn(move || {
                let mut known = UserFile::first_of(&user_file_paths(|name| env::var_os(name)));
                let changed = || {
                    let now = UserFile::first_of(&user_file_paths(|name| env::var_os(name)));
                    let changed = now.may_differ_from(&known);
                    known = now;
                    changed
                };
                serve(requests, answers, changed, read_table);
            });
        if let Err(error) = spawned {
            log::error!("the compose table is read on the main thread: {error}");
        }
        Self {
            keymap_changes: Some(keymap_changes),
            tables,
            awaiting_first: true,
            state: None,
        }
    }

    pub(super) fn take(&mut self) -> Option<State> {
        if self.awaiting_first {
            self.awaiting_first = false;
            self.state = match self.tables.recv() {
                Ok(table) => table.map(|OnlyReference(table)| start(table)),
                Err(_) => read_table().map(start),
            };
        }
        let mid_sequence = self
            .state
            .as_ref()
            .is_some_and(|state| state.status() == Status::Composing);
        if !mid_sequence && let Some(table) = self.tables.try_iter().last() {
            self.state = table.map(|OnlyReference(table)| start(table));
        }
        self.state.take()
    }

    pub(super) fn put_back(&mut self, state: State) {
        self.state = Some(state);
    }

    pub(super) fn loaded(&mut self) -> Option<&mut State> {
        self.state.as_mut()
    }

    #[cfg(feature = "wayland")]
    pub(super) fn keymap_changed(&mut self) {
        if let Some(state) = self.loaded() {
            state.reset();
        }
        if let Some(keymap_changes) = &self.keymap_changes {
            let _ = keymap_changes.send(());
        }
    }
}

fn serve(
    requests: Receiver<()>,
    answers: Sender<Option<OnlyReference>>,
    mut changed: impl FnMut() -> bool,
    mut read: impl FnMut() -> Option<Table>,
) {
    let mut answer = || answers.send(read().map(OnlyReference)).is_ok();
    if !answer() {
        return;
    }
    while requests.recv().is_ok() {
        while requests.try_recv().is_ok() {}
        if changed() && !answer() {
            return;
        }
    }
}

fn start(table: Table) -> State {
    State::new(&table, compose::STATE_NO_FLAGS)
}

fn read_table() -> Option<Table> {
    let context = new_xkb_context()
        .inspect_err(|error| log::error!("the compose table wasn't read: {error:#}"))
        .ok()?;
    env::var_os("LC_CTYPE")
        .into_iter()
        .chain([OsString::from("C")])
        .find_map(|locale| {
            Table::new_from_locale(&context, &locale, compose::COMPILE_NO_FLAGS).ok()
        })
}

fn user_file_paths(variable: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let home = variable("HOME").map(PathBuf::from);
    let config = variable("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| home.as_ref().map(|home| home.join(".config")));
    [
        variable("XCOMPOSEFILE").map(PathBuf::from),
        config.map(|config| config.join("XCompose")),
        home.map(|home| home.join(".XCompose")),
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[derive(PartialEq)]
struct UserFile(Option<(PathBuf, Option<Vec<u8>>)>);

impl UserFile {
    fn first_of(paths: &[PathBuf]) -> Self {
        Self(paths.iter().find_map(|path| {
            let text = if fs::metadata(path).ok()?.is_file() {
                Some(fs::read(path).ok()?)
            } else {
                None
            };
            Some((path.clone(), text))
        }))
    }

    fn may_differ_from(&self, earlier: &Self) -> bool {
        self != earlier
            || match &self.0 {
                None => false,
                Some((_, None)) => true,
                Some((_, Some(text))) => includes_user_file(text),
            }
    }
}

fn includes_user_file(text: &[u8]) -> bool {
    text.split(|byte| *byte == b'\n').any(|line| {
        line.windows(b"include".len())
            .any(|word| word == b"include")
            && !includes_only_the_language_file(line)
    })
}

fn includes_only_the_language_file(line: &[u8]) -> bool {
    line.trim_ascii_start()
        .strip_prefix(b"include")
        .map(<[u8]>::trim_ascii_start)
        .is_some_and(|path| path.starts_with(b"\"%L\""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use xkbcommon::xkb::Keysym;

    fn table(text: &str) -> Option<Table> {
        Table::new_from_buffer(
            &new_xkb_context().ok()?,
            text,
            "en_US.UTF-8",
            compose::FORMAT_TEXT_V1,
            compose::COMPILE_NO_FLAGS,
        )
        .ok()
    }

    fn acute() -> Option<Table> {
        table("<dead_acute> <e> : \"é\" eacute\n")
    }

    fn edited() -> Option<Table> {
        table("<dead_acute> <e> : \"E\" E\n")
    }

    fn answered(tables: impl IntoIterator<Item = Option<Table>>) -> Compose {
        let (answers, received) = mpsc::channel();
        for table in tables {
            answers.send(table.map(OnlyReference)).unwrap();
        }
        Compose {
            keymap_changes: None,
            tables: received,
            awaiting_first: true,
            state: None,
        }
    }

    fn press(compose: &mut Compose, keysym: Keysym) -> (Status, Option<String>) {
        let mut state = compose.take().expect("the table loads");
        state.feed(keysym);
        let result = (state.status(), state.utf8());
        compose.put_back(state);
        result
    }

    #[test]
    fn keys_pressed_before_the_table_is_ready_still_compose() {
        let (allow, allowed) = mpsc::channel::<()>();
        let (keymap_changes, requests) = mpsc::channel();
        let (answers, tables) = mpsc::channel();
        let worker = thread::spawn(move || {
            serve(
                requests,
                answers,
                || false,
                || {
                    allowed.recv().ok()?;
                    acute()
                },
            )
        });
        let mut compose = Compose {
            keymap_changes: Some(keymap_changes),
            tables,
            awaiting_first: true,
            state: None,
        };
        assert!(compose.loaded().is_none());
        allow.send(()).unwrap();

        assert_eq!(press(&mut compose, Keysym::dead_acute).0, Status::Composing);
        assert_eq!(
            press(&mut compose, Keysym::e),
            (Status::Composed, Some("é".into()))
        );
        drop(compose);
        worker.join().unwrap();
    }

    #[test]
    fn a_reset_forgets_a_half_typed_sequence_and_keeps_the_table() {
        let mut compose = answered([acute()]);
        press(&mut compose, Keysym::dead_acute);
        compose.loaded().unwrap().reset();

        assert_eq!(press(&mut compose, Keysym::e).0, Status::Nothing);
        press(&mut compose, Keysym::dead_acute);
        assert_eq!(press(&mut compose, Keysym::e).0, Status::Composed);
    }

    #[test]
    fn a_missing_table_leaves_keys_uncomposed() {
        let mut compose = answered([None]);
        assert!(compose.take().is_none());
        assert!(compose.take().is_none());
    }

    #[test]
    fn an_edited_table_is_used_once_no_sequence_is_half_typed() {
        let (answers, tables) = mpsc::channel();
        let mut compose = Compose {
            keymap_changes: None,
            tables,
            awaiting_first: true,
            state: None,
        };
        answers.send(acute().map(OnlyReference)).unwrap();
        press(&mut compose, Keysym::dead_acute);
        answers.send(edited().map(OnlyReference)).unwrap();

        assert_eq!(press(&mut compose, Keysym::e).1, Some("é".into()));
        press(&mut compose, Keysym::dead_acute);
        assert_eq!(press(&mut compose, Keysym::e).1, Some("E".into()));
    }

    #[test]
    fn keymap_changes_read_the_table_again_only_after_an_edit() {
        for (edit, reads) in [(false, 1), (true, 2)] {
            let (keymap_changes, requests) = mpsc::channel();
            let (answers, tables) = mpsc::channel();
            for _ in 0..20 {
                keymap_changes.send(()).unwrap();
            }
            drop(keymap_changes);
            let mut checks = 0;
            serve(
                requests,
                answers,
                || {
                    checks += 1;
                    edit
                },
                acute,
            );
            assert_eq!(checks, 1);
            assert_eq!(tables.iter().count(), reads);
        }
    }

    #[test]
    fn the_users_files_are_the_ones_the_library_reads() {
        let paths = |set: &[(&str, &str)]| {
            user_file_paths(|name| {
                let (_, value) = set.iter().find(|(known, _)| *known == name)?;
                Some(value.into())
            })
        };
        assert_eq!(
            paths(&[("HOME", "/h")]),
            [PathBuf::from("/h/.config/XCompose"), "/h/.XCompose".into()]
        );
        assert_eq!(
            paths(&[
                ("HOME", "/h"),
                ("XDG_CONFIG_HOME", "/c"),
                ("XCOMPOSEFILE", "/x")
            ]),
            [
                PathBuf::from("/x"),
                "/c/XCompose".into(),
                "/h/.XCompose".into()
            ]
        );
        assert!(paths(&[]).is_empty());
    }

    #[test]
    fn an_edit_or_a_file_it_includes_counts_as_a_change() {
        let file = |text: Option<&str>| {
            UserFile(text.map(|text| ("/a".into(), Some(text.as_bytes().to_vec()))))
        };
        let plain = "include \"%L\"\n include  \"%L\" # again\n<Multi_key> <a> : \"b\"\n";
        assert!(!file(None).may_differ_from(&file(None)));
        assert!(!file(Some(plain)).may_differ_from(&file(Some(plain))));
        assert!(file(Some(plain)).may_differ_from(&file(None)));
        assert!(file(None).may_differ_from(&file(Some(plain))));
        assert!(file(Some("<Multi_key> <a> : \"c\"\n")).may_differ_from(&file(Some(plain))));
        for nested in [
            "include \"%H/.more\"\n",
            "include \"%S/../../more\"\n",
            "include \"%H/.more\" # not \"%L\"\n",
            "\u{feff}include \"/more\"\n",
        ] {
            assert!(
                file(Some(nested)).may_differ_from(&file(Some(nested))),
                "{nested}"
            );
        }
    }

    #[test]
    fn only_the_file_the_library_picks_is_looked_at() {
        let folder = env::temp_dir().join(format!("ardia-compose-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let paths = ["missing", "picked", "unused"].map(|name| folder.join(name));
        fs::write(&paths[1], "one").unwrap();
        fs::write(&paths[2], "one").unwrap();
        let before = UserFile::first_of(&paths);
        fs::write(&paths[2], "two").unwrap();
        assert!(!UserFile::first_of(&paths).may_differ_from(&before));
        fs::write(&paths[1], "two").unwrap();
        assert!(UserFile::first_of(&paths).may_differ_from(&before));
        fs::remove_file(&paths[1]).unwrap();
        fs::create_dir(&paths[1]).unwrap();
        let not_a_file = UserFile::first_of(&paths);
        assert!(not_a_file.0 == Some((paths[1].clone(), None)));
        assert!(UserFile::first_of(&paths).may_differ_from(&not_a_file));
        fs::remove_dir_all(&folder).unwrap();
    }
}
