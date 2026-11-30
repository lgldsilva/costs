//! API pública para `costs auth`: fontes de credencial, teste de chave e como relogar.

use std::path::Path;

use super::creds::{Ctx, Failure};
use super::env::{Env, HttpClient, UreqClient};
pub use super::keys::{Credential, Source};
pub use super::secrets::{
    API_KEY_PROVIDERS, Store, StoreError, is_api_key_provider, load_from, path as store_path, save,
};

/// Como renovar a credencial de um provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Login {
    /// Gera a chave nesta página e grava com `costs auth set`.
    ApiKey { url: &'static str },
    /// Login OAuth do próprio harness (o costs nunca renova o token sozinho: a rotação
    /// do refresh token deslogaria o harness).
    Command(&'static [&'static str]),
    /// Não há login a fazer pelo costs.
    Manual(&'static str),
}

pub fn login_for(provider: &str) -> Option<Login> {
    Some(match provider {
        "claude" => Login::Command(&["claude", "auth", "login"]),
        "codex" => Login::Command(&["codex", "login"]),
        "xai" => Login::Command(&["grok", "login"]),
        "zai" => Login::ApiKey {
            url: "https://z.ai/manage-apikey/apikey-list",
        },
        "opencode-go" => Login::ApiKey {
            url: "https://opencode.ai/auth",
        },
        "deepseek" => Login::ApiKey {
            url: "https://platform.deepseek.com/api_keys",
        },
        "openrouter" => Login::ApiKey {
            url: "https://openrouter.ai/settings/keys",
        },
        "antigravity" => Login::Manual("abra o Antigravity CLI (agy) e entre na conta: a cota vem de agy /usage"),
        _ => return None,
    })
}

/// Erro que o usuário resolve logando de novo ou trocando a chave.
pub fn needs_login(code: &str) -> bool {
    matches!(code, "nocred" | "expired" | "auth" | "nokey")
}

/// `costs auth login <provider>` resolve este erro?
pub fn can_login(provider: &str, code: &str) -> bool {
    needs_login(code) && matches!(login_for(provider), Some(Login::ApiKey { .. } | Login::Command(_)))
}

/// Chaves candidatas do provider de API key, na ordem em que a quota as tenta.
pub fn sources(provider: &str, env: &dyn Env, now: i64, cache_dir: &Path) -> Vec<Credential> {
    let ctx = Ctx {
        http: &UreqClient,
        env,
        now,
        enrich_resets: false,
        cache_dir,
        pin: None,
    };
    ctx.credentials(provider)
}

/// Consulta o provider sem tocar no cache. Com `pin`, usa só essa chave.
/// Devolve o código de erro (`auth`, `nokey`, `http`...) da falha.
pub fn probe(
    provider: &str,
    pin: Option<&str>,
    (http, env): (&dyn HttpClient, &dyn Env),
    now: i64,
    cache_dir: &Path,
) -> Result<(), &'static str> {
    if !super::PROVIDERS.contains(&provider) {
        return Err(Failure::NoCred.code());
    }
    let ctx = Ctx {
        http,
        env,
        now,
        enrich_resets: false,
        cache_dir,
        pin,
    };
    super::run_provider(provider, &ctx).map(drop).map_err(Failure::code)
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
