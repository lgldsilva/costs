use super::*;
use crate::quota::testutil::Fixture;

#[test]
fn missing_file_is_an_empty_store_with_fallback() {
    let t = Fixture::new();
    let s = load(&t).unwrap();
    assert!(s.harness_fallback);
    assert!(s.providers().is_empty());
}

#[test]
fn one_or_many_keys_trimmed_and_deduplicated() {
    let t = Fixture::new();
    t.write_credentials("[keys]\nzai = \" a \"\ndeepseek = [\"x\", \"\", \"x\", \"y\"]\nopenrouter = []\n");
    let s = load(&t).unwrap();
    assert_eq!(s.keys("zai"), ["a"]);
    assert_eq!(s.keys("deepseek"), ["x", "y"]);
    assert_eq!(s.providers(), ["deepseek", "zai"]);
}

#[test]
fn path_precedence() {
    let t = Fixture::new();
    assert_eq!(path(&t), t.config_dir().map(|d| d.join(FILE_NAME)));
    t.with_env("COSTS_HOME", "/h");
    assert_eq!(path(&t), Some(PathBuf::from("/h/credentials.toml")));
    t.with_env(PATH_ENV, "/x/c.toml");
    assert_eq!(path(&t), Some(PathBuf::from("/x/c.toml")));
}

#[test]
fn put_prepends_or_appends_and_remove() {
    let mut s = Store::default();
    s.put("zai", "old", false);
    s.put("zai", "new", false);
    s.put("zai", "spare", true);
    s.put("zai", "old", true);
    assert_eq!(s.keys("zai"), ["new", "spare", "old"]);
    assert!(s.remove("zai"));
    assert!(!s.remove("zai"));
    assert!(s.keys("zai").is_empty());
}

#[test]
fn save_round_trips_privately_and_leaves_no_temp_file() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("new/sub/credentials.toml");
    let mut s = Store {
        harness_fallback: false,
        ..Store::default()
    };
    s.put("opencode-go", "k1", false);
    save(&p, &s).unwrap();
    s.put("opencode-go", "k2", false);
    save(&p, &s).unwrap();
    assert_eq!(load_from(&p).unwrap(), s);
    assert!(
        std::fs::read_to_string(&p)
            .unwrap()
            .starts_with("# Gerenciado por `costs auth`")
    );
    let leftovers: Vec<_> = std::fs::read_dir(p.parent().unwrap()).unwrap().flatten().collect();
    assert_eq!(leftovers.len(), 1, "{leftovers:?}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&p), 0o600);
        assert_eq!(mode(p.parent().unwrap()), 0o700);
    }
}

#[cfg(unix)]
#[test]
fn group_readable_file_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let t = Fixture::new();
    let p = t.write_credentials("[keys]\nzai = \"k\"\n");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o640)).unwrap();
    let err = load(&t).unwrap_err();
    assert!(matches!(err, StoreError::Insecure { mode: 0o640, .. }), "{err}");
    assert!(err.to_string().contains("chmod 600"));
}

#[test]
fn invalid_toml_error_does_not_echo_the_key() {
    let t = Fixture::new();
    t.write_credentials("[keys]\nzai = \"sekret-unterminated\n");
    let err = load(&t).unwrap_err().to_string();
    assert!(err.contains("toml inválido"), "{err}");
    assert!(!err.contains("sekret"), "{err}");
}

#[test]
fn debug_shows_counts_not_keys() {
    let mut s = Store::default();
    s.put("zai", "sekret-1", false);
    let dbg = format!("{s:?}");
    assert!(dbg.contains("\"zai\": 1"), "{dbg}");
    assert!(!dbg.contains("sekret"));
}

#[test]
fn api_key_provider_table() {
    assert_eq!(env_vars("zai"), ["ZAI_API_KEY", "Z_AI_API_KEY"]);
    assert!(env_vars("claude").is_empty());
    assert!(is_api_key_provider("opencode-go"));
    assert!(!is_api_key_provider("codex"));
}

#[test]
fn unreadable_path_is_an_io_error_and_no_config_dir_is_empty() {
    let dir = tempfile::tempdir().unwrap();
    let err = load_from(dir.path()).unwrap_err();
    assert!(matches!(err, StoreError::Io { .. }), "{err}");
    struct Bare;
    impl Env for Bare {
        fn var(&self, _: &str) -> Option<String> {
            None
        }
        fn home(&self) -> Option<PathBuf> {
            None
        }
    }
    assert_eq!(path(&Bare), None);
    assert_eq!(load(&Bare).unwrap(), Store::default());
}

#[test]
fn save_into_a_file_path_fails_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("not-a-dir");
    std::fs::write(&blocker, "x").unwrap();
    let err = save(&blocker.join("credentials.toml"), &Store::default()).unwrap_err();
    assert!(matches!(err, StoreError::Io { .. }), "{err}");
}
