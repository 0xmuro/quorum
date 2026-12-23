// SPDX-License-Identifier: AGPL-3.0-only
//! Settings from the environment.

use std::net::SocketAddr;
use std::path::PathBuf;

/// Listen address and content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Loopback by default, so exposure is explicit.
    pub listen: SocketAddr,
    /// Built client directory with `index.html`.
    pub web_root: PathBuf,
}

/// Why settings were refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    /// `QUORUM_EDGE_LISTEN` is not `host:port`.
    #[error("QUORUM_EDGE_LISTEN is not a socket address (for example 127.0.0.1:8080)")]
    Listen,
    /// `QUORUM_WEB_ROOT` is missing.
    #[error("QUORUM_WEB_ROOT must name the directory with the built web client")]
    MissingWebRoot,
}

impl Config {
    /// Reads settings through `get`, so tests need no process environment.
    ///
    /// # Errors
    ///
    /// A bad address or missing web root. There is no default root, to avoid serving the wrong
    /// directory.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let listen = get("QUORUM_EDGE_LISTEN")
            .unwrap_or_else(|| "127.0.0.1:8080".to_owned())
            .parse()
            .map_err(|_| ConfigError::Listen)?;
        let web_root = get("QUORUM_WEB_ROOT")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .ok_or(ConfigError::MissingWebRoot)?;
        Ok(Self { listen, web_root })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| pairs.iter().find(|(k, _)| *k == key).map(|(_, v)| (*v).to_owned())
    }

    #[test]
    fn listens_on_loopback_by_default() {
        let config = Config::from_lookup(lookup(&[("QUORUM_WEB_ROOT", "/srv/web")])).unwrap();
        assert_eq!(config.listen, "127.0.0.1:8080".parse().unwrap());
        assert_eq!(config.web_root, PathBuf::from("/srv/web"));
    }

    #[test]
    fn a_missing_or_empty_web_root_is_refused() {
        assert_eq!(Config::from_lookup(lookup(&[])), Err(ConfigError::MissingWebRoot));
        let empty = lookup(&[("QUORUM_WEB_ROOT", "")]);
        assert_eq!(Config::from_lookup(empty), Err(ConfigError::MissingWebRoot));
    }

    #[test]
    fn a_bad_address_is_refused() {
        let bad = lookup(&[("QUORUM_WEB_ROOT", "/x"), ("QUORUM_EDGE_LISTEN", "localhost")]);
        assert_eq!(Config::from_lookup(bad), Err(ConfigError::Listen));
    }
}
