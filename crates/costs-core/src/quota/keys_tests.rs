use std::cell::RefCell;

use proptest::prelude::*;

use super::*;
use crate::quota::testutil::{FakeHttp, Fixture};

fn ctx<'a>(t: &'a Fixture, http: &'a FakeHttp, cache: &'a std::path::Path, pin: Option<&'a str>) -> Ctx<'a> {
    Ctx {
        http,
        env: t,
        now: t.now,
        enrich_resets: false,
        cache_dir: cache,
        pin,
    }
}

fn sources(t: &Fixture, provider: &str) -> Vec<(String, Source)> {
    let (http, cache) = (FakeHttp::new(), t.cache_dir());
    ctx(t, &http, &cache, None)
        .credentials(provider)
        .into_iter()
        .map(|c| (c.value, c.source))
        .collect()
}

fn harness_files(t: &Fixture, pi: &str, oc: &str) {
    t.write_home(".pi/agent/auth.json", &format!(r#"{{"zai":{{"key":"{pi}"}}}}"#));
    t.write_home(
        ".local/share/opencode/auth.json",
        &format!(r#"{{"zai":{{"key":"{oc}"}}}}"#),
    );
}

#[test]
fn env_then_file_then_harnesses_with_the_selected_one_first() {
    let t = Fixture::new();
    t.with_env("Z_AI_API_KEY", "env2");
    t.with_env("ZAI_API_KEY", "env1");
    t.write_credentials(r#"keys = { zai = ["file1", "file2"] }"#);
    harness_files(&t, "pi", "oc");
    let names = |v: Vec<(String, Source)>| v.into_iter().map(|c| c.0).collect::<Vec<_>>();
    assert_eq!(
        names(sources(&t, "zai")),
        ["env1", "env2", "file1", "file2", "pi", "oc"]
    );
    t.with_env("AI_USAGE_HARNESS", "opencode");
    assert_eq!(
        names(sources(&t, "zai")),
        ["env1", "env2", "file1", "file2", "oc", "pi"]
    );
    assert_eq!(sources(&t, "zai")[0].1, Source::Env("ZAI_API_KEY".into()));
    assert_eq!(sources(&t, "zai")[2].1, Source::File);
}

#[test]
fn harness_fallback_can_be_turned_off() {
    let t = Fixture::new();
    t.write_credentials("harness_fallback = false\n[keys]\nzai = \"mine\"\n");
    harness_files(&t, "pi", "oc");
    assert_eq!(sources(&t, "zai"), [("mine".to_owned(), Source::File)]);
}

#[cfg(unix)]
#[test]
fn world_readable_file_is_ignored() {
    use std::os::unix::fs::PermissionsExt;
    let t = Fixture::new();
    let p = t.write_credentials("[keys]\nzai = \"leaky\"\n");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(sources(&t, "zai").is_empty());
}

#[test]
fn pin_replaces_every_source() {
    let t = Fixture::new();
    t.with_env("ZAI_API_KEY", "env");
    let (http, cache) = (FakeHttp::new(), t.cache_dir());
    let creds = ctx(&t, &http, &cache, Some("pinned")).credentials("zai");
    assert_eq!(creds.len(), 1);
    assert_eq!((creds[0].value.as_str(), &creds[0].source), ("pinned", &Source::Pinned));
}

#[test]
fn try_keys_rotates_only_on_auth() {
    let t = Fixture::new();
    t.write_credentials(r#"keys = { zai = ["a", "b", "c"] }"#);
    let (http, cache) = (FakeHttp::new(), t.cache_dir());
    let c = ctx(&t, &http, &cache, None);
    let tried = RefCell::new(vec![]);
    let auth_then_ok = |k: &str| {
        tried.borrow_mut().push(k.to_owned());
        if k == "b" { Ok(k.to_owned()) } else { Err(Failure::Auth) }
    };
    assert_eq!(c.try_keys("zai", auth_then_ok), Ok("b".to_owned()));
    assert_eq!(*tried.borrow(), ["a", "b"]);
    tried.borrow_mut().clear();
    let http_err = |k: &str| -> Result<(), Failure> {
        tried.borrow_mut().push(k.to_owned());
        Err(Failure::Http)
    };
    assert_eq!(c.try_keys("zai", http_err), Err(Failure::Http));
    assert_eq!(*tried.borrow(), ["a"], "rede não troca de conta");
    assert_eq!(
        c.try_keys("zai", |_| -> Result<(), _> { Err(Failure::Auth) }),
        Err(Failure::Auth)
    );
    assert_eq!(c.try_keys("deepseek", |_| Ok(())), Err(Failure::NoKey));
}

#[test]
fn source_and_credential_never_show_the_key() {
    let c = Credential {
        value: "sekret-value".into(),
        source: Source::Env("ZAI_API_KEY".into()),
    };
    assert!(!format!("{c:?}").contains("sekret"));
    assert_eq!(c.source.to_string(), "env ZAI_API_KEY");
    assert_eq!(Source::File.to_string(), "credentials.toml");
}

#[test]
fn opencode_auth_follows_xdg_data_home() {
    let t = Fixture::new();
    t.write_home("xdg/opencode/auth.json", r#"{"zai":{"key":"xdg"}}"#);
    t.with_env("XDG_DATA_HOME", t.home_path("xdg").to_str().unwrap());
    assert_eq!(sources(&t, "zai"), [("xdg".to_owned(), Source::OpenCode)]);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]
    #[test]
    fn candidates_keep_priority_without_duplicates(
        env in "[a-c]{1,2}", file in "[a-c]{1,2}", pi in "[a-c]{1,2}", oc in "[a-c]{1,2}", harness in 0usize..3,
    ) {
        let t = Fixture::new();
        t.with_env("AI_USAGE_HARNESS", ["", "pi", "opencode"][harness]);
        t.with_env("DEEPSEEK_API_KEY", &env);
        t.write_credentials(&format!("[keys]\ndeepseek = \"{file}\"\n"));
        t.write_home(".pi/agent/auth.json", &serde_json::json!({"deepseek": {"key": pi}}).to_string());
        t.write_home(".local/share/opencode/auth.json", &serde_json::json!({"deepseek": {"key": oc}}).to_string());
        let mut expected = vec![env, file];
        if harness == 2 { expected.extend([oc, pi]) } else { expected.extend([pi, oc]) }
        let mut unique: Vec<String> = Vec::new();
        for k in expected {
            if !unique.contains(&k) { unique.push(k); }
        }
        let got: Vec<String> = sources(&t, "deepseek").into_iter().map(|c| c.0).collect();
        prop_assert_eq!(got, unique);
    }
}
