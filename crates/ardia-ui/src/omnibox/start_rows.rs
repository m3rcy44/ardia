use ardia_state::history::{History, HistoryEntry};
use ardia_state::model::TabPin;
use ardia_state::omnibox::suggest::{Suggestion, SuggestionResult, best_by_key};
use ardia_state::settings::{NewTabCommandBar, Settings};
use ardia_state::{BrowserState, WindowId};

const DEFAULT_START_LIMIT: usize = 8;

fn frequent_pages(
    history: &History,
    now: i64,
    bookmarked: impl Fn(&str) -> bool,
) -> Vec<&HistoryEntry> {
    let mut best: Vec<(f64, String, &HistoryEntry)> = Vec::new();
    for page in history.entries() {
        let web = page.url.starts_with("https://") || page.url.starts_with("http://");
        if page.visits < 2 || !web {
            continue;
        }
        let score = history.frequent_page_score(page, bookmarked(&page.url), now);
        let at = best.partition_point(|(other, _, entry)| {
            (*other, entry.last_visit, &entry.url) > (score, page.last_visit, &page.url)
        });
        if at == DEFAULT_START_LIMIT {
            continue;
        }
        let host = ardia_state::omnibox::url::host_of(&page.url);
        if host.is_empty() {
            continue;
        }
        if let Some(old) = best.iter().position(|(_, key, _)| key == &host) {
            if old < at {
                continue;
            }
            best.remove(old);
        }
        best.insert(at, (score, host, page));
        best.truncate(DEFAULT_START_LIMIT);
    }
    best.into_iter().map(|(_, _, page)| page).collect()
}

pub(super) fn start_suggestions(
    state: &BrowserState,
    window: &WindowId,
    now: i64,
) -> SuggestionResult {
    let Some(shown) = state.window(window.as_str()) else {
        return SuggestionResult::default();
    };
    let active = shown.active_tab_ids.get(&shown.profile_id).cloned();
    let start = StartRows::of(&state.settings);
    let bookmarks = state.suggestion_bookmarks(&shown.profile_id);
    if start.frequent
        && !shown.profile_id.is_incognito()
        && let Some(history) = state.suggestion_history(&shown.profile_id)
    {
        let pages = frequent_pages(history, now, |url| {
            bookmarks.is_some_and(|tree| tree.find_url(url).is_some())
        });
        if !pages.is_empty() {
            let tabs = ardia_state::tab_share::open_tabs_by_use(state, &shown.profile_id, window);
            let items = pages
                .into_iter()
                .map(|page| Suggestion::Page {
                    url: page.url.clone(),
                    title: page.title.clone(),
                    favicon: page.favicon.clone(),
                    tab_id: tabs
                        .iter()
                        .filter(|(tab, _)| tab.url == page.url)
                        .max_by_key(|(_, used)| *used)
                        .map(|(tab, _)| tab.id.clone()),
                    bookmarked: bookmarks.is_some_and(|tree| tree.find_url(&page.url).is_some()),
                    visited: true,
                })
                .collect();
            return SuggestionResult {
                items,
                ..Default::default()
            };
        }
    }
    if start.limit == 0 || (start.compact && !start.show_pinned) {
        return SuggestionResult::default();
    }
    let tabs = ardia_state::tab_share::open_tabs_by_use(state, &shown.profile_id, &shown.id)
        .into_iter()
        .filter(|(t, _)| start.keeps(t.pin.as_ref()))
        .filter(|(t, _)| !t.url.is_empty() && Some(&t.id) != active.as_ref());
    let tabs = best_by_key(tabs, start.limit, |(_, used)| std::cmp::Reverse(*used));
    SuggestionResult {
        items: tabs
            .into_iter()
            .map(|(t, _)| Suggestion::Page {
                url: t.url.clone(),
                title: t
                    .custom_title
                    .clone()
                    .filter(|c| !c.is_empty())
                    .unwrap_or_else(|| t.title.clone()),
                favicon: t.favicon.clone(),
                tab_id: Some(t.id.clone()),
                bookmarked: bookmarks.is_some_and(|tree| tree.find_url(&t.url).is_some()),
                visited: false,
            })
            .collect(),
        ..Default::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct StartRows {
    compact: bool,
    pub(super) frequent: bool,
    show_pinned: bool,
    hide_top_apps: bool,
    limit: usize,
}

impl StartRows {
    pub(super) fn of(settings: &Settings) -> Self {
        let tabs = settings.command_bar_start.get("openTabs");
        let source = settings
            .command_bar_start
            .get("source")
            .and_then(|v| v.as_str());
        StartRows {
            compact: settings.new_tab_command_bar == NewTabCommandBar::Compact,
            frequent: settings.new_tab_command_bar == NewTabCommandBar::Expanded
                && settings.command_bar_history
                && source == Some("frequentlyVisited"),
            show_pinned: settings.command_bar_shows_pinned(),
            hide_top_apps: tabs
                .and_then(|tabs| tabs.get("hideTopApps"))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            limit: tabs
                .and_then(|t| t.get("limit"))
                .and_then(serde_json::Value::as_u64)
                .map_or(DEFAULT_START_LIMIT, |n| n as usize),
        }
    }

    fn keeps(&self, pin: Option<&TabPin>) -> bool {
        match pin {
            None => !self.compact,
            Some(TabPin::Row) => self.show_pinned,
            Some(_) => !self.compact && !self.hide_top_apps,
        }
    }
}
