use super::*;

pub(super) fn relist(data: &mut SessionData, now: Millis) -> usize {
    let mut listed = vec![false; data.tabs.len()];
    for window in data.windows.values() {
        for id in &window.tab_ids {
            if let Some((at, _, tab)) = data.tabs.get_full(id)
                && tab.window_id == window.id
            {
                listed[at] = true;
            }
        }
    }
    if listed.iter().all(|listed| *listed) {
        return 0;
    }
    let default_only = ProfileId::default_profile();
    let loads = |profile: &ProfileId| {
        data.profiles.contains_key(profile)
            || (data.profiles.is_empty() && *profile == default_only)
    };
    let unlisted: Vec<(TabId, WindowId, ProfileId)> = data
        .tabs
        .values()
        .zip(listed)
        .filter_map(|(tab, listed)| (!listed).then_some(tab))
        .filter(|tab| tab.is_pinned() || !crate::tabs::is_blank_address(&tab.url))
        .filter(|tab| loads(&tab.profile_id))
        .map(|tab| {
            (
                tab.id.clone(),
                tab.window_id.clone(),
                tab.profile_id.clone(),
            )
        })
        .collect();
    let found = unlisted.len();
    for (tab, window, profile) in unlisted {
        data.windows
            .entry(window.clone())
            .or_insert_with(|| BrowserWindow::new(window, WindowKind::Main, profile, now))
            .tab_ids
            .push(tab);
    }
    found
}
