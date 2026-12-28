use ipnet::IpNet;
use tracing::info;

use shared_common::session_keys::SigningKeys;

use crate::sealed::Keyring;

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub port: u16,

    pub database_url: String,

    pub redis_url: String,

    pub jwt_keys: SigningKeys,
    pub legacy_jwt_secret: Option<String>,
    pub secrets_keys: Keyring,
    pub access_token_expiry: i64,
    pub refresh_token_expiry: i64,

    pub admin_email: Option<String>,
    pub admin_password: Option<String>,

    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_user: String,
    pub smtp_password: String,
    pub smtp_from_address: lettre::Address,
    pub smtp_from_name: String,
    pub smtp_use_tls: bool,
    pub smtp_tls_mode: SmtpTlsMode,

    pub public_url: String,
    pub instance_name: String,
    pub instance_icon_url: Option<String>,

    pub cors_origins: String,
    pub app_origins: String,

    pub storage_backend: StorageBackend,
    pub local_storage_path: String,
    pub s3_endpoint: String,
    pub s3_region: String,
    pub s3_bucket: String,
    pub s3_access_key: String,
    pub s3_secret_key: String,

    pub turn_secret: String,
    pub turn_urls: String,
    pub stun_urls: String,
    pub turn_ttl_secs: i64,

    pub livekit_url: String,
    pub livekit_api_key: String,
    pub livekit_api_secret: String,

    pub pg_pool_max: u32,

    pub login_attempts_per_email: u64,
    pub login_attempts_per_ip: u64,
    pub login_attempts_window_secs: u64,
    /// Scales every per-user write budget. Production keeps 1; a test stack that
    /// drives the whole suite as one account raises it rather than loosening
    /// the real limits.
    pub write_rate_limit_multiplier: u64,

    pub trusted_proxies: Vec<IpNet>,

    pub max_upload_bytes: u64,

    /// Retention deletes irreversibly, so the switch defaults to reporting only.
    pub retention_dry_run: bool,

    pub slack_import_keep_failed_days: i32,

    /// Turning this on locks out every instance admin who has not enrolled, so
    /// it is opt-in — recommended for production, off by default.
    pub require_admin_totp: bool,

    pub webhook_allow_private_targets: bool,
    pub atlassian_auth_url: String,
    pub atlassian_api_url: String,
    pub github_web_url: String,
    pub github_api_url: String,
    pub google_accounts_url: String,
    pub google_oauth_url: String,
    pub google_api_url: String,
    pub microsoft_login_url: String,
    pub microsoft_graph_url: String,
    pub figma_web_url: String,
    pub figma_api_url: String,

    pub vapid_public_key: String,
    pub vapid_private_key: String,
    pub vapid_subject: String,
    pub push_relay_url: String,
    pub push_relay_key: String,

    pub oidc_issuer: String,
    pub oidc_client_id: String,
    pub oidc_client_secret: String,
    pub oidc_provisioning: String,
    pub oidc_allowed_domains: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtpTlsMode {
    /// TLS from the first byte (usually port 465).
    Implicit,
    /// Plain connection upgraded with STARTTLS (usually port 587).
    Starttls,
    /// No transport security. Only sane for a local catcher like MailHog.
    None,
}

pub fn is_local_smtp_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1" | "mailhog" | "")
}

#[derive(Debug, Clone, PartialEq)]
pub enum StorageBackend {
    Local,
    S3,
}

impl AppConfig {
    pub fn sfu_enabled(&self) -> bool {
        !self.livekit_url.is_empty()
    }

