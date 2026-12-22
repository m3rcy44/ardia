use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::super::grants::GRANTS_FOLDER;
use super::super::manifest::ManifestV3;
use super::super::{CONTROL_PLUGIN, migrate, official};
use super::Manager;

pub const UPGRADE_FILE: &str = "browser-upgrade.json";
pub const MAX_UPGRADE_BYTES: u64 = 4 * 1024;
pub const PLUGINS_CURRENT: &str = "plugin_v3_plugins_current_after_browser_update";
pub const COMMAND_LINE_TURNED_ON: &str = "plugin_v3_command_line_turned_on_once";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UpgradeMarker {
    pub plugins_current_for: String,
    pub command_line_turned_on_once: bool,
}

pub fn marker_path(data_dir: &Path) -> PathBuf {
    data_dir.join(GRANTS_FOLDER).join(UPGRADE_FILE)
}

pub fn read_marker(data_dir: &Path) -> UpgradeMarker {
    let path = marker_path(data_dir);
    crate::plugins::folders::read_regular_capped(&path, MAX_UPGRADE_BYTES)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| UpgradeMarker {
            command_line_turned_on_once: may_exist(&path) || has_backup(&path),
            ..Default::default()
        })
}

pub fn write_marker(data_dir: &Path, marker: &UpgradeMarker) -> Result<(), String> {
    let path = marker_path(data_dir);
    let save = |bytes: &[u8]| {
        ardia_fs::durable::replace(
            &path,
            bytes,
            ardia_fs::durable::Options::keeping_backup(crate::state_files::json_object),
        )
    };
    serde_json::to_vec_pretty(marker)
        .map_err(std::io::Error::other)
        .and_then(|bytes| {
            save(&bytes)?;
            if !has_backup(&path)
                && let Err(error) = save(&bytes)
            {
                log::warn!(target: "ardia_app::plugins::v3", "the plugin update record has no backup until the next launch: {error}");
            }
            Ok(())
        })
        .map_err(|error| format!("Ardia couldn't record its plugin update progress ({error})"))
}

fn has_backup(path: &Path) -> bool {
    ardia_fs::durable::backup_path(path).is_some_and(|backup| may_exist(&backup))
}

fn may_exist(path: &Path) -> bool {
    !std::fs::symlink_metadata(path)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

enum CommandLineStep {
    TryNextLaunch,
    LeaveAsIs,
    TurnOn(Box<ManifestV3>),
}

impl Manager {
    pub fn update_plugins_for_browser(
        self: &Arc<Self>,
        version: &str,
    ) -> BTreeMap<String, Result<(), String>> {
        let before = read_marker(&self.config.data_dir);
        let mut marker = before.clone();
        let reachable = self.official_transport.lock().is_some();
        let outcomes = self.update_officials_at_start();
        if !marker.command_line_turned_on_once && !self.closing() && !self.refuses_in_safe_mode() {
            match self.command_line_step() {
                CommandLineStep::TryNextLaunch => {}
                CommandLineStep::LeaveAsIs => marker.command_line_turned_on_once = true,
                CommandLineStep::TurnOn(manifest) => {
                    let recorded = UpgradeMarker {
                        command_line_turned_on_once: true,
                        ..marker.clone()
                    };
                    match write_marker(&self.config.data_dir, &recorded) {
                        Ok(()) => {
                            marker = recorded;
                            self.turn_on_command_line(&manifest);
                        }
                        Err(problem) => {
                            log::warn!(target: "ardia_app::plugins::v3", "{CONTROL_PLUGIN} didn't turn on: {problem}");
                        }
                    }
                }
            }
        }
        let current = reachable
            && !self.closing()
            && outcomes.values().all(Result::is_ok)
            && self.official_updates_due().is_empty()
            && self.legacy_upgrades_due().is_empty();
        if current && marker.plugins_current_for != version {
            ardia_telemetry::counts::count(PLUGINS_CURRENT);
            log::info!(target: "ardia_app::plugins::v3", "installed plugins are current for Ardia {version}");
            marker.plugins_current_for = version.to_owned();
        }
        if (marker != before || !has_backup(&marker_path(&self.config.data_dir)))
            && let Err(problem) = write_marker(&self.config.data_dir, &marker)
        {
            log::warn!(target: "ardia_app::plugins::v3", "{problem}");
        }
        self.env.changed();
        outcomes
    }

    fn command_line_step(&self) -> CommandLineStep {
        let name = CONTROL_PLUGIN;
        let Some(receipt) = self.official_receipt(name) else {
            return if migrate::legacy_installed(&self.config.data_dir, name) {
                CommandLineStep::TryNextLaunch
            } else {
                CommandLineStep::LeaveAsIs
            };
        };
        if !self.intact_cached(name, &receipt) {
            log::warn!(target: "ardia_app::plugins::v3", "{name} didn't turn on: {}", official::TAMPERED_OFFICIAL);
            return CommandLineStep::TryNextLaunch;
        }
        let Some(manifest) = self.manifest(name) else {
            return CommandLineStep::TryNextLaunch;
        };
        let approved = self
            .book
            .lock()
            .get(name)
            .is_some_and(|grant| !grant.approved.is_empty());
        if !approved {
            log::info!(target: "ardia_app::plugins::v3", "{name} stays off: it was never approved, so it waits for your review in Settings › Plugins");
            return CommandLineStep::LeaveAsIs;
        }
        CommandLineStep::TurnOn(Box::new(manifest))
    }

    fn turn_on_command_line(self: &Arc<Self>, manifest: &ManifestV3) {
        let name = CONTROL_PLUGIN;
        if !self.effective(name).is_some_and(|grant| grant.enabled) {
            let (saved, landed) = self.write_book_at(|book| book.turn_on_with_access(manifest));
            if let Err(problem) = &saved {
                self.report(name, problem, landed);
                return;
            }
        }
        if let Err(problem) = self.reconcile(name) {
            log::warn!(target: "ardia_app::plugins::v3", "{name} didn't start after turning on: {problem}");
        }
        if let Err(problem) = self.env.turn_on_control() {
            log::warn!(target: "ardia_app::plugins::v3", "Command Line: couldn't turn on control: {problem}");
            return;
        }
        ardia_telemetry::counts::count(COMMAND_LINE_TURNED_ON);
        log::info!(target: "ardia_app::plugins::v3", "{name} turned on once after the browser update");
    }
}
