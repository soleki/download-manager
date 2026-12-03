use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A simple token-bucket rate limiter shared by every connection of a
/// download. `rate` is in bytes per second; the bucket holds at most one
/// second of burst.
pub struct RateLimiter {
    rate: f64,
    capacity: f64,
    bucket: Mutex<Bucket>,
}

struct Bucket {
    tokens: f64,
    last: Instant,
}

impl RateLimiter {
    pub fn new(bytes_per_sec: u64) -> Self {
        let rate = bytes_per_sec.max(1) as f64;
        Self {
            rate,
            capacity: rate,
            bucket: Mutex::new(Bucket {
                tokens: rate,
                last: Instant::now(),
            }),
        }
    }

    /// Wait until `n` bytes may be transferred. Large `n` is split into
    /// one-second slices so a single chunk cannot bypass the limit.
    pub async fn acquire(&self, n: u64) {
        let mut remaining = n as f64;
        while remaining > 0.0 {
            let take = remaining.min(self.capacity);
            let wait = {
                let mut b = self.bucket.lock().unwrap_or_else(|e| e.into_inner());
                let now = Instant::now();
                let elapsed = now.duration_since(b.last).as_secs_f64();
                b.last = now;
                b.tokens = (b.tokens + elapsed * self.rate).min(self.capacity);

                if b.tokens >= take {
                    b.tokens -= take;
                    None
                } else {
                    let deficit = take - b.tokens;
                    b.tokens = 0.0;
                    Some(Duration::from_secs_f64(deficit / self.rate))
                }
            };

            if let Some(d) = wait {
                tokio::time::sleep(d).await;
            }
            remaining -= take;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn limiter_allows_within_burst() {
        let limiter = RateLimiter::new(1_000_000);
        let start = Instant::now();
        limiter.acquire(100_000).await; // well within the 1s burst
        assert!(start.elapsed() < Duration::from_millis(200));
    }

    #[tokio::test]
    async fn limiter_throttles_above_burst() {
        let limiter = RateLimiter::new(100_000);
        let start = Instant::now();
        limiter.acquire(200_000).await; // needs ~1s of budget
        assert!(start.elapsed() >= Duration::from_millis(400));
    }
}
