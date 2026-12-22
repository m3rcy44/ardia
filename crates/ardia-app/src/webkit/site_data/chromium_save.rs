use std::collections::BTreeMap;
use std::time::Duration;

use ardia_engine::Services;
use serde_json::{Value, json};

use super::{Base, Merged, PageCookie, ProfileLedger, now_ms, restore_base_key, with_deadline};
use crate::coordinator::AppCoordinator;

const SAVE_LIMIT: Duration = Duration::from_millis(1000);
const MARKER_LIFE_MS: f64 = 2_000.0;

fn marker_cookie() -> Value {
    json!({
        "name": "ardia-save",
        "value": "1",
        "domain": "ardia-save.invalid",
        "path": "/",
        "secure": true,
        "httpOnly": true,
        "sameSite": "strict",
        "sourceScheme": "secure",
        "expires": now_ms() + MARKER_LIFE_MS,
    })
}

pub(super) async fn save_chromium_cookies(app: &AppCoordinator, profile: &str) -> bool {
    let (Some(engine), Some(dir)) = (app.engine(), app.profile_dir_of(profile)) else {
        return false;
    };
    let reply = Services::new(engine.as_ref(), &dir)
        .call_secret("ac_cookies_import", json!({ "cookies": [marker_cookie()] }));
    let saved = async move { reply.await.is_ok() };
    with_deadline(saved, SAVE_LIMIT, false).await
}

pub(super) fn record_shared_cookies(
    ledger: &mut ProfileLedger,
    before: &Base,
    merged: Merged<PageCookie>,
    all_landed: bool,
    landed: Option<&BTreeMap<String, String>>,
    mut webkit_expiries: BTreeMap<String, i64>,
) {
    for key in before.keys() {
        ledger.cookies.remove(key);
        ledger.webkit_cookie_expiries.remove(key);
    }
    let mut base = merged.base;
    for (key, _) in merged.put {
        if let Some(fingerprint) = landed.and_then(|actual| actual.get(&key)) {
            webkit_expiries.remove(&key);
            base.insert(key, fingerprint.clone());
        } else if landed.is_some() || !all_landed {
            restore_base_key(before, &mut base, &key);
        } else {
            webkit_expiries.remove(&key);
        }
    }
    for (key, _) in merged.drop {
        if landed.map_or(!all_landed, |actual| actual.contains_key(&key)) {
            restore_base_key(before, &mut base, &key);
        }
    }
    webkit_expiries.retain(|key, _| base.contains_key(key));
    ledger.webkit_cookie_expiries.extend(webkit_expiries);
    ledger.cookies.extend(base);
}
