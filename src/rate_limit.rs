use std::{
    collections::{HashMap, VecDeque},
    net::{IpAddr, Ipv6Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crate::{error::AppError, state::AppState};
use axum::{
    extract::{ConnectInfo, Request, State},
    middleware::Next,
    response::Response,
};

const WINDOW: Duration = Duration::from_secs(60);
const MAX_REQUESTS_PER_WINDOW: usize = 5;
const MAX_TRACKED_CLIENTS: usize = 8192;

// A shared callable lets tests advance time without sleeping or changing production behavior.
type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

#[derive(Clone)]
pub struct ContactRateLimiter {
    state: Arc<Mutex<RateLimitState>>,
    clock: Clock,
    capacity: usize,
}

struct RateLimitState {
    requests: HashMap<IpAddr, VecDeque<Instant>>,
    last_cleanup: Instant,
}

pub(crate) fn client_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(ip) => {
            // Mapped IPv4 addresses must share a bucket with their IPv4 equivalent.
            if let Some(ip) = ip.to_ipv4_mapped() {
                return IpAddr::V4(ip);
            }
            let prefix = u128::from(ip) & (u128::MAX << 64);
            IpAddr::V6(Ipv6Addr::from(prefix))
        }
        ip => ip,
    }
}

impl Default for ContactRateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl ContactRateLimiter {
    pub fn new() -> Self {
        Self::with_clock(Arc::new(Instant::now), MAX_TRACKED_CLIENTS)
    }

    fn with_clock(clock: Clock, capacity: usize) -> Self {
        Self {
            state: Arc::new(Mutex::new(RateLimitState {
                requests: HashMap::new(),
                last_cleanup: clock(),
            })),
            clock,
            capacity,
        }
    }

    pub fn check(&self, ip: IpAddr) -> Result<(), AppError> {
        let ip = client_key(ip);
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Sample while locked so concurrent requests cannot enqueue timestamps out of order.
        let now = (self.clock)();
        if now.saturating_duration_since(state.last_cleanup) >= WINDOW
            || (!state.requests.contains_key(&ip) && state.requests.len() >= self.capacity)
        {
            state.requests.retain(|_, requests| {
                prune(requests, now);
                !requests.is_empty()
            });
            state.last_cleanup = now;
        }
        if !state.requests.contains_key(&ip) && state.requests.len() >= self.capacity {
            // Evict the least recently admitted client so capacity cannot lock out newcomers.
            let oldest = state
                .requests
                .iter()
                .min_by_key(|(_, times)| times.back().copied())
                .map(|(ip, _)| *ip);
            if let Some(oldest) = oldest {
                state.requests.remove(&oldest);
            }
        }
        let requests = state.requests.entry(ip).or_default();
        prune(requests, now);
        if requests.len() >= MAX_REQUESTS_PER_WINDOW {
            return Err(AppError::RateLimited);
        }
        requests.push_back(now);
        Ok(())
    }
}

fn prune(requests: &mut VecDeque<Instant>, now: Instant) {
    while requests
        .front()
        .is_some_and(|time| now.saturating_duration_since(*time) >= WINDOW)
    {
        requests.pop_front();
    }
}

pub(crate) fn client_ip(request: &Request, trusted_proxy: bool) -> Result<IpAddr, AppError> {
    if trusted_proxy
        && let Some(ip) = request
            .headers()
            .get("x-forwarded-for")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(',').next())
            .and_then(|value| value.trim().parse().ok())
    {
        return Ok(ip);
    }
    request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(address)| address.ip())
        .ok_or(AppError::ClientAddressUnavailable)
}

