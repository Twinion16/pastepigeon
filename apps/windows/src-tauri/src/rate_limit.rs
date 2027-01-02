//! Tiny per-IP fixed-window connection rate limiter.
//!
//! This is a cheap first line of defence for the LAN-facing listeners. It is
//! deliberately not a substitute for firewall rules: it only caps how many
//! new TCP connections (or WebSocket upgrades) one source address may open in
//! a short window.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Prune the bucket map once it grows beyond this many tracked addresses.
const PRUNE_THRESHOLD: usize = 1024;

#[derive(Debug, Clone, Copy)]
struct Bucket {
    window_start: Instant,
    count: u32,
}

/// Fixed-window counter keyed by source IP.
pub struct RateLimiter {
    limit: u32,
    window: Duration,
    buckets: Mutex<HashMap<IpAddr, Bucket>>,
}

impl RateLimiter {
    pub fn new(limit: u32, window: Duration) -> Self {
        Self {
            limit: limit.max(1),
            window,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// Record an attempt from `ip` at `now`, returning `true` when allowed.
    pub fn allow_at(&self, ip: IpAddr, now: Instant) -> bool {
        let mut buckets = self
            .buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if buckets.len() >= PRUNE_THRESHOLD {
            buckets.retain(|_, bucket| {
                now.saturating_duration_since(bucket.window_start) < self.window
            });
            // Still too many active sources: refuse new ones rather than grow
            // without bound. Existing buckets continue to age out normally.
            if buckets.len() >= PRUNE_THRESHOLD && !buckets.contains_key(&ip) {
                return false;
            }
        }
        match buckets.get_mut(&ip) {
            Some(bucket) if now.saturating_duration_since(bucket.window_start) < self.window => {
                if bucket.count >= self.limit {
                    false
                } else {
                    bucket.count += 1;
                    true
                }
            }
            _ => {
                buckets.insert(
                    ip,
                    Bucket {
                        window_start: now,
                        count: 1,
                    },
                );
                true
            }
        }
    }

    /// Record an attempt from `ip` now.
    pub fn allow(&self, ip: IpAddr) -> bool {
        self.allow_at(ip, Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn allows_up_to_limit_then_blocks_until_window_resets() {
        let limiter = RateLimiter::new(3, Duration::from_secs(10));
        let ip = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20));
        let start = Instant::now();

        assert!(limiter.allow_at(ip, start));
        assert!(limiter.allow_at(ip, start + Duration::from_secs(1)));
        assert!(limiter.allow_at(ip, start + Duration::from_secs(2)));
        assert!(!limiter.allow_at(ip, start + Duration::from_secs(9)));
        // Another source is unaffected.
        let other = IpAddr::V6(Ipv6Addr::LOCALHOST);
        assert!(limiter.allow_at(other, start + Duration::from_secs(9)));
        // A full window after the first attempt the counter resets and the
        // full allowance is available again.
        assert!(limiter.allow_at(ip, start + Duration::from_secs(10)));
        assert!(limiter.allow_at(ip, start + Duration::from_secs(11)));
        assert!(limiter.allow_at(ip, start + Duration::from_secs(12)));
        assert!(!limiter.allow_at(ip, start + Duration::from_secs(13)));
    }

    #[test]
    fn zero_limit_is_treated_as_one() {
        let limiter = RateLimiter::new(0, Duration::from_secs(1));
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let now = Instant::now();
        assert!(limiter.allow_at(ip, now));
        assert!(!limiter.allow_at(ip, now));
    }
}
