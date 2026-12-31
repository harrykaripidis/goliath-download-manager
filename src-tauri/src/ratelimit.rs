//! Token-bucket rate limiter with live rate updates and cancellation.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

/// Maximum time slept between cancellation checks.
pub const MAX_SLEEP_SLICE: Duration = Duration::from_millis(100);
/// Idle token bucket capacity is at least this many bytes (and at least one
/// second worth of tokens) so a single chunk can always make progress.
const MIN_BURST_BYTES: f64 = 64.0 * 1024.0;

struct TokenState {
    tokens: f64,
    last_refill: Instant,
}

/// Token bucket shared by one or many streams.
///
/// * `rate_bps == 0` means unlimited.
/// * The bucket starts empty and refills at `rate_bps` bytes per second.
/// * Waiting is done in slices of at most 100 ms so cancellation and live
///   rate changes are observed promptly.
pub struct RateLimiter {
    rate_bps: AtomicU64,
    state: Mutex<TokenState>,
}

impl RateLimiter {
    pub fn new(rate_bps: u64) -> Self {
        RateLimiter {
            rate_bps: AtomicU64::new(rate_bps),
            state: Mutex::new(TokenState {
                tokens: 0.0,
                last_refill: Instant::now(),
            }),
        }
    }

    pub fn rate(&self) -> u64 {
        self.rate_bps.load(Ordering::Relaxed)
    }

    /// Update the rate live. Positive balances are cleared so a stricter limit
    /// takes effect immediately, while outstanding reservations (negative
    /// balances) keep being paid off at the new rate.
    pub fn set_rate(&self, rate_bps: u64) {
        let prev = self.rate_bps.swap(rate_bps, Ordering::Relaxed);
        if prev != rate_bps {
            let mut st = self.lock_state();
            st.tokens = st.tokens.min(0.0);
            st.last_refill = Instant::now();
        }
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, TokenState> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Wait until `bytes` may be transferred. Returns `false` if cancelled
    /// while waiting, `true` once the bytes have been accounted for.
    ///
    /// The cost is reserved immediately as a debt on the bucket. The caller
    /// then waits until refills have paid off the bucket balance. This keeps
    /// the math exact for arbitrary chunk sizes (even larger than the burst)
    /// and avoids starving large requests behind small ones.
    pub async fn acquire(&self, bytes: u64, cancel: &CancellationToken) -> bool {
        if cancel.is_cancelled() {
            return false;
        }
        if bytes == 0 {
            return true;
        }
        let mut reserved = false;
        loop {
            if cancel.is_cancelled() {
                return false;
            }
            let rate = self.rate_bps.load(Ordering::Relaxed);
            if rate == 0 {
                return true;
            }
            let rate_f = rate as f64;
            let wait_secs = {
                let mut st = self.lock_state();
                let now = Instant::now();
                let elapsed = now.saturating_duration_since(st.last_refill).as_secs_f64();
                let burst = rate_f.max(MIN_BURST_BYTES);
                st.tokens = (st.tokens + elapsed * rate_f).min(burst);
                st.last_refill = now;
                if !reserved {
                    st.tokens -= bytes as f64;
                    reserved = true;
                }
                if st.tokens >= 0.0 {
                    return true;
                }
                (-st.tokens) / rate_f
            };
            // Sleep in short slices, re-checking cancellation and rate changes.
            let mut sleep_for = Duration::from_secs_f64(wait_secs.max(0.0));
            if sleep_for > MAX_SLEEP_SLICE {
                sleep_for = MAX_SLEEP_SLICE;
            }
            if sleep_for < Duration::from_millis(1) {
                sleep_for = Duration::from_millis(1);
            }
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return false,
                _ = tokio::time::sleep(sleep_for) => {}
            }
        }
    }
}

