use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ardia_ui::host_data::ImportSidebar;

use super::discovery::{chromium_profiles, inside_root};
use super::{BROWSERS, Platform, windows_data_path, windows_roaming_path};
use crate::import_readers::{PROFILE_FILE_BYTES, firefox, read_regular};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Chromium,
    Firefox,
    Safari,
    Arc,
}

#[derive(Clone, Copy, Debug)]
pub struct BrowserDefinition {
    pub id: &'static str,
    pub name: &'static str,
    pub family: Family,
    pub bundle_ids: &'static [&'static str],
    pub data_path: Option<&'static str>,
    pub linux_path: Option<&'static str>,
    pub linux_moved_to: Option<&'static str>,
    pub keychain: Option<(&'static str, &'static str)>,
    pub root_is_profile: bool,
    pub sidebar: ImportSidebar,
}

impl BrowserDefinition {
    pub fn is_chromium_based(&self) -> bool {
        matches!(self.family, Family::Chromium | Family::Arc)
    }

    pub fn keychain_items(&self) -> Vec<(String, String)> {
        let Some((service, account)) = self.keychain else {
            return Vec::new();
        };
        let mut items = vec![(service.to_owned(), account.to_owned())];
        if self.is_chromium_based()
            && service == format!("{account} Safe Storage")
            && self.name != account
        {
            items.push((format!("{} Safe Storage", self.name), self.name.to_owned()));
        }
        items
    }

    fn last_used(&self, folder: &Path) -> Option<SystemTime> {
        if self.family == Family::Firefox {
            return firefox_last_used(folder);
        }
        (!chromium_profiles(self, folder).is_empty())
            .then(|| written_at(&folder.join("Local State")).unwrap_or(SystemTime::UNIX_EPOCH))
    }

    pub(super) fn data_dir(&self, home: &Path) -> Option<PathBuf> {
        self.data_dir_in(&Places::current(home))
    }