    pub fn from_env() -> Self {
        let storage_backend = match env_or("STORAGE_BACKEND", "local").to_lowercase().as_str() {
            "s3" | "minio" => StorageBackend::S3,
            _ => StorageBackend::Local,
        };

        let config = Self {
            port: parse_env("PORT", 3000),
            database_url: env_or(
                "DATABASE_URL",
                "postgres://chat:chat@localhost:5432/chatsystems",
            ),
            redis_url: env_or("REDIS_URL", "redis://127.0.0.1:6379"),
            jwt_keys: jwt_keys_from_env(),
            legacy_jwt_secret: std::env::var("JWT_SECRET").ok().filter(|s| !s.is_empty()),
            secrets_keys: secrets_keys_from_env(),
            // Fifteen minutes, not an hour: this is the window in which a revoked
            // session keeps working if the revocation store cannot be reached, and
            // the refresh flow already renews it without anybody noticing.
            access_token_expiry: parse_env("ACCESS_TOKEN_EXPIRY", 900),
            refresh_token_expiry: parse_env("REFRESH_TOKEN_EXPIRY", 604800),
            admin_email: std::env::var("ADMIN_EMAIL").ok(),
            admin_password: std::env::var("ADMIN_PASSWORD").ok(),
            smtp_host: env_or("SMTP_HOST", "localhost"),
            smtp_port: parse_env("SMTP_PORT", 1025),
            smtp_user: env_or("SMTP_USER", ""),
            smtp_password: env_or("SMTP_PASSWORD", ""),
            smtp_from_address: smtp_from_address_from_env(),
            smtp_from_name: env_or("SMTP_FROM_NAME", "Chat Systems"),
            smtp_use_tls: parse_env("SMTP_USE_TLS", false),
            smtp_tls_mode: SmtpTlsMode::None,
            public_url: env_or("PUBLIC_URL", "http://localhost:3000"),
            instance_name: env_or("INSTANCE_NAME", "Chat Systems"),
            instance_icon_url: std::env::var("INSTANCE_ICON_URL").ok(),
            cors_origins: env_or("CORS_ORIGINS", "http://localhost:3001"),
            app_origins: env_or("APP_ORIGINS", shared_common::cors::APP_ORIGINS),
            storage_backend,
            local_storage_path: env_or("LOCAL_STORAGE_PATH", "./data/files"),
            s3_endpoint: env_or("S3_ENDPOINT", "http://localhost:9000"),
            s3_region: env_or("S3_REGION", "us-east-1"),
            s3_bucket: env_or("S3_BUCKET", "chatsystems"),
            s3_access_key: env_or("S3_ACCESS_KEY", "minioadmin"),
            s3_secret_key: env_or("S3_SECRET_KEY", "minioadmin"),
            turn_secret: env_or("TURN_SECRET", ""),
            turn_urls: env_or("TURN_URLS", ""),
            stun_urls: env_or("STUN_URLS", "stun:stun.l.google.com:19302"),
            turn_ttl_secs: parse_env("TURN_TTL_SECS", 43200),
            livekit_url: env_or("LIVEKIT_URL", ""),
            livekit_api_key: env_or("LIVEKIT_API_KEY", ""),
            livekit_api_secret: env_or("LIVEKIT_API_SECRET", ""),
            pg_pool_max: parse_env("PG_POOL_MAX", 20),
            login_attempts_per_email: parse_env("LOGIN_ATTEMPTS_PER_EMAIL", 10),
            login_attempts_per_ip: parse_env("LOGIN_ATTEMPTS_PER_IP", 30),
            login_attempts_window_secs: parse_env("LOGIN_ATTEMPTS_WINDOW_SECS", 900),
            write_rate_limit_multiplier: parse_env("WRITE_RATE_LIMIT_MULTIPLIER", 1u64).max(1),
            // The docker bridge ranges plus loopback: where our own nginx and a
            // host-run dev proxy actually sit.
            trusted_proxies: crate::net::parse_trusted_proxies(&env_or(
                "TRUSTED_PROXIES",
                "127.0.0.0/8,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16",
            )),
            // Keep `client_max_body_size` in docker/nginx.conf in step with this.
            max_upload_bytes: parse_env("MAX_UPLOAD_BYTES", 100 * 1024 * 1024),
            retention_dry_run: parse_env("RETENTION_DRY_RUN", false),
            slack_import_keep_failed_days: parse_env("SLACK_IMPORT_KEEP_FAILED_DAYS", 7),
            require_admin_totp: parse_env("REQUIRE_ADMIN_TOTP", false),
            oidc_issuer: env_or("OIDC_ISSUER", ""),
            oidc_client_id: env_or("OIDC_CLIENT_ID", ""),
            oidc_client_secret: env_or("OIDC_CLIENT_SECRET", ""),
            oidc_provisioning: env_or("OIDC_PROVISIONING", "invite_only"),
            oidc_allowed_domains: env_or("OIDC_ALLOWED_DOMAINS", ""),
            webhook_allow_private_targets: parse_env("WEBHOOK_ALLOW_PRIVATE_TARGETS", false),
            atlassian_auth_url: env_or("ATLASSIAN_AUTH_URL", "https://auth.atlassian.com"),
            atlassian_api_url: env_or("ATLASSIAN_API_URL", "https://api.atlassian.com"),
            github_web_url: env_or("GITHUB_WEB_URL", "https://github.com"),
            github_api_url: env_or("GITHUB_API_URL", "https://api.github.com"),
            google_accounts_url: env_or("GOOGLE_ACCOUNTS_URL", "https://accounts.google.com"),
            google_oauth_url: env_or("GOOGLE_OAUTH_URL", "https://oauth2.googleapis.com"),
            google_api_url: env_or("GOOGLE_API_URL", "https://www.googleapis.com"),
            microsoft_login_url: env_or("MICROSOFT_LOGIN_URL", "https://login.microsoftonline.com"),
            microsoft_graph_url: env_or("MICROSOFT_GRAPH_URL", "https://graph.microsoft.com"),
            figma_web_url: env_or("FIGMA_WEB_URL", "https://www.figma.com"),
            figma_api_url: env_or("FIGMA_API_URL", "https://api.figma.com"),
            vapid_public_key: env_or("VAPID_PUBLIC_KEY", ""),
            vapid_private_key: env_or("VAPID_PRIVATE_KEY", ""),
            vapid_subject: env_or("VAPID_SUBJECT", "mailto:admin@localhost"),
            push_relay_url: env_or("PUSH_RELAY_URL", ""),
            push_relay_key: env_or("PUSH_RELAY_KEY", ""),
        };
        let mut config = config;
        config.smtp_tls_mode = resolve_smtp_tls_mode(&config.smtp_host);

        // Cleartext to a remote relay is a misconfiguration, not a preference —
        // but only credentials actually leak, so that is what we refuse to start
        // on. An open internal relay keeps working, with a warning.
        let sends_credentials = !config.smtp_user.is_empty() || !config.smtp_password.is_empty();
        if config.smtp_tls_mode == SmtpTlsMode::None && !is_local_smtp_host(&config.smtp_host) {
            assert!(
                !sends_credentials,
                "SMTP has no transport security but SMTP_USER/SMTP_PASSWORD are set, so they \
                 would be sent in cleartext to {}. Set SMTP_TLS_MODE=starttls (port 587) or \
                 implicit (port 465).",
                config.smtp_host
            );
            tracing::warn!(
                "SMTP to {} has no transport security. Set SMTP_TLS_MODE=starttls in production.",
                config.smtp_host
            );
        }

        if config.sfu_enabled() {
            assert!(
                !config.livekit_api_key.is_empty() && config.livekit_api_secret.len() >= 32,
                "LIVEKIT_URL is set, so LIVEKIT_API_KEY and a LIVEKIT_API_SECRET of at least 32 \
                 characters must be set too: LiveKit refuses a shorter secret."
            );
        }

        if config.public_url.starts_with("http://")
            && !config.public_url.contains("localhost")
            && !config.public_url.contains("127.0.0.1")
        {
            tracing::warn!(
                "PUBLIC_URL is plaintext http:// on a non-localhost host ({}). \
                 Auth cookies will NOT be marked Secure and can leak over the network. \
                 Set PUBLIC_URL to https://your-domain in production.",
                config.public_url
            );
        }

        info!(
            "Config loaded: port={}, storage={:?}",
            config.port, config.storage_backend
        );
        config
    }
}