impl std::fmt::Debug for RateLimiter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RateLimiter")
            .field("rate_bps", &self.rate())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unlimited_and_zero_byte_acquires_are_instant() {
        let limiter = RateLimiter::new(0);
        let cancel = CancellationToken::new();
        let start = Instant::now();
        assert!(limiter.acquire(10_000_000, &cancel).await);
        assert!(start.elapsed() < Duration::from_millis(100));

        let limited = RateLimiter::new(1);
        assert!(limited.acquire(0, &cancel).await);
    }

    #[tokio::test]
    async fn cancelled_token_is_rejected() {
        let limiter = RateLimiter::new(1000);
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(!limiter.acquire(1, &cancel).await);
    }

    #[tokio::test]
    async fn throttles_to_configured_rate() {
        // 200 kB/s for 100 kB → about 0.5 s.
        let limiter = RateLimiter::new(200_000);
        let cancel = CancellationToken::new();
        let start = Instant::now();
        assert!(limiter.acquire(100_000, &cancel).await);
        let elapsed = start.elapsed();
        assert!(
            elapsed >= Duration::from_millis(400) && elapsed < Duration::from_millis(1500),
            "unexpected elapsed: {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn concurrent_acquires_share_one_bucket() {
        let limiter = std::sync::Arc::new(RateLimiter::new(100_000));
        let cancel = CancellationToken::new();
        let start = Instant::now();
        let mut handles = Vec::new();
        for _ in 0..3 {
            let l = limiter.clone();
            let c = cancel.clone();
            handles.push(tokio::spawn(async move { l.acquire(50_000, &c).await }));
        }
        for h in handles {
            assert!(h.await.unwrap());
        }
        // 150 kB at 100 kB/s → ≥ ~1.4 s (allowing scheduling slop).
        let elapsed = start.elapsed();
        assert!(
            elapsed >= Duration::from_millis(1300),
            "shared bucket did not throttle: {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn cancellation_interrupts_long_wait() {
        let limiter = std::sync::Arc::new(RateLimiter::new(1000));
        let cancel = CancellationToken::new();
        let l = limiter.clone();
        let c = cancel.clone();
        let handle = tokio::spawn(async move { l.acquire(1_000_000, &c).await });
        tokio::time::sleep(Duration::from_millis(80)).await;
        let start = Instant::now();
        cancel.cancel();
        let acquired = handle.await.unwrap();
        assert!(!acquired);
        assert!(start.elapsed() < Duration::from_millis(400));
    }

    #[tokio::test]
    async fn live_rate_change_unblocks_waiter() {
        let limiter = std::sync::Arc::new(RateLimiter::new(1000));
        let cancel = CancellationToken::new();
        let l = limiter.clone();
        let c = cancel.clone();
        let handle = tokio::spawn(async move { l.acquire(500_000, &c).await });
        tokio::time::sleep(Duration::from_millis(120)).await;
        limiter.set_rate(0);
        let acquired = tokio::time::timeout(Duration::from_millis(600), handle)
            .await
            .expect("waiter did not wake after rate change")
            .unwrap();
        assert!(acquired);
        assert_eq!(limiter.rate(), 0);
    }

    #[tokio::test]
    async fn chunks_larger_than_burst_complete() {
        // 500 kB at 1 MB/s → ~0.5 s even though it exceeds the 64 KiB burst.
        let limiter = RateLimiter::new(1_000_000);
        let cancel = CancellationToken::new();
        let start = Instant::now();
        let acquired = tokio::time::timeout(
            Duration::from_secs(3),
            limiter.acquire(500_000, &cancel),
        )
        .await
        .expect("acquire with cost > burst must not hang");
        assert!(acquired);
        let elapsed = start.elapsed();
        assert!(elapsed >= Duration::from_millis(450), "too fast: {elapsed:?}");
        assert!(elapsed < Duration::from_millis(1500), "too slow: {elapsed:?}");
    }

    #[tokio::test]
    async fn live_rate_change_throttles_immediately() {
        let limiter = RateLimiter::new(0);
        let cancel = CancellationToken::new();
        assert!(limiter.acquire(1000, &cancel).await);
        limiter.set_rate(100_000);
        let start = Instant::now();
        assert!(limiter.acquire(50_000, &cancel).await);
        assert!(start.elapsed() >= Duration::from_millis(350));
    }
}
