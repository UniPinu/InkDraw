//! Identity: guest accounts, short-lived access tokens, rotating refresh
//! tokens, and display-name moderation.
//!
//! Access tokens are `v1.<account>.<expiry>.<hmac>`, valid 15 minutes, checked
//! without a database round trip. Refresh tokens are random, stored hashed,
//! and rotate on every use; presenting one that was already rotated out
//! revokes its whole family, since that means it was copied.

use std::sync::OnceLock;

use axum::extract::{FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::Json;
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::{bad, ApiError, Shared};

pub const ACCESS_TTL_S: u64 = 15 * 60;
pub const REFRESH_TTL_S: i64 = 90 * 24 * 3600;

fn secret() -> &'static [u8] {
    static S: OnceLock<Vec<u8>> = OnceLock::new();
    S.get_or_init(|| match std::env::var("INK_TOKEN_SECRET") {
        Ok(s) if s.len() >= 32 => s.into_bytes(),
        _ => {
            tracing::warn!("INK_TOKEN_SECRET not set (32+ chars): using a random secret; tokens won't survive a restart");
            let mut b = vec![0u8; 32];
            getrandom::fill(&mut b).expect("os randomness");
            b
        }
    })
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

fn sign(msg: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret()).expect("hmac key");
    mac.update(msg.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

pub fn access_token(account: i64) -> String {
    let body = format!("v1.{account}.{}", now() + ACCESS_TTL_S);
    let sig = sign(&body);
    format!("{body}.{sig}")
}

/// The account an access token belongs to, if it is genuine and unexpired.
pub fn verify_access(token: &str) -> Option<i64> {
    let (body, sig) = token.rsplit_once('.')?;
    let mut mac = Hmac::<Sha256>::new_from_slice(secret()).ok()?;
    mac.update(body.as_bytes());
    mac.verify_slice(&hex::decode(sig).ok()?).ok()?;
    let mut parts = body.split('.');
    if parts.next()? != "v1" {
        return None;
    }
    let account: i64 = parts.next()?.parse().ok()?;
    let exp: u64 = parts.next()?.parse().ok()?;
    (exp > now()).then_some(account)
}

fn hash_token(t: &str) -> Vec<u8> {
    Sha256::digest(t.as_bytes()).to_vec()
}

fn new_refresh() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("os randomness");
    hex::encode(b)
}

/// Required authentication.
pub struct Auth(pub i64);
/// Optional authentication (guests who never got a token still play).
pub struct MaybeAuth(pub Option<i64>);

fn bearer(parts: &Parts) -> Option<&str> {
    parts.headers.get("authorization")?.to_str().ok()?.strip_prefix("Bearer ")
}

impl<S: Send + Sync> FromRequestParts<S> for Auth {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        bearer(parts).and_then(verify_access).map(Auth).ok_or_else(|| ApiError(StatusCode::UNAUTHORIZED, "sign in required".into()))
    }
}

impl<S: Send + Sync> FromRequestParts<S> for MaybeAuth {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(MaybeAuth(bearer(parts).and_then(verify_access)))
    }
}

// ---------------------------------------------------------------- names

fn blocklist() -> &'static Vec<String> {
    static B: OnceLock<Vec<String>> = OnceLock::new();
    B.get_or_init(|| {
        include_str!("../../../data/blocklist/en.txt")
            .lines()
            .map(|l| l.trim().to_lowercase())
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect()
    })
}

/// Fold look-alike characters so "Sh1t" and "s.h.i.t" match "shit".
fn fold(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c.to_ascii_lowercase() {
            '0' => Some('o'),
            '1' | '!' | '|' => Some('i'),
            '3' => Some('e'),
            '4' | '@' => Some('a'),
            '5' | '$' => Some('s'),
            '7' => Some('t'),
            c if c.is_ascii_alphabetic() => Some(c),
            _ => None,
        })
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
pub enum NameError {
    Length,
    Characters,
    Blocked,
}

/// Display names: 2-24 letters, digits, spaces, `_`, `-`, `.`; no blocked words.
pub fn check_name(raw: &str) -> Result<String, NameError> {
    let name = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let n = name.chars().count();
    if !(2..=24).contains(&n) {
        return Err(NameError::Length);
    }
    if !name.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.')) {
        return Err(NameError::Characters);
    }
    let folded = fold(&name);
    if blocklist().iter().any(|w| folded.contains(&fold(w))) {
        return Err(NameError::Blocked);
    }
    Ok(name)
}

fn default_name() -> String {
    let mut b = [0u8; 2];
    getrandom::fill(&mut b).expect("os randomness");
    format!("Inker {}", 1000 + u16::from_le_bytes(b) % 9000)
}

// ---------------------------------------------------------------- routes

#[derive(Deserialize)]
pub struct GuestReq {
    pub name: Option<String>,
}

