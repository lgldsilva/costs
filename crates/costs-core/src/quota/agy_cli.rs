//! Consulta ativa da quota do Antigravity: `agy -p /usage` em modo plan. O comando
//! `/usage` é local ao CLI (zero turnos, zero tokens) e usa o login já feito no `agy`.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::env::Env;

/// O CostsPreview mata `costs quota` após 8 s e aí não relê nenhum provider: o `agy`
/// (3,5–4,6 s medidos) desiste em 6 s (`--print-timeout`) e é morto em 6,5 s.
const HARD_TIMEOUT: Duration = Duration::from_millis(6_500);
const POLL: Duration = Duration::from_millis(100);
const ARGS: [&str; 9] = [
    "-p",
    "/usage",
    "--sandbox",
    "--mode",
    "plan",
    "--output-format",
    "json",
    "--print-timeout",
    "6s",
];

/// `$COSTS_AGY_BIN`, senão `agy` no `PATH`, senão `~/.local/bin/agy` (o launchd e o
/// app nativo rodam com um `PATH` mínimo).
pub fn find_bin(env: &dyn Env) -> Option<PathBuf> {
    if let Some(bin) = env.var("COSTS_AGY_BIN") {
        return Some(PathBuf::from(bin));
    }
    let in_path = env
        .var("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .map(|dir| dir.join("agy"));
    let fallback = env.home().map(|h| h.join(".local/bin/agy"));
    in_path.chain(fallback).find(|p| is_executable(p))
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Roda o CLI com limite de tempo; stdout só se saiu com sucesso.
pub fn run_usage(bin: &Path) -> Result<String, String> {
    run_with(bin, HARD_TIMEOUT).ok_or_else(|| format!("{} falhou ou passou do limite", bin.display()))
}

fn run_with(bin: &Path, timeout: Duration) -> Option<String> {
    let mut child = Command::new(bin)
        .args(ARGS)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    // lê em paralelo: um pipe cheio travaria o filho antes do `try_wait` ver a saída
    let reader = std::thread::spawn(move || {
        let mut out = String::new();
        stdout.read_to_string(&mut out).ok().map(|_| out)
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(POLL),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let out = reader.join().ok()??;
    status.success().then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quota::testutil::Fixture;

    #[cfg(unix)]
    fn script(t: &Fixture, rel: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        t.write_home(rel, body);
        let p = t.home_path(rel);
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    /// Regressão (review do PR público #15): o CostsPreview mata `costs quota` após 8 s
    /// (`StatusLoader`) e aí não relê nenhum provider. Com 30 s aqui, um `agy` lento
    /// derrubava o refresh inteiro em vez de cair no payload do statusline.
    #[test]
    fn hard_timeout_fits_the_app_quota_budget() {
        const APP_QUOTA_BUDGET: Duration = Duration::from_secs(8);
        // margem para o resto do `costs quota` (os providers HTTP rodam em paralelo)
        assert!(HARD_TIMEOUT + Duration::from_secs(1) < APP_QUOTA_BUDGET);
        let print_timeout = ARGS[ARGS.len() - 1].trim_end_matches('s').parse::<u64>().unwrap();
        assert!(
            Duration::from_secs(print_timeout) < HARD_TIMEOUT,
            "o agy desiste antes do kill"
        );
    }

    #[cfg(unix)]
    #[test]
    fn hung_cli_is_killed_at_the_deadline() {
        let t = Fixture::new();
        let hung = script(&t, "hung.sh", "#!/bin/sh\nexec sleep 30\n");
        let start = Instant::now();
        assert_eq!(run_with(&hung, Duration::from_millis(300)), None);
        assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
    }

    #[test]
    fn explicit_bin_wins() {
        let t = Fixture::new();
        t.with_env("COSTS_AGY_BIN", "/opt/agy");
        assert_eq!(find_bin(&t), Some(PathBuf::from("/opt/agy")));
    }

    #[cfg(unix)]
    #[test]
    fn path_then_local_bin_fallback() {
        let t = Fixture::new();
        assert_eq!(find_bin(&t), None, "sem CLI instalado");
        let local = script(&t, ".local/bin/agy", "#!/bin/sh\n");
        assert_eq!(find_bin(&t), Some(local));
        let in_path = script(&t, "bin/agy", "#!/bin/sh\n");
        t.with_env("PATH", t.home_path("bin").to_str().unwrap());
        assert_eq!(find_bin(&t), Some(in_path));
    }

    #[cfg(unix)]
    #[test]
    fn run_usage_returns_stdout_only_on_success() {
        let t = Fixture::new();
        let ok = script(
            &t,
            "ok.sh",
            "#!/bin/sh\n[ \"$2\" = /usage ] && echo '{\"status\":\"SUCCESS\"}'\n",
        );
        assert_eq!(run_usage(&ok).as_deref(), Ok("{\"status\":\"SUCCESS\"}\n"));
        let fail = script(&t, "fail.sh", "#!/bin/sh\necho partial\nexit 1\n");
        assert!(run_usage(&fail).is_err());
        assert!(run_usage(&t.home_path("missing")).is_err());
    }
}
