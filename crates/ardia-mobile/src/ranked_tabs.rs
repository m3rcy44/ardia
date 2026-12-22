use std::sync::Arc;

use ardia_mobile_store::Store;
use ardia_omnibox::TabId;
use ardia_omnibox::suggest::OpenTabRow;
use parking_lot::Mutex;

pub(crate) struct RankedTab {
    pub(crate) id: TabId,
    pub(crate) url: String,
    pub(crate) title: String,
    favicon: Option<String>,
}

impl RankedTab {
    pub(crate) fn row(&self) -> OpenTabRow<'_> {
        OpenTabRow {
            id: &self.id,
            url: &self.url,
            title: &self.title,
            custom_title: None,
            favicon: self.favicon.as_deref(),
        }
    }
}

type Copied = Arc<[RankedTab]>;

#[derive(Default)]
pub(crate) struct RankedTabs {
    shared: Mutex<Option<(u64, Copied)>>,
}

impl RankedTabs {
    pub(crate) fn copied_from(&self, store: &Store) -> Copied {
        store.with_tabs(|data| {
            let revision = store.revision();
            let shareable = data.privates.is_empty();
            if shareable
                && let Some((known, tabs)) = self.shared.lock().as_ref()
                && *known == revision
            {
                return Arc::clone(tabs);
            }
            let tabs: Copied = data
                .open
                .iter()
                .chain(data.privates.iter())
                .map(|tab| RankedTab {
                    id: TabId::new(&tab.id),
                    url: tab.url.clone(),
                    title: tab.title.clone(),
                    favicon: tab.favicon_url.clone(),
                })
                .collect();
            *self.shared.lock() = shareable.then(|| (revision, Arc::clone(&tabs)));
            tabs
        })
    }

    pub(crate) fn forget(&self) {
        *self.shared.lock() = None;
    }
}
