//! `costs auth`: onde estão as credenciais de quota, se funcionam, trocar chave e relogar.
//! Nunca imprime uma chave: só a origem (env, `credentials.toml`, pi, opencode).

use std::error::Error;
use std::io::{self, Read, Write};
use std::path::Path;

use costs_core::fmt::quota_error_text;
use costs_core::quota::auth::{self, Login, Source};
use costs_core::quota::{self, Env, HttpClient};

use crate::cli::AuthCmd;

type Outcome = Result<i32, Box<dyn Error>>;

/// Efeitos fora do processo (TTY, navegador, login do harness), injetáveis em testes.
pub trait Shell {
    /// Roda o comando herdando stdin/stdout/stderr; `Ok(false)` se saiu com erro.
    fn run(&self, argv: &[&str]) -> io::Result<bool>;
    fn open_url(&self, url: &str);
    fn interactive(&self) -> bool;
    /// Liga/desliga o eco do terminal (para colar a chave sem mostrá-la).
    fn echo(&self, on: bool);
}

pub struct Deps<'a> {
    pub http: &'a dyn HttpClient,
    pub env: &'a dyn Env,
    pub now: i64,
    pub cache_dir: &'a Path,
    pub shell: &'a dyn Shell,
}

pub fn run(d: &Deps, cmd: &AuthCmd, providers: &[String], input: &mut dyn Read, out: &mut dyn Write) -> Outcome {
    match cmd {
        AuthCmd::Status => status(d, providers, out),
        AuthCmd::Test { providers: only } => test(d, if only.is_empty() { providers } else { only }, out),
        AuthCmd::Set {
            provider,
            append,
            skip_check,
        } => set(d, provider, (*append, *skip_check), input, out),
        AuthCmd::Remove { provider } => remove(d, provider, out),
        AuthCmd::Login { provider, pause } => {
            let code = login(d, provider, input, out)?;
            if *pause {
                write!(out, "\nEnter para fechar ")?;
                out.flush()?;
                read_line(input)?;
            }
            Ok(code)
        }
    }
}

fn kind(provider: &str) -> &'static str {
    match auth::login_for(provider) {
        Some(Login::ApiKey { .. }) => "API key",
        Some(Login::Command(_)) => "OAuth",
        _ => "local",
    }
}

fn origin(d: &Deps, provider: &str) -> String {
    match auth::login_for(provider) {
        Some(Login::ApiKey { .. }) => {
            let found: Vec<String> = auth::sources(provider, d.env, d.now, d.cache_dir)
                .iter()
                .map(|c| c.source.to_string())
                .collect();
            if found.is_empty() {
                "nenhuma".to_owned()
            } else {
                found.join(", ")
            }
        }
        Some(Login::Command(argv)) => format!("login do harness ({})", argv.join(" ")),
        _ => "login do agy (agy /usage), senão statusline do Antigravity".to_owned(),
    }
}

fn verdict(provider: &str, result: Result<(), &str>) -> String {
    match result {
        Ok(()) => "ok".to_owned(),
        Err(code) if auth::can_login(provider, code) => {
            format!("{} → costs auth login {provider}", quota_error_text(code))
        }
        Err(code) => quota_error_text(code),
    }
}

fn store_line(d: &Deps) -> String {
    let Some(path) = auth::store_path(d.env) else {
        return "credentials.toml: sem diretório de configuração".to_owned();
    };
    match auth::load_from(&path) {
        Ok(s) if path.exists() => format!(
            "{}: {} provedor(es) · fallback pi/opencode {}",
            path.display(),
            s.providers().len(),
            if s.harness_fallback { "ligado" } else { "desligado" }
        ),
        Ok(_) => format!("{}: ausente (crie com `costs auth set`)", path.display()),
        Err(e) => format!("ERRO: {e}"),
    }
}

/// Sem rede: de onde vem cada credencial e como foi a última consulta.
fn status(d: &Deps, providers: &[String], out: &mut dyn Write) -> Outcome {
    writeln!(out, "{}\n", store_line(d))?;
    writeln!(
        out,
        "{:<12} {:<8} {:<46} última consulta",
        "provedor", "tipo", "credenciais"
    )?;
    for p in providers {
        let last = match quota::read_cached(p, d.cache_dir) {
            None => "sem cache".to_owned(),
            Some(e) if e.ok => "ok".to_owned(),
            Some(e) => verdict(p, Err(e.error.as_deref().unwrap_or("?"))),
        };
        writeln!(out, "{p:<12} {:<8} {:<46} {last}", kind(p), origin(d, p))?;
    }
    Ok(0)
}

/// Consulta a API com cada credencial, sem gravar cache. Sai 1 se algum provider
/// ficou sem nenhuma credencial válida.
fn test(d: &Deps, providers: &[String], out: &mut dyn Write) -> Outcome {
    let mut failed = 0;
    for p in providers {
        let probe = |pin: Option<&str>| auth::probe(p, pin, (d.http, d.env), d.now, d.cache_dir);
        let results: Vec<(String, Result<(), &str>)> = if auth::is_api_key_provider(p) {
            let creds = auth::sources(p, d.env, d.now, d.cache_dir);
            if creds.is_empty() {
                vec![("—".to_owned(), Err("nokey"))]
            } else {
                creds
                    .iter()
                    .map(|c| (c.source.to_string(), probe(Some(&c.value))))
                    .collect()
            }
        } else {
            vec![(kind(p).to_owned(), probe(None))]
        };
        if !results.iter().any(|r| r.1.is_ok()) {
            failed += 1;
        }
        for (source, r) in results {
            writeln!(out, "{p:<12} {source:<24} {}", verdict(p, r))?;
        }
    }
    Ok(i32::from(failed > 0))
}

