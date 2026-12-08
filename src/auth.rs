use crate::{
    error::AppError,
    rate_limit::{client_ip, client_key},
    state::AppState,
};
use argon2::{
    Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version,
    password_hash::SaltString,
};
use axum::{
    extract::{Request, State},
    middleware::Next,
    response::Response,
};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::Mutex,
    time::{Duration, Instant},
};

pub fn hash_admin_token(token: &str) -> Result<String, AppError> {
    if token.is_empty() || token.trim() != token || token.len() > 1024 {
        return Err(AppError::Config(
            "admin token must be nonblank, at most 1024 bytes, and have no surrounding whitespace"
                .into(),
        ));
    }
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes)
        .map_err(|_| AppError::Config("OS randomness unavailable".into()))?;
    let salt = SaltString::encode_b64(&bytes)
        .map_err(|_| AppError::Config("could not encode token salt".into()))?;
    Argon2::default()
        .hash_password(token.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| AppError::Config("could not hash admin token".into()))
}

pub(crate) fn valid_hash(value: &str) -> bool {
    PasswordHash::new(value).is_ok_and(|hash| {
        hash.algorithm.as_str() == Algorithm::Argon2id.as_str()
            && hash.version == Some(Version::V0x13 as u32)
            && Params::try_from(&hash).is_ok_and(|p| {
                p.m_cost() == Params::DEFAULT_M_COST
                    && p.t_cost() == Params::DEFAULT_T_COST
                    && p.p_cost() == Params::DEFAULT_P_COST
            })
            && hash.salt.is_some_and(|salt| {
                let mut buffer = [0; 64];
                salt.decode_b64(&mut buffer)
                    .is_ok_and(|bytes| bytes.len() >= 16)
            })
            && hash.hash.is_some_and(|output| output.len() == 32)
    })
}

#[derive(Default)]
pub(crate) struct AdminAttempts(Mutex<HashMap<IpAddr, Failure>>);
struct Failure {
    count: u32,
    retry_at: Instant,
    seen: Instant,
}

impl AdminAttempts {
    fn check(&self, ip: IpAddr, now: Instant) -> Result<(), AppError> {
        let entries = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(failure) = entries.get(&ip)
            && failure.retry_at > now
        {
            let wait = failure.retry_at - now;
            return Err(AppError::AdminLocked(
                wait.as_secs() + u64::from(wait.subsec_nanos() != 0),
            ));
        }
        Ok(())
    }

    fn record(&self, ip: IpAddr, now: Instant, valid: bool) {
        let mut entries = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if valid {
            entries.remove(&ip);
            return;
        }
        if entries.len() >= 8192 && !entries.contains_key(&ip) {
            entries
                .retain(|_, failure| now.duration_since(failure.seen) < Duration::from_secs(900));
            if entries.len() >= 8192
                && let Some(oldest) = entries
                    .iter()
                    .min_by_key(|(_, failure)| failure.seen)
                    .map(|(ip, _)| *ip)
            {
                entries.remove(&oldest);
            }
        }
        let failure = entries.entry(ip).or_insert(Failure {
            count: 0,
            retry_at: now,
            seen: now,
        });
        if now.duration_since(failure.seen) >= Duration::from_secs(900) {
            failure.count = 0;
        }
        failure.count = failure.count.saturating_add(1);
        failure.seen = now;
        let delay = if failure.count < 5 {
            0
        } else {
            (60 << (failure.count - 5).min(4)).min(900)
        };
        failure.retry_at = now + Duration::from_secs(delay);
    }
}

pub(crate) async fn require_admin(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Result<Response, AppError> {
    let ip = client_key(client_ip(&request, state.config.trusted_proxy)?);
    state.admin_attempts.check(ip, Instant::now())?;
    let token = request
        .headers()
        .get("x-admin-token")
        .and_then(|value| value.to_str().ok())
        .filter(|token| !token.is_empty() && token.len() <= 1024);
    let Some(token) = token else {
        state.admin_attempts.record(ip, Instant::now(), false);
        return Err(AppError::Unauthorized);
    };
    let token = token.to_owned();
    // One Argon2 worker bounds memory and keeps the public API responsive under abuse.
    // The permit stays with the worker if the HTTP future times out.
    let permit = state
        .admin_worker
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| AppError::Unavailable)?;
    state.admin_attempts.check(ip, Instant::now())?;
    let config = state.config.clone();
    let attempts = state.admin_attempts.clone();
    let valid = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let valid = PasswordHash::new(&config.admin_token_hash).is_ok_and(|hash| {
            Argon2::default()
                .verify_password(token.as_bytes(), &hash)
                .is_ok()
        });
        attempts.record(ip, Instant::now(), valid);
        valid
    })
    .await?;
    if valid {
        Ok(next.run(request).await)
    } else {
        Err(AppError::Unauthorized)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lockout_escalates_then_clears_on_success() {
        let attempts = AdminAttempts::default();
        let ip = "127.0.0.1".parse().unwrap();
        let start = Instant::now();
        for _ in 0..5 {
            attempts.record(ip, start, false);
        }
        assert!(matches!(
            attempts.check(ip, start),
            Err(AppError::AdminLocked(60))
        ));
        let later = start + Duration::from_secs(60);
        assert!(attempts.check(ip, later).is_ok());
        attempts.record(ip, later, false);
        assert!(matches!(
            attempts.check(ip, later),
            Err(AppError::AdminLocked(120))
        ));
        attempts.record(ip, later + Duration::from_secs(120), true);
        assert!(attempts.check(ip, later + Duration::from_secs(120)).is_ok());
    }

    #[test]
    fn token_hash_uses_a_fresh_salt() {
        let first = hash_admin_token("a-test-token").unwrap();
        let second = hash_admin_token("a-test-token").unwrap();
        assert_ne!(first, second);
        assert!(valid_hash(&first));
        assert!(
            Argon2::default()
                .verify_password(b"a-test-token", &PasswordHash::new(&first).unwrap())
                .is_ok()
        );
    }
}
