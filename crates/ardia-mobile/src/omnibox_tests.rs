use super::*;
use crate::Core;
use crate::tests::config;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_eviction_rebuild_never_exposes_a_partial_patch() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(config(dir.path(), None)).await.unwrap();
    let inner = &core.inner;
    {
        let _build = inner.omnibox.lock_build();
        let urls: Vec<_> = (0..INDEXED_HISTORY)
            .map(|n| format!("https://page{n}.example/"))
            .collect();
        let index = IncrementalIndex::build(
            urls.iter().map(|url| PageRow {
                url,
                title: "",
                favicon: None,
                visits: 1,
                last_visit: 1,
            }),
            [],
        );
        drop(installed(inner, index));
        let conn = rusqlite::Connection::open(
            dir.path()
                .join("Core")
                .join(ardia_mobile_store::DATABASE_FILE),
        )
        .unwrap();
        conn.execute_batch("DROP TABLE bookmarks").unwrap();
        assert!(patched(inner, &urls[..2]).is_err());
        let slot = inner.omnibox.index.read();
        assert!(
            slot.is_none(),
            "a reader can still see {} pages after the first deletion",
            slot.as_ref().unwrap().ranking.len()
        );
    }
    core.close().await.unwrap();
}

fn typed(limit: u32) -> SuggestOptions {
    SuggestOptions {
        limit,
        now_ms: 10,
        current_tab_id: None,
        current_url: None,
        prevent_inline: false,
        remote: RemoteSuggestions {
            queries: Vec::new(),
            sites: Vec::new(),
        },
    }
}

fn opening(url: &str, is_private: bool) -> ardia_mobile_store::TabAction {
    ardia_mobile_store::TabAction::Open {
        request: ardia_mobile_store::OpenRequest {
            url: url.to_owned(),
            title: None,
            origin: ardia_mobile_store::TabOrigin::Typed,
            is_private,
            after: None,
            selecting: true,
            space_id: None,
            received: None,
            pinned_key: None,
        },
    }
}

fn google() -> SearchConfig {
    SearchConfig {
        engine_id: "google".to_owned(),
        custom_engines: Vec::new(),
        website_first: true,
        switch_to_open_tab: true,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tab_change_finishes_while_a_ranking_is_still_open() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(config(dir.path(), None)).await.unwrap();
    let tabs = core.tabs();
    tabs.apply(opening("https://first.example/", false), 1)
        .unwrap();
    let omnibox = core.omnibox();
    omnibox
        .suggest("first".to_owned(), typed(8), None)
        .await
        .unwrap();

    let (reached, at_ranking) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    core.inner.omnibox.pause_next_ranking(move || {
        reached.send(()).unwrap();
        released.recv().unwrap();
    });
    let ranking = {
        let omnibox = core.omnibox();
        std::thread::spawn(move || omnibox.suggest_warm("first".to_owned(), typed(8)))
    };
    at_ranking.recv().unwrap();

    let tabs_held = core.inner.store.tabs_are_locked();
    let config_held = core.inner.omnibox.config.is_locked();
    let changed_first = !tabs_held && !config_held && {
        let changing = std::thread::spawn(move || {
            tabs.apply(opening("https://second.example/", false), 2)
                .unwrap();
            omnibox.configure(google()).unwrap();
        });
        changing.join().unwrap();
        !ranking.is_finished()
    };
    release.send(()).unwrap();
    let ranked = ranking.join().unwrap().unwrap();

    assert!(!tabs_held, "a ranking holds the tabs lock");
    assert!(!config_held, "a ranking holds the search settings lock");
    assert!(changed_first);
    assert_ne!(ranked.items, Vec::new());
    assert_eq!(core.tabs().snapshot().open.len(), 2);
    core.close().await.unwrap();
}

fn copied(core: &Core) -> Arc<[RankedTab]> {
    core.inner
        .omnibox
        .ranked_tabs
        .copied_from(&core.inner.store)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn typing_shares_one_copy_of_the_tabs_until_they_change() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(config(dir.path(), None)).await.unwrap();
    let tabs = core.tabs();
    tabs.apply(opening("https://first.example/", false), 1)
        .unwrap();
    let first = copied(&core);
    assert!(Arc::ptr_eq(&first, &copied(&core)));

    tabs.apply(opening("https://second.example/", false), 2)
        .unwrap();
    let second = copied(&core);
    assert_eq!(second.len(), 2);

    let private = tabs
        .apply(opening("https://private.example/", true), 3)
        .unwrap()
        .opened
        .unwrap();
    let patch = ardia_mobile_store::TabPatch {
        title: Some("Renamed".to_owned()),
        ..ardia_mobile_store::TabPatch::default()
    };
    assert!(copied(&core).iter().any(|t| t.url == private.url));
    tabs.apply(
        ardia_mobile_store::TabAction::Update {
            id: private.id,
            patch,
        },
        4,
    )
    .unwrap();
    assert!(copied(&core).iter().any(|t| t.title == "Renamed"));
    tabs.apply(ardia_mobile_store::TabAction::CloseAllPrivate, 5)
        .unwrap();
    assert_eq!(copied(&core).len(), 2);
    core.close().await.unwrap();
}
