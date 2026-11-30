//! Credenciais do próprio costs: `credentials.toml` (0600) ao lado do `config.toml`.
//!
//! O binário resolve as chaves sozinho para que SwiftBar, launchd, systemd, Noctalia e
//! shell enxerguem as mesmas credenciais sem depender do ambiente herdado do processo
//! pai. Os arquivos dos harnesses (pi/opencode) ficam como fallback opcional.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use super::env::Env;

pub const FILE_NAME: &str = "credentials.toml";
/// Caminho explícito do arquivo (tem precedência sobre `COSTS_HOME` e o padrão do SO).
pub const PATH_ENV: &str = "COSTS_CREDENTIALS";
const HOME_ENV: &str = "COSTS_HOME";

/// Providers de API key e as variáveis de ambiente que cada um aceita.
pub const API_KEY_PROVIDERS: [(&str, &[&str]); 4] = [
    ("zai", &["ZAI_API_KEY", "Z_AI_API_KEY"]),
    ("opencode-go", &["OPENCODE_GO_API_KEY"]),
    ("deepseek", &["DEEPSEEK_API_KEY"]),
    ("openrouter", &["OPENROUTER_API_KEY"]),
];

/// Variáveis de ambiente do provider de API key; vazio para os demais.
pub fn env_vars(provider: &str) -> &'static [&'static str] {
    API_KEY_PROVIDERS
        .iter()
        .find(|(id, _)| *id == provider)
        .map_or(&[], |(_, vars)| vars)
}

pub fn is_api_key_provider(provider: &str) -> bool {
    API_KEY_PROVIDERS.iter().any(|(id, _)| *id == provider)
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("erro lendo/gravando {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{path}: toml inválido: {message}")]
    Toml { path: PathBuf, message: String },
    #[error("{path}: permissões {mode:o} expõem as chaves; rode `chmod 600` no arquivo")]
    Insecure { path: PathBuf, mode: u32 },
    #[error("sem diretório de configuração para o {FILE_NAME} (defina {PATH_ENV})")]
    NoPath,
}

/// Conteúdo do `credentials.toml`. `Debug` nunca mostra as chaves.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Store {
    /// Ainda procura nos `auth.json` do pi/opencode quando o costs não tem a chave.
    #[serde(default = "default_true")]
    pub harness_fallback: bool,
    /// Provider → chaves, em ordem de preferência (a próxima só após 401/403).
    #[serde(default)]
    keys: BTreeMap<String, OneOrMany>,
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

fn default_true() -> bool {
    true
}

impl Default for Store {
    fn default() -> Self {
        Self {
            harness_fallback: true,
            keys: BTreeMap::new(),
        }
    }
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let counts: BTreeMap<&str, usize> = self.keys.keys().map(|k| (k.as_str(), self.keys(k).len())).collect();
        f.debug_struct("Store")
            .field("harness_fallback", &self.harness_fallback)
            .field("keys", &counts)
            .finish()
    }
}

impl Store {
    /// Chaves não vazias do provider, sem repetição.
    pub fn keys(&self, provider: &str) -> Vec<String> {
        let raw: Vec<&String> = match self.keys.get(provider) {
            Some(OneOrMany::One(k)) => vec![k],
            Some(OneOrMany::Many(ks)) => ks.iter().collect(),
            None => vec![],
        };
        let mut out: Vec<String> = Vec::new();
        for k in raw.into_iter().map(|k| k.trim()).filter(|k| !k.is_empty()) {
            if !out.iter().any(|o| o == k) {
                out.push(k.to_owned());
            }
        }
        out
    }

    /// Grava a chave como preferida: `append` a põe por último (reserva de rotação).
    pub fn put(&mut self, provider: &str, key: &str, append: bool) {
        let mut keys: Vec<String> = self.keys(provider).into_iter().filter(|k| k != key).collect();
        if append {
            keys.push(key.to_owned());
        } else {
            keys.insert(0, key.to_owned());
        }
        self.keys.insert(provider.to_owned(), OneOrMany::Many(keys));
    }

    /// Remove todas as chaves do provider; diz se havia alguma.
    pub fn remove(&mut self, provider: &str) -> bool {
        self.keys.remove(provider).is_some()
    }

    pub fn providers(&self) -> Vec<String> {
        self.keys.keys().filter(|p| !self.keys(p).is_empty()).cloned().collect()
    }
}

/// `COSTS_CREDENTIALS`, senão `COSTS_HOME/credentials.toml`, senão o diretório de
/// configuração do SO (o mesmo do `config.toml`).
pub fn path(env: &dyn Env) -> Option<PathBuf> {
    if let Some(p) = env.var(PATH_ENV) {
        return Some(PathBuf::from(p));
    }
    if let Some(home) = env.var(HOME_ENV) {
        return Some(PathBuf::from(home).join(FILE_NAME));
    }
    env.config_dir().map(|d| d.join(FILE_NAME))
}

/// Lê o arquivo; ausente é um `Store` vazio. Arquivo legível por grupo/outros é recusado.
pub fn load(env: &dyn Env) -> Result<Store, StoreError> {
    match path(env) {
        Some(p) => load_from(&p),
        None => Ok(Store::default()),
    }
}

pub fn load_from(path: &Path) -> Result<Store, StoreError> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Store::default()),
        Err(source) => {
            return Err(StoreError::Io {
                path: path.into(),
                source,
            });
        }
    };
    check_private(path)?;
    toml::from_str(&text).map_err(|e| StoreError::Toml {
        path: path.into(),
        message: e.message().to_owned(),
    })
}

#[cfg(unix)]
fn check_private(path: &Path) -> Result<(), StoreError> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path)
        .map_err(|source| StoreError::Io {
            path: path.into(),
            source,
        })?
        .permissions()
        .mode()
        & 0o777;
    if mode & 0o077 == 0 {
        Ok(())
    } else {
        Err(StoreError::Insecure {
            path: path.into(),
            mode,
        })
    }
}

#[cfg(not(unix))]
fn check_private(_path: &Path) -> Result<(), StoreError> {
    Ok(())
}

const HEADER: &str = "# Gerenciado por `costs auth` (0600). Não versione este arquivo.\n\n";

/// Grava atomicamente (temporário 0600 no mesmo diretório + rename).
pub fn save(path: &Path, store: &Store) -> Result<(), StoreError> {
    let io = |source| StoreError::Io {
        path: path.into(),
        source,
    };
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    create_private_dir(dir).map_err(io)?;
    let body = toml::to_string(store).map_err(|e| StoreError::Toml {
        path: path.into(),
        message: e.to_string(),
    })?;
    let (tmp, mut file) = tempfile_in(dir).map_err(io)?;
    let written = file
        .write_all(HEADER.as_bytes())
        .and_then(|()| file.write_all(body.as_bytes()))
        .and_then(|()| file.sync_all())
        .and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.map_err(io)
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}

/// Arquivo novo e exclusivo, criado já com 0600 (nunca existe legível por outros).
fn tempfile_in(dir: &Path) -> std::io::Result<(PathBuf, std::fs::File)> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let pid = std::process::id();
    for n in 0..100u32 {
        let p = dir.join(format!(".{FILE_NAME}.{pid}.{n}.tmp"));
        match opts.open(&p) {
            Ok(f) => return Ok((p, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("sem nome temporário livre"))
}

#[cfg(test)]
#[path = "secrets_tests.rs"]
mod tests;
