use std::collections::BTreeMap;

use serde_json::Value;

use crate::state_files::Saved;

#[derive(Default)]
pub(super) struct Loaded {
    pub(super) entries: BTreeMap<String, Value>,
    pub(super) damaged_on_disk: bool,
    pub(super) missing_on_disk: bool,
}

impl From<Saved<BTreeMap<String, Value>>> for Loaded {
    fn from(saved: Saved<BTreeMap<String, Value>>) -> Self {
        let damaged_on_disk = saved == Saved::Damaged;
        let missing_on_disk = saved == Saved::Missing;
        let entries = match saved {
            Saved::Good(entries) => entries,
            Saved::Missing | Saved::Damaged => BTreeMap::new(),
        };
        Loaded {
            entries,
            damaged_on_disk,
            missing_on_disk,
        }
    }
}
