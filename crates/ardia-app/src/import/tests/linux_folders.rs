use std::time::{Duration, SystemTime};

use super::*;

const PAIRS: [(&str, &str, &str); 2] = [
    ("zen", ".zen", ".config/zen"),
    ("firefox", ".mozilla/firefox", ".config/mozilla/firefox"),
];

fn used(root: &Path, profile: &str, at: u64) {
    let dir = root.join(profile);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        root.join("profiles.ini"),
        format!("[Profile0]\nName={profile}\nIsRelative=1\nPath={profile}\nDefault=1\n"),
    )
    .unwrap();
    std::fs::File::create(dir.join("places.sqlite"))
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(at))
        .unwrap();
}

fn found_in(places: &Places) -> Vec<(String, Vec<String>)> {
    detect_browsers_at(places, &|_| false)
        .into_iter()
        .map(|browser| {
            let profiles = browser.profiles.into_iter().map(|p| p.id).collect();
            (browser.id, profiles)
        })
        .collect()
}

fn found(home: &Path) -> Vec<(String, Vec<String>)> {
    found_in(&Places::on(Platform::Linux, home))
}

fn only(id: &str, profile: &str) -> Vec<(String, Vec<String>)> {
    vec![(id.to_owned(), vec![profile.to_owned()])]
}

#[test]
fn firefox_and_zen_are_found_in_their_old_folder_and_in_their_new_one() {
    for (id, old, new) in PAIRS {
        for folder in [old, new] {
            let home = tempfile::tempdir().unwrap();
            used(&home.path().join(folder), "a.default", 100);
            assert_eq!(found(home.path()), only(id, "a.default"), "{folder}");
        }
    }
}

#[test]
fn with_both_folders_the_one_used_last_is_read() {
    for (id, old, new) in PAIRS {
        for (old_at, new_at, wanted) in [
            (100, 200, "new.default"),
            (200, 100, "old.default"),
            (100, 100, "old.default"),
        ] {
            let home = tempfile::tempdir().unwrap();
            used(&home.path().join(old), "old.default", old_at);
            used(&home.path().join(new), "new.default", new_at);
            assert_eq!(found(home.path()), only(id, wanted), "{old_at} {new_at}");
        }
    }
}

#[test]
fn a_folder_without_profiles_never_hides_the_other_one() {
    for (id, old, new) in PAIRS {
        for (empty, full) in [(old, new), (new, old)] {
            let home = tempfile::tempdir().unwrap();
            used(&home.path().join(full), "a.default", 100);
            std::fs::create_dir_all(home.path().join(empty)).unwrap();
            assert_eq!(found(home.path()), only(id, "a.default"), "empty {empty}");
            std::fs::write(
                home.path().join(empty).join("profiles.ini"),
                "[Profile0]\nName=Gone\nIsRelative=1\nPath=gone.default\n",
            )
            .unwrap();
            assert_eq!(found(home.path()), only(id, "a.default"), "gone {empty}");
        }
    }
}

#[test]
fn a_config_folder_set_elsewhere_is_read_and_the_usual_one_still_counts() {
    let home = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let places = Places {
        config: Some(elsewhere.path().to_path_buf()),
        ..Places::on(Platform::Linux, home.path())
    };
    let chrome = |config: &Path| {
        let profile = config.join("google-chrome/Default");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(profile.join("Bookmarks"), "{}").unwrap();
    };
    used(&home.path().join(".config/zen"), "usual.default", 100);
    chrome(&home.path().join(".config"));
    let mut listed = only("chrome", "Default");
    listed.extend(only("zen", "usual.default"));
    assert_eq!(found_in(&places), listed);

    used(&elsewhere.path().join("zen"), "elsewhere.default", 200);
    chrome(elsewhere.path());
    let browsers = detect_browsers_at(&places, &|_| false);
    assert_eq!(browsers.len(), 2);
    for browser in browsers {
        assert_eq!(browser.profiles.len(), 1, "{}", browser.id);
        assert!(
            Path::new(&browser.profiles[0].path).starts_with(elsewhere.path()),
            "{}",
            browser.id
        );
    }
}