pub(crate) async fn limit_contact(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Result<Response, AppError> {
    state
        .service
        .check_contact_limit(client_ip(&request, state.config.trusted_proxy)?)?;
    Ok(next.run(request).await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn controlled(capacity: usize) -> (ContactRateLimiter, Arc<Mutex<Instant>>) {
        let time = Arc::new(Mutex::new(Instant::now()));
        let clock_time = time.clone();
        (
            ContactRateLimiter::with_clock(Arc::new(move || *clock_time.lock().unwrap()), capacity),
            time,
        )
    }

    #[test]
    fn allows_five_requests_then_limits_the_client() {
        let limiter = ContactRateLimiter::new();
        let ip = IpAddr::from([127, 0, 0, 1]);
        for _ in 0..5 {
            assert!(limiter.check(ip).is_ok());
        }
        assert!(matches!(limiter.check(ip), Err(AppError::RateLimited)));
    }

    #[test]
    fn ipv6_clients_share_a_64_bit_prefix() {
        let limiter = ContactRateLimiter::new();
        for suffix in 1..=5 {
            assert!(
                limiter
                    .check(format!("2001:db8:1:2::{suffix}").parse().unwrap())
                    .is_ok()
            );
        }
        assert!(matches!(
            limiter.check("2001:db8:1:2::ffff".parse().unwrap()),
            Err(AppError::RateLimited)
        ));
        assert!(limiter.check("2001:db8:1:3::1".parse().unwrap()).is_ok());
        assert_eq!(
            client_key("::ffff:127.0.0.1".parse().unwrap()),
            IpAddr::from([127, 0, 0, 1])
        );
    }

    #[test]
    fn window_expires_at_the_boundary() {
        let (limiter, time) = controlled(8);
        let ip = IpAddr::from([127, 0, 0, 1]);
        for _ in 0..5 {
            limiter.check(ip).unwrap();
        }
        *time.lock().unwrap() += WINDOW - Duration::from_nanos(1);
        assert!(limiter.check(ip).is_err());
        *time.lock().unwrap() += Duration::from_nanos(1);
        assert!(limiter.check(ip).is_ok());
    }

    #[test]
    fn full_table_evicts_the_oldest_client() {
        let (limiter, time) = controlled(2);
        let a = IpAddr::from([127, 0, 0, 1]);
        let b = IpAddr::from([127, 0, 0, 2]);
        let c = IpAddr::from([127, 0, 0, 3]);
        limiter.check(a).unwrap();
        *time.lock().unwrap() += Duration::from_secs(1);
        limiter.check(b).unwrap();
        limiter.check(c).unwrap();
        let state = limiter.state.lock().unwrap();
        assert!(!state.requests.contains_key(&a));
        assert!(state.requests.contains_key(&b));
        assert!(state.requests.contains_key(&c));
    }

    #[test]
    fn cleanup_runs_at_the_interval_or_when_a_new_client_needs_capacity() {
        let (limiter, time) = controlled(2);
        let [a, b, c] = [[127, 0, 0, 1], [127, 0, 0, 2], [127, 0, 0, 3]].map(IpAddr::from);
        let start = *time.lock().unwrap();
        limiter.check(a).unwrap();
        *time.lock().unwrap() += Duration::from_secs(1);
        limiter.check(b).unwrap(); // an unknown client when there is room
        limiter.check(a).unwrap(); // a known client at capacity
        assert_eq!(limiter.state.lock().unwrap().last_cleanup, start);
        *time.lock().unwrap() += Duration::from_secs(1);
        limiter.check(c).unwrap(); // an unknown client at capacity
        let pressure_cleanup = *time.lock().unwrap();
        assert_eq!(limiter.state.lock().unwrap().last_cleanup, pressure_cleanup);
        *time.lock().unwrap() += WINDOW;
        limiter.check(c).unwrap(); // interval cleanup also occurs for a known client
        let state = limiter.state.lock().unwrap();
        assert_eq!(state.last_cleanup, pressure_cleanup + WINDOW);
        assert_eq!(state.requests.len(), 1);
    }

    #[test]
    fn forwarded_addresses_are_only_used_when_explicitly_trusted() {
        use axum::{body::Body, http::Request};
        let mut request = Request::builder()
            .header("x-forwarded-for", "203.0.113.5, 10.0.0.1")
            .body(Body::empty())
            .unwrap();
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 12345))));
        assert_eq!(
            client_ip(&request, false).unwrap(),
            IpAddr::from([127, 0, 0, 1])
        );
        assert_eq!(
            client_ip(&request, true).unwrap(),
            IpAddr::from([203, 0, 113, 5])
        );
        request
            .headers_mut()
            .insert("x-forwarded-for", "invalid, 203.0.113.5".parse().unwrap());
        assert_eq!(
            client_ip(&request, true).unwrap(),
            IpAddr::from([127, 0, 0, 1])
        );
    }

    proptest! {
        #[test]
        fn at_most_five_admissions_in_every_sliding_window(deltas in prop::collection::vec(prop_oneof![Just(0u64), 0u64..20_000], 1..300)) {
            let (limiter, time) = controlled(8);
            let mut elapsed = 0u64;
            let mut admitted = VecDeque::new();
            for delta in deltas {
                elapsed += delta;
                *time.lock().unwrap() += Duration::from_millis(delta);
                if limiter.check(IpAddr::from([127, 0, 0, 1])).is_ok() {
                    admitted.push_back(elapsed);
                }
                while admitted.front().is_some_and(|then| elapsed - then >= 60_000) { admitted.pop_front(); }
                prop_assert!(admitted.len() <= 5);
            }
        }
    }
}