/// `SMTP_TLS_MODE` wins; `SMTP_USE_TLS` is still honoured so existing `.env`
/// files keep working. With neither set, a local catcher gets plaintext and
/// anything else gets STARTTLS — safe by default, without breaking MailHog.
fn resolve_smtp_tls_mode(host: &str) -> SmtpTlsMode {
    if let Ok(raw) = std::env::var("SMTP_TLS_MODE") {
        return match raw.trim().to_lowercase().as_str() {
            "implicit" => SmtpTlsMode::Implicit,
            "none" => SmtpTlsMode::None,
            _ => SmtpTlsMode::Starttls,
        };
    }
    if let Ok(raw) = std::env::var("SMTP_USE_TLS") {
        return match raw.trim().parse::<bool>() {
            Ok(true) => SmtpTlsMode::Implicit,
            _ => SmtpTlsMode::None,
        };
    }
    if is_local_smtp_host(host) {
        SmtpTlsMode::None
    } else {
        SmtpTlsMode::Starttls
    }
}

fn jwt_keys_from_env() -> SigningKeys {
    let raw = std::env::var("JWT_SIGNING_KEYS").unwrap_or_default();
    SigningKeys::parse(&raw).unwrap_or_else(|e| {
        panic!(
            "JWT_SIGNING_KEYS must list at least one id:base64 Ed25519 private key ({e}).\n\
             Generate one with: echo \"k1:$(openssl genpkey -algorithm ed25519 -outform DER | base64)\""
        )
    })
}

