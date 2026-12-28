use std::collections::HashSet;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use uuid::Uuid;

pub struct Keys {
    secret: Vec<u8>,
    revoked: HashSet<String>,
}

impl Keys {
    pub fn new(secret: &[u8], revoked: &[String]) -> Self {
        Self {
            secret: secret.to_vec(),
            revoked: revoked.iter().cloned().collect(),
        }
    }

    fn mac(&self, server: &str) -> Hmac<Sha256> {
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&self.secret)
            .expect("HMAC takes a key of any length");
        mac.update(b"chat-push-relay server key\0");
        mac.update(server.as_bytes());
        mac
    }

    pub fn issue(&self) -> String {
        let server = Uuid::new_v4().simple().to_string();
        let tag = URL_SAFE_NO_PAD.encode(self.mac(&server).finalize().into_bytes());
        format!("{server}.{tag}")
    }

    pub fn server(&self, key: &str) -> Option<String> {
        let (server, tag) = key.split_once('.')?;
        if self.revoked.contains(server) {
            return None;
        }
        let tag = URL_SAFE_NO_PAD.decode(tag).ok()?;
        self.mac(server).verify_slice(&tag).ok()?;
        Some(server.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &[u8] = b"a relay secret that is long enough";

    #[test]
    fn an_issued_key_names_its_server() {
        let keys = Keys::new(SECRET, &[]);
        let key = keys.issue();
        let server = keys.server(&key).expect("valid key");
        assert!(key.starts_with(&format!("{server}.")));
    }

    #[test]
    fn a_key_from_another_secret_or_edited_is_refused() {
        let key = Keys::new(SECRET, &[]).issue();
        assert!(Keys::new(b"another relay secret, also long", &[])
            .server(&key)
            .is_none());
        let (server, _) = key.split_once('.').unwrap();
        let forged = format!("{server}.AAAA");
        assert!(Keys::new(SECRET, &[]).server(&forged).is_none());
        assert!(Keys::new(SECRET, &[]).server("no-dot").is_none());
    }

    #[test]
    fn a_revoked_server_is_refused() {
        let keys = Keys::new(SECRET, &[]);
        let key = keys.issue();
        let server = keys.server(&key).unwrap();
        assert!(Keys::new(SECRET, &[server]).server(&key).is_none());
    }
}
