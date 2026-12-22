use ardia_state::platform::{Platform, PlatformProfile};

const DELETE_PROFILE_WARNING: &str =
    "All data associated with this Profile will be removed. This action cannot be undone.";
const DATA_STAYS_WARNING: &str = "This Profile will be removed from Ardia, but its browsing data stays on this computer. This action cannot be undone.";
const ONLY_CONTAINERS_WARNING: &str = "This Profile will be removed from Ardia, and the data of its containers will be deleted. The rest of its browsing data stays on this computer. This action cannot be undone.";
const DELETE_PROFILE: &str = "Delete Profile";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeletedData {
    Everything,
    OnlyContainers,
    Nothing,
}

pub type DeletedReply = futures::channel::oneshot::Receiver<DeletedData>;

impl DeletedData {
    pub fn decide(
        platform: Platform,
        default_folder: bool,
        shared: bool,
        has_containers: bool,
    ) -> Self {
        let capabilities = PlatformProfile::for_os(platform).capabilities;
        let has_containers = has_containers && capabilities.tab_containers();
        match (shared, has_containers) {
            (true, true) => Self::OnlyContainers,
            (true, false) => Self::Nothing,
            (false, _) if default_folder => Self::Nothing,
            (false, _) => Self::Everything,
        }
    }

    fn warning(self) -> &'static str {
        match self {
            Self::Everything => DELETE_PROFILE_WARNING,
            Self::OnlyContainers => ONLY_CONTAINERS_WARNING,
            Self::Nothing => DATA_STAYS_WARNING,
        }
    }
}

pub fn delete_profile_question(name: &str, deleted: DeletedData) -> crate::host::Confirmation {
    delete_profile_question_on(Platform::current(), name, deleted)
}

pub fn delete_profile_question_on(
    platform: Platform,
    name: &str,
    deleted: DeletedData,
) -> crate::host::Confirmation {
    crate::host::Confirmation {
        title: if PlatformProfile::for_os(platform)
            .chrome
            .inline_delete_profile_dialog
        {
            crate::i18n::tf("Delete “{name}”?", &[("name", name)])
        } else {
            format!("Delete “{name}”?")
        },
        message: deleted.warning().to_owned(),
        confirm: DELETE_PROFILE.to_owned(),
        destructive: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_profile_loses_only_containers_and_only_where_there_are_any() {
        for (platform, containers) in [
            (Platform::Mac, DeletedData::OnlyContainers),
            (Platform::Linux, DeletedData::OnlyContainers),
            (Platform::Windows, DeletedData::Nothing),
        ] {
            for default_folder in [false, true] {
                let decide =
                    |shared, own| DeletedData::decide(platform, default_folder, shared, own);
                assert_eq!(decide(true, true), containers);
                assert_eq!(decide(true, false), DeletedData::Nothing);
                let unshared = if default_folder {
                    DeletedData::Nothing
                } else {
                    DeletedData::Everything
                };
                assert_eq!([decide(false, true), decide(false, false)], [unshared; 2]);
            }
        }
    }
}
