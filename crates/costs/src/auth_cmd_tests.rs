use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

use costs_core::quota::HttpError;

use super::*;

const DS: &str = "https://api.deepseek.com/";
const DS_OK: &str = r#"{"balance_infos":[{"currency":"USD","total_balance":"3"}]}"#;

struct World {
    dir: tempfile::TempDir,
    vars: RefCell<HashMap<String, String>>,
}

impl Env for World {
    fn var(&self, key: &str) -> Option<String> {
        self.vars.borrow().get(key).cloned()
    }
    fn home(&self) -> Option<PathBuf> {
        Some(self.dir.path().join("home"))
    }
    fn config_dir(&self) -> Option<PathBuf> {
        Some(self.dir.path().join("cfg"))
    }
}

impl World {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            vars: RefCell::default(),
        }
    }
    fn env(&self, k: &str, v: &str) -> &Self {
        self.vars.borrow_mut().insert(k.into(), v.into());
        self
    }
    fn cache(&self) -> PathBuf {
        self.dir.path().join("cache")
    }
    fn creds(&self) -> PathBuf {
        self.dir.path().join("cfg/credentials.toml")
    }
    fn creds_text(&self) -> String {
        std::fs::read_to_string(self.creds()).unwrap_or_default()
    }
}

/// Aceita só `Bearer <valid>` em qualquer URL.
struct Http {
    valid: &'static str,
    seen: RefCell<Vec<String>>,
}

impl HttpClient for Http {
    fn get(&self, url: &str, headers: &[(String, String)], _t: u64) -> Result<(u16, String), HttpError> {
        let auth = headers.iter().find(|h| h.0 == "Authorization").map(|h| h.1.clone());
        self.seen.borrow_mut().push(auth.clone().unwrap_or_default());
        if !url.starts_with(DS) {
            return Err(HttpError::Transport("sem rota".into()));
        }
        Ok(if auth == Some(format!("Bearer {}", self.valid)) {
            (200, DS_OK.into())
        } else {
            (401, "no".into())
        })
    }
}

#[derive(Default)]
struct FakeShell {
    interactive: bool,
    result: Option<bool>,
    ran: RefCell<Vec<String>>,
    log: RefCell<Vec<String>>,
}

impl Shell for FakeShell {
    fn run(&self, argv: &[&str]) -> io::Result<bool> {
        self.ran.borrow_mut().push(argv.join(" "));
        self.result.ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }
    fn open_url(&self, url: &str) {
        self.log.borrow_mut().push(format!("open {url}"));
    }
    fn interactive(&self) -> bool {
        self.interactive
    }
    fn echo(&self, on: bool) {
        self.log.borrow_mut().push(format!("echo {on}"));
    }
}

fn exec(w: &World, http: &Http, shell: &FakeShell, cmd: AuthCmd, stdin: &str) -> (i32, String) {
    let cache = w.cache();
    let d = Deps {
        http,
        env: w,
        now: 1_791_600_000,
        cache_dir: &cache,
        shell,
    };
    let providers: Vec<String> = ["deepseek", "claude", "antigravity"].map(String::from).to_vec();
    let mut out = Vec::new();
    let code = run(&d, &cmd, &providers, &mut stdin.as_bytes(), &mut out).unwrap();
    (code, String::from_utf8(out).unwrap())
}

fn http(valid: &'static str) -> Http {
    Http {
        valid,
        seen: RefCell::default(),
    }
}

fn set(provider: &str) -> AuthCmd {
    AuthCmd::Set {
        provider: provider.into(),
        append: false,
        skip_check: false,
    }
}

#[test]
fn set_validates_saves_privately_and_refreshes_without_echoing_the_key() {
    let w = World::new();
    let (code, out) = exec(
        &w,
        &http("good-key"),
        &FakeShell::default(),
        set("deepseek"),
        "good-key\n",
    );
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("chave aceita") && out.contains("quota deepseek: ok"),
        "{out}"
    );
    assert!(!out.contains("good-key"));
    assert!(w.creds_text().contains("good-key"));
    assert!(costs_core::quota::read_cached("deepseek", &w.cache()).unwrap().ok);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(w.creds()).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn rejected_key_is_not_saved() {
    let w = World::new();
    let (code, out) = exec(&w, &http("other"), &FakeShell::default(), set("deepseek"), "bad\n");
    assert_eq!(code, 1);
    assert!(out.contains("nada foi gravado"), "{out}");
    assert!(!w.creds().exists());
}