    pub fn data_dir_in(&self, places: &Places) -> Option<PathBuf> {
        match places.platform {
            Platform::Mac => Some(
                places
                    .home
                    .join("Library/Application Support")
                    .join(self.data_path?),
            ),
            Platform::Windows => match self.family {
                Family::Firefox => Some(
                    places
                        .roaming_app_data()
                        .join(windows_roaming_path(self.id)?),
                ),
                Family::Arc | Family::Chromium | Family::Safari => {
                    let local = places.local_app_data();
                    windows_store_package(self.id)
                        .and_then(|package| windows_package_folder(&local, package))
                        .map(|folder| folder.join("User Data"))
                        .or_else(|| Some(local.join(windows_data_path(self.id)?)))
                }
            },
            Platform::Linux => {
                let mut folders = places.linux_folders(self.linux_path?);
                if let Some(moved_to) = self.linux_moved_to {
                    folders.extend(places.linux_folders(moved_to));
                }
                folder_in_use(&folders, |folder| self.last_used(folder))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Places {
    pub platform: Platform,
    pub home: PathBuf,
    pub local: Option<PathBuf>,
    pub roaming: Option<PathBuf>,
    pub config: Option<PathBuf>,
}

impl Places {
    pub fn on(platform: Platform, home: &Path) -> Self {
        Places {
            platform,
            home: home.to_path_buf(),
            local: None,
            roaming: None,
            config: None,
        }
    }

    pub fn current(home: &Path) -> Self {
        Places {
            local: configured_folder("LOCALAPPDATA"),
            roaming: configured_folder("APPDATA"),
            config: configured_folder("XDG_CONFIG_HOME"),
            ..Places::on(Platform::current(), home)
        }
    }

    fn local_app_data(&self) -> PathBuf {
        self.local
            .clone()
            .unwrap_or_else(|| self.home.join("AppData/Local"))
    }

    fn roaming_app_data(&self) -> PathBuf {
        self.roaming
            .clone()
            .unwrap_or_else(|| self.home.join("AppData/Roaming"))
    }

    fn linux_folders(&self, path: &str) -> Vec<PathBuf> {
        let usual = self.home.join(path);
        let configured = path
            .strip_prefix(".config/")
            .and_then(|inside| Some(self.config.as_ref()?.join(inside)))
            .filter(|configured| *configured != usual);
        configured.into_iter().chain([usual]).collect()
    }
}

const FIREFOX_FILES_WRITTEN_IN_USE: [&str; 7] = [
    "places.sqlite",
    "places.sqlite-wal",
    "cookies.sqlite",
    "cookies.sqlite-wal",
    "prefs.js",
    "sessionstore.jsonlz4",
    "sessionstore-backups/recovery.jsonlz4",
];

fn written_at(file: &Path) -> Option<SystemTime> {
    std::fs::metadata(file).ok()?.modified().ok()
}

fn firefox_last_used(root: &Path) -> Option<SystemTime> {
    let ini = read_regular(&root.join("profiles.ini"), PROFILE_FILE_BYTES).ok()?;
    firefox::profiles(&String::from_utf8_lossy(&ini))
        .iter()
        .filter_map(|profile| inside_root(root, &profile.path))
        .filter(|dir| dir.is_dir())
        .map(|dir| {
            FIREFOX_FILES_WRITTEN_IN_USE
                .iter()
                .filter_map(|file| written_at(&dir.join(file)))
                .max()
                .unwrap_or(SystemTime::UNIX_EPOCH)
        })
        .max()
}

fn folder_in_use(
    folders: &[PathBuf],
    last_used: impl Fn(&Path) -> Option<SystemTime>,
) -> Option<PathBuf> {
    if let [only] = folders {
        return Some(only.clone());
    }
    folders
        .iter()
        .rev()
        .filter_map(|folder| Some((last_used(folder)?, folder)))
        .max_by_key(|(used, _)| *used)
        .map(|(_, folder)| folder)
        .or_else(|| {
            folders
                .iter()
                .find(|folder| std::fs::symlink_metadata(folder).is_ok())
        })
        .or(folders.first())
        .cloned()
}

pub const ARC_PACKAGE_PREFIX: &str = "thebrowsercompany.arc_";
pub const ARC_PACKAGE_FOLDER: &str = "LocalCache/Local/Arc";
pub const DIA_PACKAGE_PREFIX: &str = "thebrowsercompany.dia_";
pub const DIA_PACKAGE_FOLDER: &str = "LocalCache/Local/Dia";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowsStorePackage {
    pub prefix: &'static str,
    pub folder: &'static str,
}

pub const ARC_PACKAGE: WindowsStorePackage = WindowsStorePackage {
    prefix: ARC_PACKAGE_PREFIX,
    folder: ARC_PACKAGE_FOLDER,
};

pub const DIA_PACKAGE: WindowsStorePackage = WindowsStorePackage {
    prefix: DIA_PACKAGE_PREFIX,
    folder: DIA_PACKAGE_FOLDER,
};

pub fn windows_store_package(id: &str) -> Option<WindowsStorePackage> {
    match id {
        "arc" => Some(ARC_PACKAGE),
        "dia" => Some(DIA_PACKAGE),
        _ => None,
    }
}

pub(super) fn windows_package_folder(
    local: &Path,
    package: WindowsStorePackage,
) -> Option<PathBuf> {
    let packages = local.join("Packages");
    let real_packages = packages.canonicalize().ok()?;
    let mut folders: Vec<(PathBuf, PathBuf)> = std::fs::read_dir(&packages)
        .ok()?
        .flatten()
        .filter(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_dir())
                && entry
                    .file_name()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .starts_with(package.prefix)
        })
        .filter_map(|entry| {
            let real_package = entry.path().canonicalize().ok()?;
            let folder = entry.path().join(package.folder);
            (real_package.parent() == Some(real_packages.as_path())
                && resolves_inside(&folder, &real_package))
            .then_some((folder, real_package))
        })
        .collect();
    folders.sort();
    let holds = |(folder, package): &&(PathBuf, PathBuf), name: &str| {
        resolves_inside(&folder.join(name), package)
    };
    let sidebar = crate::import_readers::arc_sidebar::SIDEBAR_FILE;
    folders
        .iter()
        .find(|found| found.0.join("User Data").is_dir() && holds(found, "User Data"))
        .or_else(|| {
            folders.iter().find(|found| {
                std::fs::symlink_metadata(found.0.join("User Data")).is_err()
                    && holds(found, sidebar)
            })
        })
        .map(|(folder, _)| folder.clone())
}

fn resolves_inside(path: &Path, real_root: &Path) -> bool {
    path.canonicalize()
        .is_ok_and(|real| real.starts_with(real_root) && real != real_root)
}

pub fn arc_folder_of(user_data: &Path) -> Option<&Path> {
    user_data.parent()
}

pub fn arc_folder(places: &Places) -> Option<PathBuf> {
    let user_data = definition("arc")?.data_dir_in(places)?;
    arc_folder_of(&user_data).map(Path::to_path_buf)
}

pub fn user_data_of_profile<'a>(path: &'a Path, id: &str) -> Option<&'a Path> {
    let id = Path::new(id);
    let depth = id
        .components()
        .filter(|part| matches!(part, std::path::Component::Normal(_)))
        .count();
    (depth == 0 || path.ends_with(id))
        .then(|| path.ancestors().nth(depth))
        .flatten()
}

fn configured_folder(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

pub fn user_home() -> Option<PathBuf> {
    std::env::var_os(match Platform::current() {
        Platform::Windows => "USERPROFILE",
        Platform::Mac | Platform::Linux => "HOME",
    })
    .or_else(|| std::env::var_os("HOME"))
    .filter(|home| !home.is_empty())
    .map(PathBuf::from)
}

pub fn browser_data_dir(id: &str) -> Option<PathBuf> {
    definition(id)?.data_dir(&user_home()?)
}

pub fn definition(id: &str) -> Option<&'static BrowserDefinition> {
    BROWSERS.iter().find(|d| d.id == id)
}
