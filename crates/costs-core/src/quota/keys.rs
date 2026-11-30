//! Resolução de API keys com origem rastreável: env → `credentials.toml` → harnesses.

use std::fmt;

use super::creds::{Ctx, Failure, str_at};
use super::secrets;

/// De onde veio uma credencial (exibível: nunca contém o valor).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Env(String),
    File,
    Pi,
    OpenCode,
    /// Chave passada explicitamente (`costs auth set`/`test`).
    Pinned,
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Env(name) => write!(f, "env {name}"),
            Self::File => f.write_str(secrets::FILE_NAME),
            Self::Pi => f.write_str("pi (auth.json)"),
            Self::OpenCode => f.write_str("opencode (auth.json)"),
            Self::Pinned => f.write_str("informada"),
        }
    }
}

/// Uma chave candidata. `Debug` não mostra o valor.
#[derive(Clone, PartialEq, Eq)]
pub struct Credential {
    pub value: String,
    pub source: Source,
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credential")
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

impl Ctx<'_> {
    /// Candidatas distintas, em ordem: env, `credentials.toml` e, com `harness_fallback`,
    /// os `auth.json` do pi/opencode (o harness de `AI_USAGE_HARNESS` primeiro).
    /// `credentials.toml` inseguro ou ilegível é ignorado aqui; `costs auth` o relata.
    pub fn credentials(&self, provider: &str) -> Vec<Credential> {
        if let Some(key) = self.pin {
            return vec![Credential {
                value: key.to_owned(),
                source: Source::Pinned,
            }];
        }
        let store = secrets::load(self.env).unwrap_or_default();
        let mut found: Vec<Credential> = secrets::env_vars(provider)
            .iter()
            .filter_map(|v| self.env.var(v).map(|k| (k, Source::Env((*v).to_owned()))))
            .chain(store.keys(provider).into_iter().map(|k| (k, Source::File)))
            .map(|(value, source)| Credential { value, source })
            .collect();
        if store.harness_fallback {
            found.extend(self.harness_credentials(provider));
        }
        let mut out: Vec<Credential> = Vec::new();
        for c in found {
            if !out.iter().any(|o| o.value == c.value) {
                out.push(c);
            }
        }
        out
    }

    fn harness_credentials(&self, provider: &str) -> Vec<Credential> {
        let key_in = |auth: Option<serde_json::Value>| auth.and_then(|v| str_at(&v, &[provider, "key"]));
        let pi = key_in(self.pi_auth()).map(|value| Credential {
            value,
            source: Source::Pi,
        });
        let oc = key_in(self.opencode_auth()).map(|value| Credential {
            value,
            source: Source::OpenCode,
        });
        match self.harness().as_str() {
            "opencode" => oc.into_iter().chain(pi).collect(),
            _ => pi.into_iter().chain(oc).collect(),
        }
    }

    /// Tenta cada chave; só 401/403 passa para a próxima (rede/parse param na hora).
    /// Sem nenhuma chave é `NoKey`; todas recusadas é `Auth`.
    pub fn try_keys<T>(&self, provider: &str, mut call: impl FnMut(&str) -> Result<T, Failure>) -> Result<T, Failure> {
        let creds = self.credentials(provider);
        if creds.is_empty() {
            return Err(Failure::NoKey);
        }
        for c in &creds {
            match call(&c.value) {
                Err(Failure::Auth) => continue,
                other => return other,
            }
        }
        Err(Failure::Auth)
    }
}

#[cfg(test)]
#[path = "keys_tests.rs"]
mod tests;