#[test]
fn interactive_set_hides_input_and_warns_about_env_precedence() {
    let w = World::new();
    w.env("DEEPSEEK_API_KEY", "stale-env");
    let shell = FakeShell {
        interactive: true,
        ..FakeShell::default()
    };
    let (code, out) = exec(&w, &http("new"), &shell, set("deepseek"), "new\n");
    assert_eq!(code, 0, "{out}");
    assert_eq!(*shell.log.borrow(), ["echo false", "echo true"]);
    assert!(out.contains("não aparece na tela"));
    assert!(out.contains("aviso: DEEPSEEK_API_KEY no ambiente"), "{out}");
}

#[test]
fn set_refuses_oauth_providers_and_empty_keys() {
    let w = World::new();
    let shell = FakeShell::default();
    let cache = w.cache();
    let h = http("x");
    let d = Deps {
        http: &h,
        env: &w,
        now: 0,
        cache_dir: &cache,
        shell: &shell,
    };
    let mut out = Vec::new();
    let e = run(&d, &set("claude"), &[], &mut "k\n".as_bytes(), &mut out).unwrap_err();
    assert!(e.to_string().contains("costs auth login claude"));
    let e = run(&d, &set("deepseek"), &[], &mut "\n".as_bytes(), &mut out).unwrap_err();
    assert!(e.to_string().contains("nenhuma chave"));
}

#[test]
fn test_reports_each_source_and_fails_without_a_valid_one() {
    let w = World::new();
    w.env("DEEPSEEK_API_KEY", "env-bad");
    exec(
        &w,
        &http("file-ok"),
        &FakeShell::default(),
        set("deepseek"),
        "file-ok\n",
    );
    let only = |p: &str| AuthCmd::Test {
        providers: vec![p.into()],
    };
    let (code, out) = exec(&w, &http("file-ok"), &FakeShell::default(), only("deepseek"), "");
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("env DEEPSEEK_API_KEY") && out.contains("credencial recusada"),
        "{out}"
    );
    assert!(out.contains("credentials.toml") && out.contains(" ok"), "{out}");
    assert!(!out.contains("file-ok") && !out.contains("env-bad"));
    let (code, out) = exec(&World::new(), &http("x"), &FakeShell::default(), only("deepseek"), "");
    assert_eq!(code, 1);
    assert!(out.contains("costs auth login deepseek"), "{out}");
}

#[test]
fn status_shows_origins_and_login_routes_offline() {
    let w = World::new();
    w.env("DEEPSEEK_API_KEY", "k");
    let h = http("k");
    let (code, out) = exec(&w, &h, &FakeShell::default(), AuthCmd::Status, "");
    assert_eq!(code, 0);
    assert!(h.seen.borrow().is_empty(), "status não vai à rede");
    assert!(out.contains("ausente (crie com `costs auth set`)"), "{out}");
    assert!(out.contains("env DEEPSEEK_API_KEY"));
    assert!(out.contains("login do harness (claude auth login)"));
    assert!(out.contains("statusline do Antigravity"));
}

#[test]
fn remove_drops_the_provider() {
    let w = World::new();
    exec(&w, &http("k"), &FakeShell::default(), set("deepseek"), "k\n");
    let rm = || AuthCmd::Remove {
        provider: "deepseek".into(),
    };
    let (_, out) = exec(&w, &http("k"), &FakeShell::default(), rm(), "");
    assert!(out.contains("chaves removidas"), "{out}");
    assert!(!w.creds_text().contains("\"k\""));
    let (_, out) = exec(&w, &http("k"), &FakeShell::default(), rm(), "");
    assert!(out.contains("nenhuma chave"));
}

fn login(p: &str, pause: bool) -> AuthCmd {
    AuthCmd::Login {
        provider: p.into(),
        pause,
    }
}

#[test]
fn oauth_login_runs_the_harness_command() {
    let w = World::new();
    let shell = FakeShell {
        result: Some(true),
        ..FakeShell::default()
    };
    let (_, out) = exec(&w, &http("x"), &shell, login("claude", false), "");
    assert_eq!(*shell.ran.borrow(), ["claude auth login"]);
    assert!(out.contains("quota claude:"), "{out}");
    let failed = FakeShell {
        result: Some(false),
        ..FakeShell::default()
    };
    assert_eq!(exec(&w, &http("x"), &failed, login("codex", false), "").0, 1);
}

