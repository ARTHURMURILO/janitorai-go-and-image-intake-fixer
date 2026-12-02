//! Owner gates: debug-endpoint owner check, upload-token bootstrap, TOFU owner
//! key pinning and the 12 h IP binding.
//!
//! Ported from Python b2.10 `_diag_owner_ok`, `key_is_owner`,
//! `remember_auth_ip`, `client_is_bound` and the `/img/token` rules.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::IpAddr;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::net::{client_ip, constant_time_eq, is_private_ip};
use crate::session::bearer_token;

/// How long a successfully-chatted device stays bound to the upload token.
pub const IP_BIND_TTL_SECS: f64 = 12.0 * 3600.0;

struct Inner {
    owner_hash_cache: Option<HashSet<String>>,
    seen_auth_ips: VecDeque<(IpAddr, f64)>,
}

/// Owner/auth state shared by the public router.
pub struct AuthState {
    zen_config_dir: PathBuf,
    env_owner_hashes: Vec<String>,
    debug_token: String,
    upload_token: String,
    inner: Mutex<Inner>,
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

fn key_hash(bearer: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bearer.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn write_private(path: &std::path::Path, contents: &str) -> std::io::Result<()> {
    std::fs::write(path, contents)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

impl AuthState {
    pub fn new(cfg: &Config, upload_token: String) -> Self {
        Self {
            zen_config_dir: cfg.zen_config_dir.clone(),
            env_owner_hashes: cfg.owner_key_sha256.clone(),
            debug_token: cfg.debug_token.clone(),
            upload_token,
            inner: Mutex::new(Inner {
                owner_hash_cache: None,
                seen_auth_ips: VecDeque::new(),
            }),
        }
    }

    pub fn upload_token(&self) -> &str {
        &self.upload_token
    }

    pub fn store_is_open(&self) -> bool {
        self.upload_token.is_empty()
    }

    pub fn debug_token_configured(&self) -> bool {
        !self.debug_token.is_empty()
    }

    fn owner_file(&self) -> PathBuf {
        self.zen_config_dir.join("owner-key.sha256")
    }

    /// Every accepted owner-key hash: the `OWNER_KEY_SHA256` list union the
    /// TOFU-pinned file.
    fn owner_hashes(&self) -> HashSet<String> {
        {
            let mut inner = self.inner.lock();
            if let Some(cache) = &inner.owner_hash_cache {
                return cache.clone();
            }
            let mut set: HashSet<String> = self
                .env_owner_hashes
                .iter()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect();
            if let Ok(pinned) = std::fs::read_to_string(self.owner_file()) {
                let pinned = pinned.trim().to_ascii_lowercase();
                if !pinned.is_empty() {
                    set.insert(pinned);
                }
            }
            inner.owner_hash_cache = Some(set.clone());
            set
        }
    }

    /// True when at least one owner key is pinned or listed (the `/img/token`
    /// owner-key proof is only accepted when a pin already exists; unknown
    /// keys can never bootstrap themselves through that door).
    pub fn has_known_owners(&self) -> bool {
        !self.owner_hashes().is_empty()
    }

    /// Clear the cached owner set (env/file changed; tests).
    pub fn reset_owner_cache(&self) {
        self.inner.lock().owner_hash_cache = None;
    }

    /// True when this key is an owner's; pins it on the very first success.
    pub fn key_is_owner(&self, raw_auth: &str) -> bool {
        let bearer = bearer_token(raw_auth);
        if bearer.is_empty() {
            return false;
        }
        let fp = key_hash(&bearer);
        let known = self.owner_hashes();
        if !known.is_empty() {
            return known
                .iter()
                .any(|h| constant_time_eq(fp.as_bytes(), h.as_bytes()));
        }
        // Trust on first use: pin this key. (Caller already had no known
        // owners, but re-check under the lock so concurrent first requests
        // pin exactly one key.)
        let mut inner = self.inner.lock();
        if let Some(cache) = &inner.owner_hash_cache {
            if !cache.is_empty() {
                return cache
                    .iter()
                    .any(|h| constant_time_eq(fp.as_bytes(), h.as_bytes()));
            }
        }
        if std::fs::create_dir_all(&self.zen_config_dir).is_err()
            || write_private(&self.owner_file(), &format!("{}\n", fp)).is_err()
        {
            tracing::warn!("[imghost] owner-key pin failed — binding disabled");
            return false;
        }
        inner.owner_hash_cache = Some(HashSet::from([fp.clone()]));
        tracing::warn!(
            "[imghost] owner key pinned (first successful chat) fp={}… — later device binds must use the same key",
            &fp[..12]
        );
        true
    }

    /// Owner credentials for a request: loopback/private peer with no proxy
    /// headers, or the configured debug token (constant-time).
    pub fn debug_owner_ok(&self, peer: IpAddr, has_xff: bool, debug_header: Option<&str>) -> bool {
        if !self.debug_token.is_empty() {
            if let Some(provided) = debug_header {
                if constant_time_eq(provided.as_bytes(), self.debug_token.as_bytes()) {
                    return true;
                }
            }
        }
        if has_xff {
            return false;
        }
        peer.is_loopback() || is_private_ip(peer)
    }

    /// Bind this client as an owner device after a successful authenticated
    /// chat — only when the key is the owner's.
    pub fn remember_auth_ip(&self, peer: IpAddr, xff: Option<&str>, raw_auth: &str) {
        let ip = client_ip(peer, xff);
        if !self.key_is_owner(raw_auth) {
            tracing::info!(
                "[imghost] successful chat from {} not bound (key is not the pinned owner key)",
                ip
            );
            return;
        }
        let now = now_secs();
        let mut inner = self.inner.lock();
        inner.seen_auth_ips.retain(|(seen, _)| *seen != ip);
        inner.seen_auth_ips.push_back((ip, now));
        while inner.seen_auth_ips.len() > 256 {
            inner.seen_auth_ips.pop_front();
        }
        inner
            .seen_auth_ips
            .retain(|(_, ts)| now - *ts <= IP_BIND_TTL_SECS);
    }

    /// True for direct private-network clients or IPs seen chatting recently.
    pub fn client_is_bound(&self, peer: IpAddr, xff: Option<&str>, has_xff: bool) -> bool {
        let ip = client_ip(peer, xff);
        if is_private_ip(ip) && !has_xff {
            return true;
        }
        let now = now_secs();
        let inner = self.inner.lock();
        inner
            .seen_auth_ips
            .iter()
            .any(|(seen, ts)| *seen == ip && now - *ts < IP_BIND_TTL_SECS)
    }

    /// Snapshot for `/debug/config` and the admin panel.
    pub fn snapshot(&self) -> HashMap<String, serde_json::Value> {
        let (pinned, bound_ips) = {
            let inner = self.inner.lock();
            let now = now_secs();
            (
                inner
                    .owner_hash_cache
                    .as_ref()
                    .map(|s| s.len())
                    .unwrap_or(0),
                inner
                    .seen_auth_ips
                    .iter()
                    .filter(|(_, ts)| now - *ts < IP_BIND_TTL_SECS)
                    .count(),
            )
        };
        let mut out = HashMap::new();
        out.insert(
            "token_configured".to_string(),
            serde_json::json!(!self.upload_token.is_empty()),
        );
        out.insert(
            "owner_pin_present".to_string(),
            serde_json::json!(self.owner_file().is_file()),
        );
        out.insert(
            "owner_fps".to_string(),
            serde_json::json!(self
                .env_owner_hashes
                .iter()
                .map(|h| h.chars().take(8).collect::<String>())
                .collect::<Vec<_>>()),
        );
        out.insert("known_owner_hashes".to_string(), serde_json::json!(pinned));
        out.insert("bound_ips".to_string(), serde_json::json!(bound_ips));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap as StdHashMap;

    fn config(dir: &std::path::Path, extra: &[(&str, &str)]) -> Config {
        let mut map = StdHashMap::new();
        map.insert("HOME".to_string(), dir.display().to_string());
        map.insert(
            "ZEN_CONFIG_DIR".to_string(),
            dir.join("config").display().to_string(),
        );
        for (k, v) in extra {
            map.insert((*k).to_string(), (*v).to_string());
        }
        Config::from_map(&map).expect("config")
    }

    #[test]
    fn togu_pins_first_key_and_rejects_others() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = config(dir.path(), &[]);
        let auth = AuthState::new(&cfg, String::new());
        assert!(auth.key_is_owner("Bearer owner-key"));
        assert!(auth.key_is_owner("Bearer owner-key"));
        assert!(!auth.key_is_owner("Bearer attacker-key"));
        assert!(cfg.zen_config_dir.join("owner-key.sha256").exists());
        // persisting the pin survives a fresh AuthState
        let auth2 = AuthState::new(&cfg, String::new());
        assert!(auth2.key_is_owner("Bearer owner-key"));
        assert!(!auth2.key_is_owner("Bearer attacker-key"));
    }

    #[test]
    fn env_owner_set_is_unioned_with_pin() {
        let dir = tempfile::tempdir().unwrap();
        let hashes = format!("{}, {}", key_hash("xiaomi-key"), key_hash("other-key"));
        let cfg = config(dir.path(), &[("OWNER_KEY_SHA256", hashes.as_str())]);
        let auth = AuthState::new(&cfg, "tok".to_string());
        assert!(auth.key_is_owner("Bearer xiaomi-key"));
        assert!(auth.key_is_owner("Bearer other-key"));
        // With an explicit owner set, trust-on-first-use is disabled (Python
        // parity): an unknown key can never pin itself.
        assert!(!auth.key_is_owner("Bearer fresh-key"));
        assert!(auth.key_is_owner("Bearer xiaomi-key"));
        assert!(!auth.key_is_owner("Bearer not-a-key"));
    }

    #[test]
    fn debug_owner_gate() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = config(dir.path(), &[("ZEN_DEBUG_TOKEN", "dbg-token")]);
        let auth = AuthState::new(&cfg, String::new());
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        let lan: IpAddr = "192.168.1.5".parse().unwrap();
        let public: IpAddr = "8.8.8.8".parse().unwrap();

        assert!(auth.debug_owner_ok(loopback, false, None));
        assert!(auth.debug_owner_ok(lan, false, None));
        assert!(
            !auth.debug_owner_ok(loopback, true, None),
            "tunneled request is not owner path"
        );
        assert!(!auth.debug_owner_ok(public, false, None));
        assert!(auth.debug_owner_ok(public, true, Some("dbg-token")));
        assert!(!auth.debug_owner_ok(public, true, Some("wrong")));

        // No token configured: debug stays loopback/private-only.
        let cfg = config(dir.path(), &[]);
        let auth = AuthState::new(&cfg, String::new());
        assert!(auth.debug_owner_ok(loopback, false, None));
        assert!(!auth.debug_owner_ok(public, false, Some("dbg-token")));
    }

    #[test]
    fn binding_requires_owner_key_and_respects_ttl() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = config(dir.path(), &[]);
        let auth = AuthState::new(&cfg, "tok".into());
        let public: IpAddr = "8.8.8.8".parse().unwrap();
        let bound_xff = Some("203.0.113.9");

        // reset the owner cache so an empty state pins owner-key
        auth.key_is_owner("Bearer owner-key");
        auth.remember_auth_ip(public, bound_xff, "Bearer attacker-key");
        assert!(
            !auth.client_is_bound(public, bound_xff, true),
            "attacker chat must not bind"
        );
        auth.remember_auth_ip(public, bound_xff, "Bearer owner-key");
        assert!(auth.client_is_bound(public, bound_xff, true));

        // Expired binding no longer counts.
        {
            let mut inner = auth.inner.lock();
            for entry in inner.seen_auth_ips.iter_mut() {
                entry.1 -= IP_BIND_TTL_SECS + 10.0;
            }
        }
        assert!(!auth.client_is_bound(public, bound_xff, true));
    }

    #[test]
    fn direct_private_client_is_bound_without_binding() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = config(dir.path(), &[]);
        let auth = AuthState::new(&cfg, "tok".into());
        let lan: IpAddr = "192.168.1.5".parse().unwrap();
        assert!(auth.client_is_bound(lan, None, false));
        assert!(!auth.client_is_bound(lan, Some("9.9.9.9"), true));
    }
}
