use ardia_state::history::{History, HistoryEntry};
use ardia_state::model::TabPin;
use ardia_state::omnibox::suggest::{Suggestion, SuggestionResult, best_by_key, with_root_slash};
use ardia_state::settings::{NewTabCommandBar, Settings};
use ardia_state::{BrowserState, TabId, WindowId};

const DEFAULT_START_LIMIT: usize = 8;

pub(super) fn same_destination(left: &str, right: &str) -> bool {
    left == right
        || (left.len().abs_diff(right.len()) == 1
            && with_root_slash(left) == with_root_slash(right))
}

fn frequent_pages<'a>(
    history: &'a History,
    now: i64,
    excluded_urls: [Option<&str>; 3],
) -> Vec<&'a HistoryEntry> {
    let mut best: Vec<(f64, String, &HistoryEntry)> = Vec::new();
    for page in history.entries() {
        if page.visits < 2
            || excluded_urls
                .iter()
                .flatten()
                .any(|url| same_destination(url, &page.url))
        {
            continue;
        }
        let score = page.frecency(now);
        let at = best.partition_point(|(other, _, entry)| {
            (*other, entry.last_visit, &entry.url) > (score, page.last_visit, &page.url)
        });
        if at == DEFAULT_START_LIMIT {
            continue;
        }
        let Some(address) = page
            .url
            .strip_prefix("https://")
            .or_else(|| page.url.strip_prefix("http://"))
        else {
            continue;
        };
        if address
            .split(['/', '?', '#'])
            .next()
            .is_some_and(|authority| authority.contains('@'))
        {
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
    origin: Option<&TabId>,
) -> SuggestionResult {
    let Some(shown) = state.window(window.as_str()) else {
        return SuggestionResult::default();
    };
    let active = shown.active_tab_ids.get(&shown.profile_id).cloned();
    let start = StartRows::of(&state.settings);
    if start.frequent
        && !shown.profile_id.is_incognito()
        && let Some(history) = state.suggestion_history(&shown.profile_id)
    {
        let current = super::CommandPanel::shown_tab(state, window);
        let excluded_urls = [origin, current, active.as_ref()].map(|id| {
            id.and_then(|id| state.tab(id.as_str()))
                .map(|t| t.url.as_str())
        });
        let pages = frequent_pages(history, now, excluded_urls);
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
                        .filter(|(tab, _)| {
                            state.settings.command_bar_switch_to_tab
                                && Some(&tab.id) != current
                                && Some(&tab.id) != origin
                                && Some(&tab.id) != active.as_ref()
                                && same_destination(&tab.url, &page.url)
                        })
                        .max_by_key(|(_, used)| *used)
                        .map(|(tab, _)| tab.id.clone()),
                    bookmarked: false,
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
                bookmarked: false,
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
        StartRows {
            compact: settings.new_tab_command_bar == NewTabCommandBar::Compact,
            frequent: settings.shows_frequent_pages(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "local history ranking timings"]
    fn measure_frequent_history_scan() {
        let now = 100 * 86_400_000;
        for count in [1_000, 10_000, 100_000] {
            let history = History::from_entries((0..count).map(|i| {
                HistoryEntry {
                    url: format!("https://site{}.test/page/{i}", i % 1000),
                    title: format!("Page {i}"),
                    favicon: None,
                    last_visit: now - i * 1_000,
                    visits: 2 + (i % 40) as u32,
                    visit_times: (0..ardia_state::history::MAX_VISIT_TIMES)
                        .map(|j| now - i * 1_000 - j as i64 * 86_400_000)
                        .collect(),
                }
            }));
            let mut elapsed = Vec::new();
            for _ in 0..21 {
                let start = std::time::Instant::now();
                let rows = frequent_pages(std::hint::black_box(&history), now, [None; 3]);
                elapsed.push(start.elapsed());
                assert_eq!(rows.len(), 8);
            }
            elapsed.sort_unstable();
            eprintln!("{count}: median {:?}, p95 {:?}", elapsed[10], elapsed[19]);
        }
    }
}