#[test]
fn an_empty_config_folder_never_hides_a_chromium_profile() {
    let chromium = ["google-chrome", "chromium", "BraveSoftware/Brave-Browser"];
    for folder in chromium {
        let home = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let places = Places {
            config: Some(elsewhere.path().to_path_buf()),
            ..Places::on(Platform::Linux, home.path())
        };
        let usual = home.path().join(".config").join(folder);
        let configured = elsewhere.path().join(folder);
        let local_state = |root: &Path, at: u64| {
            std::fs::File::create(root.join("Local State"))
                .unwrap()
                .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(at))
                .unwrap();
        };
        let profile_in = |root: &Path| {
            std::fs::create_dir_all(root.join("Default")).unwrap();
            std::fs::write(root.join("Default/Bookmarks"), "{}").unwrap();
        };
        let read_from = || {
            let browsers = detect_browsers_at(&places, &|_| false);
            assert_eq!(browsers.len(), 1, "{folder}");
            assert_eq!(browsers[0].profiles.len(), 1, "{folder}");
            PathBuf::from(&browsers[0].profiles[0].path)
        };
        profile_in(&usual);
        local_state(&usual, 100);

        std::fs::create_dir_all(&configured).unwrap();
        assert!(read_from().starts_with(&usual), "empty {folder}");
        std::fs::create_dir_all(configured.join("Default")).unwrap();
        local_state(&configured, 200);
        assert!(read_from().starts_with(&usual), "no profile in {folder}");

        profile_in(&configured);
        assert!(read_from().starts_with(&configured), "used last {folder}");
        local_state(&usual, 300);
        assert!(read_from().starts_with(&usual), "used last {folder}");
    }
}

#[test]
fn an_import_by_name_reads_a_profile_that_is_there() {
    let home = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let places = Places {
        config: Some(elsewhere.path().to_path_buf()),
        ..Places::on(Platform::Linux, home.path())
    };
    let chrome = definition("chrome").unwrap();
    let named = || profile_to_import(chrome, chrome.data_dir_in(&places).unwrap());
    let profile_in = |root: &Path, profile: &str, at: u64| {
        std::fs::create_dir_all(root.join(profile)).unwrap();
        std::fs::write(root.join(profile).join("Bookmarks"), "{}").unwrap();
        std::fs::File::create(root.join("Local State"))
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(at))
            .unwrap();
    };
    let usual = home.path().join(".config/google-chrome");
    let configured = elsewhere.path().join("google-chrome");
    assert!(named().ends_with("google-chrome/Default"));
    profile_in(&usual, "Default", 100);
    assert_eq!(named(), usual.join("Default"));
    profile_in(&configured, "Profile 1", 200);
    assert_eq!(named(), configured.join("Profile 1"));
    profile_in(&configured, "Default", 200);
    assert_eq!(named(), configured.join("Default"));
}

#[cfg(unix)]
#[test]
fn a_linked_folder_never_lists_the_same_profile_twice() {
    use std::os::unix::fs::symlink;
    let home = tempfile::tempdir().unwrap();
    let new = home.path().join(".config/zen");
    used(&new, "a.default", 100);
    symlink(&new, home.path().join(".zen")).unwrap();
    assert_eq!(found(home.path()), only("zen", "a.default"));
    symlink(new.join("a.default"), new.join("linked.default")).unwrap();
    std::fs::write(
        new.join("profiles.ini"),
        "[Profile0]\nName=A\nPath=a.default\nDefault=1\n[Profile1]\nName=B\nPath=linked.default\n",
    )
    .unwrap();
    assert_eq!(found(home.path()), only("zen", "a.default"));
}