#[test]
fn missing_harness_binary_is_a_clear_error() {
    let w = World::new();
    let (cache, h, shell) = (w.cache(), http("x"), FakeShell::default());
    let d = Deps {
        http: &h,
        env: &w,
        now: 0,
        cache_dir: &cache,
        shell: &shell,
    };
    let e = run(&d, &login("xai", false), &[], &mut "".as_bytes(), &mut Vec::new()).unwrap_err();
    assert_eq!(e.to_string(), "grok não encontrado no PATH");
}

#[test]
fn api_key_login_opens_the_key_page_and_pause_waits_for_enter() {
    let w = World::new();
    let shell = FakeShell {
        interactive: true,
        ..FakeShell::default()
    };
    let (code, out) = exec(&w, &http("k2"), &shell, login("deepseek", true), "k2\n\n");
    assert_eq!(code, 0, "{out}");
    assert_eq!(shell.log.borrow()[0], "open https://platform.deepseek.com/api_keys");
    assert!(out.ends_with("Enter para fechar "), "{out}");
    assert!(w.creds_text().contains("k2"));
}

#[test]
fn antigravity_has_nothing_to_log_into() {
    let (code, out) = exec(
        &World::new(),
        &http("x"),
        &FakeShell::default(),
        login("antigravity", false),
        "",
    );
    assert_eq!(code, 1);
    assert!(out.contains("Antigravity CLI"), "{out}");
}

#[test]
fn cli_key_provider_list_matches_core() {
    let core: Vec<&str> = auth::API_KEY_PROVIDERS.iter().map(|p| p.0).collect();
    assert_eq!(core, crate::cli::API_KEY_PROVIDER_IDS);
}

#[test]
fn real_shell_maps_exit_status_and_missing_binaries() {
    assert!(RealShell.run(&["true"]).unwrap());
    assert!(!RealShell.run(&["false"]).unwrap());
    let e = RealShell.run(&["costs-no-such-binary-xyz"]).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::NotFound);
}

#[cfg(unix)]
#[test]
fn status_reports_an_insecure_store_and_set_refuses_to_touch_it() {
    use std::os::unix::fs::PermissionsExt;
    let w = World::new();
    exec(&w, &http("k"), &FakeShell::default(), set("deepseek"), "k\n");
    std::fs::set_permissions(w.creds(), std::fs::Permissions::from_mode(0o644)).unwrap();
    let (_, out) = exec(&w, &http("k"), &FakeShell::default(), AuthCmd::Status, "");
    assert!(out.starts_with("ERRO:") && out.contains("chmod 600"), "{out}");
    let (cache, h, shell) = (w.cache(), http("k2"), FakeShell::default());
    let d = Deps {
        http: &h,
        env: &w,
        now: 0,
        cache_dir: &cache,
        shell: &shell,
    };
    let e = run(&d, &set("deepseek"), &[], &mut "k2\n".as_bytes(), &mut Vec::new()).unwrap_err();
    assert!(e.to_string().contains("chmod 600"), "{e}");
}

#[test]
fn status_counts_providers_of_an_existing_store() {
    let w = World::new();
    exec(&w, &http("k"), &FakeShell::default(), set("deepseek"), "k\n");
    let (_, out) = exec(&w, &http("k"), &FakeShell::default(), AuthCmd::Status, "");
    assert!(out.contains("1 provedor(es) · fallback pi/opencode ligado"), "{out}");
    assert!(out.contains("credentials.toml"), "{out}");
}

#[test]
fn unvalidated_key_is_saved_with_a_warning_and_skip_check_skips_the_api() {
    let w = World::new();
    w.env("DEEPSEEK_API_KEY", "");
    let offline = Http {
        valid: "never",
        seen: RefCell::default(),
    };
    // URL fora da rota simula falha de rede só na validação: usa um provider sem rota
    let (code, out) = exec(&w, &offline, &FakeShell::default(), set("openrouter"), "or-key\n");
    assert!(out.contains("não deu para validar"), "{out}");
    assert_eq!(code, 1, "a quota continua sem resposta");
    assert!(w.creds_text().contains("or-key"));
    let skip = AuthCmd::Set {
        provider: "zai".into(),
        append: true,
        skip_check: true,
    };
    let (_, out) = exec(&w, &offline, &FakeShell::default(), skip, "z\n");
    assert!(!out.contains("validar") && out.contains("(reserva)"), "{out}");
}