async fn issue(s: &Shared, account: i64, family: Option<i64>) -> anyhow::Result<Value> {
    let refresh = new_refresh();
    s.store.insert_refresh(account, &hash_token(&refresh), family, REFRESH_TTL_S).await?;
    Ok(json!({ "accessToken": access_token(account), "expiresIn": ACCESS_TTL_S, "refreshToken": refresh }))
}

/// POST /v1/accounts/guest — a new guest account, no questions asked.
pub async fn create_guest(State(s): State<Shared>, Json(req): Json<GuestReq>) -> Result<Json<Value>, ApiError> {
    let name = match req.name.as_deref().map(check_name) {
        Some(Ok(n)) => n,
        _ => default_name(),
    };
    let a = s.store.create_account(&name).await?;
    let mut tokens = issue(&s, a.id, None).await?;
    tokens["account"] = json!({ "id": a.id, "name": a.name, "kind": a.kind });
    Ok(Json(tokens))
}

#[derive(Deserialize)]
pub struct RefreshReq {
    #[serde(rename = "refreshToken")]
    pub refresh_token: String,
}

/// POST /v1/auth/refresh — rotate a refresh token for a fresh pair.
pub async fn refresh(State(s): State<Shared>, Json(req): Json<RefreshReq>) -> Result<Json<Value>, ApiError> {
    let unauthorized = || ApiError(StatusCode::UNAUTHORIZED, "sign in again".into());
    let Some(row) = s.store.find_refresh(&hash_token(&req.refresh_token)).await? else { return Err(unauthorized()) };
    if row.revoked {
        // Reuse of a rotated-out token: someone else has a copy. Kill the family.
        tracing::warn!(account = row.account_id, "refresh token reuse; revoking family");
        s.store.revoke_family(row.family).await?;
        return Err(unauthorized());
    }
    if row.expired {
        return Err(unauthorized());
    }
    s.store.revoke_refresh(row.id).await?;
    Ok(Json(issue(&s, row.account_id, Some(row.family)).await?))
}

/// GET /v1/me — profile, rating and XP per ink.
pub async fn me(State(s): State<Shared>, Auth(id): Auth) -> Result<Json<Value>, ApiError> {
    let Some(a) = s.store.get_account(id).await? else { return Err(ApiError(StatusCode::UNAUTHORIZED, "no such account".into())) };
    let (r, games) = s.store.get_rating(id).await?;
    let xp: serde_json::Map<String, Value> = s.store.get_xp(id).await?.into_iter().map(|(ink, x)| (ink, json!({ "xp": x, "level": level(x) }))).collect();
    let firsts = s.store.recent_species(Some(id), 1000).await?.len();
    Ok(Json(json!({
        "id": a.id, "name": a.name, "kind": a.kind,
        "rating": { "rating": r.rating.round(), "rd": r.rd.round(), "games": games },
        "xp": xp,
        "firstDiscoveries": firsts,
    })))
}

#[derive(Deserialize)]
pub struct RenameReq {
    pub name: String,
}

/// PATCH /v1/me — change display name (moderated).
pub async fn rename(State(s): State<Shared>, Auth(id): Auth, Json(req): Json<RenameReq>) -> Result<Json<Value>, ApiError> {
    let name = check_name(&req.name).map_err(|e| {
        bad(match e {
            NameError::Length => "names are 2 to 24 characters",
            NameError::Characters => "letters, numbers, spaces, _ - . only",
            NameError::Blocked => "please choose another name",
        })
    })?;
    s.store.rename_account(id, &name).await?;
    Ok(Json(json!({ "name": name })))
}

/// Levels grow with the square root of XP: 50 XP for level 1, 200 for 2, 450 for 3…
pub fn level(xp: i64) -> i64 {
    ((xp.max(0) as f64 / 50.0).sqrt()).floor() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_tokens_verify_and_resist_tampering() {
        let t = access_token(42);
        assert_eq!(verify_access(&t), Some(42));
        let forged = t.replacen("v1.42.", "v1.43.", 1);
        assert_eq!(verify_access(&forged), None);
        assert_eq!(verify_access("v1.1.99999999999.00"), None);
        assert_eq!(verify_access("garbage"), None);
    }

    #[test]
    fn names_are_moderated() {
        assert_eq!(check_name("  Ada   Lovelace "), Ok("Ada Lovelace".into()));
        assert_eq!(check_name("x"), Err(NameError::Length));
        assert_eq!(check_name("<script>"), Err(NameError::Characters));
        assert_eq!(check_name("Sh1t Lord"), Err(NameError::Blocked));
        assert_eq!(check_name("s.h.i.t"), Err(NameError::Blocked));
        assert!(check_name("Scunthorpe Inker").is_err(), "substring matching is strict; a review path handles false positives");
    }

    #[test]
    fn levels() {
        assert_eq!((level(0), level(49), level(50), level(200), level(450)), (0, 0, 1, 2, 3));
    }
}
