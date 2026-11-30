use super::*;
use crate::quota::PROVIDERS;
use crate::quota::testutil::{FakeHttp, Fixture};

const DS_URL: &str = "https://api.deepseek.com/";
const DS_BODY: &str = r#"{"balance_infos":[{"currency":"USD","total_balance":"3"}]}"#;

#[test]
fn every_provider_has_a_login_route() {
    for p in PROVIDERS {
        assert!(login_for(p).is_some(), "{p}");
    }
    assert!(login_for("copilot").is_none());
    for (p, _) in API_KEY_PROVIDERS {
        assert!(
            matches!(login_for(p), Some(Login::ApiKey { url }) if url.starts_with("https://")),
            "{p}"
        );
    }
    assert_eq!(login_for("codex"), Some(Login::Command(&["codex", "login"])));
}

#[test]
fn only_credential_errors_with_an_action_offer_login() {
    assert!(can_login("zai", "nokey"));
    assert!(can_login("claude", "expired"));
    assert!(can_login("xai", "auth"));
    assert!(!can_login("claude", "http"));
    assert!(!can_login("deepseek", "parse"));
    assert!(!can_login("antigravity", "nocred"), "nada a logar pelo costs");
    assert!(needs_login("nocred") && !needs_login("http"));
}

#[test]
fn probe_uses_only_the_pinned_key_and_never_writes_cache() {
    let t = Fixture::new();
    t.with_env("DEEPSEEK_API_KEY", "env-key");
    let http = FakeHttp::new().route(DS_URL, 200, DS_BODY);
    let r = probe("deepseek", Some("pinned"), (&http, &t), t.now, &t.cache_dir());
    assert_eq!(r, Ok(()));
    assert!(http.header_seen("Authorization", "Bearer pinned"));
    assert!(!http.header_seen("Authorization", "Bearer env-key"));
    assert_eq!(std::fs::read_dir(t.cache_dir()).unwrap().count(), 0);
}

#[test]
fn probe_reports_failure_codes() {
    let t = Fixture::new();
    let rejected = FakeHttp::new().route(DS_URL, 401, "no");
    let probe_ds = |http: &FakeHttp, pin| probe("deepseek", pin, (http, &t), t.now, &t.cache_dir());
    assert_eq!(probe_ds(&rejected, Some("bad")), Err("auth"));
    assert_eq!(probe_ds(&rejected, None), Err("nokey"));
    assert_eq!(
        probe("copilot", None, (&rejected, &t), t.now, &t.cache_dir()),
        Err("nocred")
    );
}

#[test]
fn sources_lists_where_each_key_came_from() {
    let t = Fixture::new();
    t.with_env("OPENROUTER_API_KEY", "e");
    t.write_credentials("[keys]\nopenrouter = \"f\"\n");
    let got: Vec<Source> = sources("openrouter", &t, t.now, &t.cache_dir())
        .into_iter()
        .map(|c| c.source)
        .collect();
    assert_eq!(got, [Source::Env("OPENROUTER_API_KEY".into()), Source::File]);
}