fn secrets_keys_from_env() -> Keyring {
    let raw = std::env::var("SECRETS_KEYS").unwrap_or_default();
    Keyring::parse(&raw).unwrap_or_else(|e| {
        panic!(
            "SECRETS_KEYS must list at least one id:base64 key of 32 bytes ({e}).\n\
             Generate one with: echo \"k1:$(openssl rand -base64 32)\""
        )
    })
}

fn smtp_from_address_from_env() -> lettre::Address {
    let raw = env_or("SMTP_FROM_ADDRESS", "noreply@chatsystems.local");
    raw.trim().parse().unwrap_or_else(|e| {
        panic!("SMTP_FROM_ADDRESS must be an email address such as noreply@example.com, not {raw:?} ({e})")
    })
}

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_string())
}

fn parse_env<T>(key: &str, default: T) -> T
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    match std::env::var(key) {
        Ok(raw) => raw.parse().unwrap_or_else(|e| {
            panic!("{key} has invalid value {raw:?}: {e}");
        }),
        Err(_) => default,
    }
}

#[cfg(test)]
pub const TEST_SECRETS_KEYS: &str = "test:dGVzdC1zZWNyZXRzLWtleS0wMTIzNDU2Nzg5YWJjZGU=";

#[cfg(test)]
impl AppConfig {
    pub fn for_tests() -> Self {
        AppConfig {
            port: 3000,
            database_url: String::new(),
            redis_url: String::new(),
            jwt_keys: SigningKeys::parse(shared_common::session_keys::TEST_SIGNING_KEYS)
                .expect("test signing keys"),
            legacy_jwt_secret: None,
            secrets_keys: Keyring::parse(TEST_SECRETS_KEYS).expect("test keyring"),
            access_token_expiry: 3600,
            refresh_token_expiry: 604_800,
            admin_email: None,
            admin_password: None,
            smtp_host: "localhost".to_string(),
            smtp_port: 1025,
            smtp_user: String::new(),
            smtp_password: String::new(),
            smtp_from_address: "noreply@test.local".parse().expect("test from address"),
            smtp_from_name: "Test".to_string(),
            smtp_use_tls: false,
            smtp_tls_mode: SmtpTlsMode::None,
            public_url: "http://localhost:3000".to_string(),
            instance_name: "Test".to_string(),
            instance_icon_url: None,
            cors_origins: String::new(),
            app_origins: String::new(),
            storage_backend: StorageBackend::Local,
            local_storage_path: "./data/files".to_string(),
            s3_endpoint: String::new(),
            s3_region: String::new(),
            s3_bucket: String::new(),
            s3_access_key: String::new(),
            s3_secret_key: String::new(),
            turn_secret: String::new(),
            turn_urls: String::new(),
            stun_urls: String::new(),
            turn_ttl_secs: 43200,
            livekit_url: String::new(),
            livekit_api_key: String::new(),
            livekit_api_secret: String::new(),
            pg_pool_max: 5,
            trusted_proxies: crate::net::parse_trusted_proxies("127.0.0.0/8"),
            max_upload_bytes: 100 * 1024 * 1024,
            retention_dry_run: false,
            slack_import_keep_failed_days: 7,
            require_admin_totp: false,
            oidc_issuer: String::new(),
            oidc_client_id: String::new(),
            oidc_client_secret: String::new(),
            oidc_provisioning: "invite_only".into(),
            oidc_allowed_domains: String::new(),
            webhook_allow_private_targets: true,
            atlassian_auth_url: "https://auth.atlassian.com".into(),
            atlassian_api_url: "https://api.atlassian.com".into(),
            github_web_url: "https://github.com".into(),
            github_api_url: "https://api.github.com".into(),
            google_accounts_url: "https://accounts.google.com".into(),
            google_oauth_url: "https://oauth2.googleapis.com".into(),
            google_api_url: "https://www.googleapis.com".into(),
            microsoft_login_url: "https://login.microsoftonline.com".into(),
            microsoft_graph_url: "https://graph.microsoft.com".into(),
            figma_web_url: "https://www.figma.com".into(),
            figma_api_url: "https://api.figma.com".into(),
            vapid_public_key: String::new(),
            vapid_private_key: String::new(),
            vapid_subject: "mailto:test@test.local".into(),
            push_relay_url: String::new(),
            push_relay_key: String::new(),
            login_attempts_per_email: 10,
            login_attempts_per_ip: 30,
            login_attempts_window_secs: 900,
            write_rate_limit_multiplier: 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    const STRONG_SECRET: &str = "0123456789abcdef0123456789abcdef0123456789abcdef";
    const SIGNING_KEYS: &str = "k1:MC4CAQAwBQYDK2VwBCIEIGI30Lx2rSsmmyhD7LBOZcQoxLcgnMDiUmMNTIEro7Kk,k0:MC4CAQAwBQYDK2VwBCIEIMmVeJctnPI4cTDrkYWTEXJUa2oijgBEjxlvG4x9LXe/";
    const STRONG_KEYS: &str = "k2:azItc2VjcmV0cy1rZXktMDEyMzQ1Njc4OWFiY2RlZmc=,k1:azEtc2VjcmV0cy1rZXktMDEyMzQ1Njc4OWFiY2RlZmc=";

    struct Saved {
        key: &'static str,
        prev: Option<String>,
    }

    fn set_saved(key: &'static str, value: &str) -> Saved {
        let prev = std::env::var(key).ok();
        std::env::set_var(key, value);
        Saved { key, prev }
    }

    fn unset_saved(key: &'static str) -> Saved {
        let prev = std::env::var(key).ok();
        std::env::remove_var(key);
        Saved { key, prev }
    }

    fn restore(saved: Vec<Saved>) {
        for s in saved {
            match s.prev {
                Some(v) => std::env::set_var(s.key, v),
                None => std::env::remove_var(s.key),
            }
        }
    }

    #[test]
    fn from_env_applies_defaults_and_parses_set_values() {
        let _guard = ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let saved = vec![
            set_saved("JWT_SECRET", STRONG_SECRET),
            set_saved("JWT_SIGNING_KEYS", SIGNING_KEYS),
            set_saved("SECRETS_KEYS", STRONG_KEYS),
            set_saved(
                "DATABASE_URL",
                "postgres://chat:chat@localhost:5432/chatsystems",
            ),
            set_saved("REDIS_URL", "redis://127.0.0.1:6379"),
            unset_saved("SMTP_HOST"),
            set_saved("PORT", "8080"),
            set_saved("ACCESS_TOKEN_EXPIRY", "120"),
            set_saved("SMTP_USE_TLS", "true"),
        ];

        let config = AppConfig::from_env();

        assert_eq!(config.smtp_host, "localhost");
        assert_eq!(config.port, 8080u16);
        assert_eq!(config.access_token_expiry, 120i64);
        assert!(config.smtp_use_tls);
        assert_eq!(config.legacy_jwt_secret.as_deref(), Some(STRONG_SECRET));
        assert_eq!(config.jwt_keys.current_id(), "k1");
        assert_eq!(config.jwt_keys.verifying().ids(), vec!["k1", "k0"]);
        assert_eq!(config.secrets_keys.current_id(), "k2");

        restore(saved);
    }

    #[test]
    fn from_env_needs_no_jwt_secret() {
        let _guard = ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let saved = vec![
            unset_saved("JWT_SECRET"),
            set_saved("JWT_SIGNING_KEYS", SIGNING_KEYS),
            set_saved("SECRETS_KEYS", STRONG_KEYS),
            set_saved(
                "DATABASE_URL",
                "postgres://chat:chat@localhost:5432/chatsystems",
            ),
            set_saved("REDIS_URL", "redis://127.0.0.1:6379"),
        ];

        let config = AppConfig::from_env();

        restore(saved);

        assert!(config.legacy_jwt_secret.is_none());
    }

    #[test]
    fn from_env_panics_without_a_signing_key() {
        let _guard = ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let saved = vec![
            unset_saved("JWT_SIGNING_KEYS"),
            set_saved("SECRETS_KEYS", STRONG_KEYS),
            set_saved(
                "DATABASE_URL",
                "postgres://chat:chat@localhost:5432/chatsystems",
            ),
            set_saved("REDIS_URL", "redis://127.0.0.1:6379"),
        ];

        let result = std::panic::catch_unwind(AppConfig::from_env);

        restore(saved);

        assert!(result.is_err(), "a missing JWT_SIGNING_KEYS must panic");
    }

    #[test]
    fn from_env_panics_on_a_malformed_signing_key() {
        let _guard = ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let saved = vec![
            set_saved("JWT_SIGNING_KEYS", "k1:bm90LWEta2V5"),
            set_saved("SECRETS_KEYS", STRONG_KEYS),
            set_saved(
                "DATABASE_URL",
                "postgres://chat:chat@localhost:5432/chatsystems",
            ),
            set_saved("REDIS_URL", "redis://127.0.0.1:6379"),
        ];

        let result = std::panic::catch_unwind(AppConfig::from_env);

        restore(saved);

        assert!(result.is_err(), "a key that is not Ed25519 must panic");
    }

    #[test]
    fn from_env_panics_without_secrets_keys() {
        let _guard = ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let saved = vec![
            set_saved("JWT_SIGNING_KEYS", SIGNING_KEYS),
            unset_saved("SECRETS_KEYS"),
            set_saved(
                "DATABASE_URL",
                "postgres://chat:chat@localhost:5432/chatsystems",
            ),
            set_saved("REDIS_URL", "redis://127.0.0.1:6379"),
        ];

        let result = std::panic::catch_unwind(AppConfig::from_env);

        restore(saved);

        assert!(result.is_err(), "a missing SECRETS_KEYS must panic");
    }
}