/// Uma linha, byte a byte: não consome o que vem depois (ex.: o Enter do `--pause`).
fn read_line(input: &mut dyn Read) -> io::Result<String> {
    let (mut bytes, mut b) = (Vec::new(), [0u8; 1]);
    while input.read(&mut b)? == 1 && b[0] != b'\n' {
        bytes.push(b[0]);
    }
    Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
}

/// Lê a chave do stdin; num terminal, sem eco.
fn read_key(d: &Deps, provider: &str, input: &mut dyn Read, out: &mut dyn Write) -> io::Result<String> {
    if !d.shell.interactive() {
        return read_line(input);
    }
    write!(out, "Cole a API key de {provider} (não aparece na tela): ")?;
    out.flush()?;
    d.shell.echo(false);
    let key = read_line(input);
    d.shell.echo(true);
    writeln!(out)?;
    key
}

fn set(
    d: &Deps,
    provider: &str,
    (append, skip_check): (bool, bool),
    input: &mut dyn Read,
    out: &mut dyn Write,
) -> Outcome {
    if !auth::is_api_key_provider(provider) {
        return Err(format!("{provider} não usa API key; use `costs auth login {provider}`").into());
    }
    let key = read_key(d, provider, input, out)?;
    if key.is_empty() {
        return Err("nenhuma chave informada".into());
    }
    if !skip_check {
        match auth::probe(provider, Some(&key), (d.http, d.env), d.now, d.cache_dir) {
            Ok(()) => writeln!(out, "chave aceita pela API")?,
            Err("auth") => {
                writeln!(out, "chave recusada pela API (401/403): nada foi gravado")?;
                return Ok(1);
            }
            Err(code) => writeln!(
                out,
                "aviso: não deu para validar ({}); gravando assim mesmo",
                quota_error_text(code)
            )?,
        }
    }
    let path = auth::store_path(d.env).ok_or("sem diretório de configuração (defina COSTS_CREDENTIALS)")?;
    let mut store = auth::load_from(&path)?;
    store.put(provider, &key, append);
    auth::save(&path, &store)?;
    let role = if append { "reserva" } else { "preferida" };
    writeln!(out, "gravada em {} ({role})", path.display())?;
    for c in auth::sources(provider, d.env, d.now, d.cache_dir)
        .iter()
        .take_while(|c| c.value != key)
    {
        if let Source::Env(name) = &c.source {
            writeln!(out, "aviso: {name} no ambiente é tentada antes desta chave")?;
        }
    }
    refresh(d, provider, out)
}

fn remove(d: &Deps, provider: &str, out: &mut dyn Write) -> Outcome {
    let path = auth::store_path(d.env).ok_or("sem diretório de configuração")?;
    let mut store = auth::load_from(&path)?;
    if !store.remove(provider) {
        writeln!(out, "{provider}: nenhuma chave em {}", path.display())?;
        return Ok(0);
    }
    auth::save(&path, &store)?;
    writeln!(out, "{provider}: chaves removidas de {}", path.display())?;
    Ok(0)
}

/// Atualiza o cache da quota para a UI refletir a credencial nova na hora.
fn refresh(d: &Deps, provider: &str, out: &mut dyn Write) -> Outcome {
    let e = quota::fetch(provider, d.now, d.http, d.env, true, d.cache_dir);
    let state = if e.ok {
        "ok".to_owned()
    } else {
        quota_error_text(e.error.as_deref().unwrap_or("?"))
    };
    writeln!(out, "quota {provider}: {state}")?;
    Ok(i32::from(!e.ok))
}

fn login(d: &Deps, provider: &str, input: &mut dyn Read, out: &mut dyn Write) -> Outcome {
    match auth::login_for(provider) {
        None => Err(format!("provedor desconhecido: {provider}").into()),
        Some(Login::Manual(msg)) => {
            writeln!(out, "{provider}: {msg}")?;
            Ok(1)
        }
        Some(Login::ApiKey { url }) => {
            writeln!(out, "Gere ou copie a chave em {url}")?;
            if d.shell.interactive() {
                d.shell.open_url(url);
            }
            set(d, provider, (false, false), input, out)
        }
        Some(Login::Command(argv)) => {
            writeln!(out, "executando: {}", argv.join(" "))?;
            match d.shell.run(argv) {
                Ok(true) => refresh(d, provider, out),
                Ok(false) => {
                    writeln!(out, "o login de {provider} falhou")?;
                    Ok(1)
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    Err(format!("{} não encontrado no PATH", argv[0]).into())
                }
                Err(e) => Err(e.into()),
            }
        }
    }
}

/// Terminal, navegador e processos reais.
pub struct RealShell;

impl Shell for RealShell {
    fn run(&self, argv: &[&str]) -> io::Result<bool> {
        Ok(std::process::Command::new(argv[0]).args(&argv[1..]).status()?.success())
    }

    fn open_url(&self, url: &str) {
        let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        let _ = std::process::Command::new(opener)
            .arg(url)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }

    fn interactive(&self) -> bool {
        use std::io::IsTerminal;
        io::stdin().is_terminal()
    }

    fn echo(&self, on: bool) {
        if cfg!(unix) {
            let _ = std::process::Command::new("stty")
                .arg(if on { "echo" } else { "-echo" })
                .stdin(std::process::Stdio::inherit())
                .status();
        }
    }
}

#[cfg(test)]
#[path = "auth_cmd_tests.rs"]
mod tests;
