use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};

use super::models::AuthTokens;

pub(crate) fn set_auth_cookies(jar: CookieJar, tokens: &AuthTokens, secure: bool) -> CookieJar {
    let access = Cookie::build(("access_token", tokens.access_token.clone()))
        .http_only(true)
        .same_site(SameSite::Lax)
        .path("/")
        .secure(secure)
        .max_age(time::Duration::seconds(tokens.expires_in))
        .build();

    let refresh = Cookie::build(("refresh_token", tokens.refresh_token.clone()))
        .http_only(true)
        .same_site(SameSite::Lax)
        .path(format!("{}/auth", shared_common::paths::API_V1))
        .secure(secure)
        .max_age(time::Duration::days(7))
        .build();

    jar.add(access).add(refresh)
}

pub(crate) fn clear_auth_cookies(jar: CookieJar) -> CookieJar {
    let access = Cookie::build(("access_token", ""))
        .http_only(true)
        .same_site(SameSite::Lax)
        .path("/")
        .max_age(time::Duration::seconds(0))
        .build();

    let refresh = Cookie::build(("refresh_token", ""))
        .http_only(true)
        .same_site(SameSite::Lax)
        .path(format!("{}/auth", shared_common::paths::API_V1))
        .max_age(time::Duration::seconds(0))
        .build();

    jar.add(access).add(refresh)
}
