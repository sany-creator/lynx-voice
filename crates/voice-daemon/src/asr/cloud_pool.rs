//! Credential-free skeleton & state machine for a warm cloud WebSocket/Opus connection pool.
//!
//! No provider endpoints, keys, device IDs, or credentials are embedded in this crate.
//! A future transport implementation plugs into [`CloudPool`] to:
//! 1. Keep 1 warm TLS+WS connection open with idle Ping/Pong keepalives.
//! 2. Reuse a single `libopus` encoder via `OPUS_RESET_STATE` across sessions (~0.11ms).
//! 3. Reuse `StartTask` across multiple `StartSession`/`FinishSession` cycles (falling back
//!    to a spare pre-warmed socket if the server closes the Task).
//! 4. Automatically fall back to resident local `x-asr-960ms` when connect latency exceeds
//!    [`WarmPoolConfig::connect_timeout_ms`] (default 400ms) or the host is offline.

use std::time::{Duration, Instant};

/// Tuning parameters for the warm cloud WebSocket/Opus connection pool.
#[derive(Debug, Clone)]
pub struct WarmPoolConfig {
    /// Whether a cloud transport has been explicitly configured at runtime.
    pub configured: bool,
    /// Interval between idle WebSocket Ping keepalive frames.
    pub idle_keepalive: Duration,
    /// Maximum age of an idle connection before proactive refresh.
    pub max_idle_age: Duration,
    /// Connect/acquire budget before automatic fallback to local `xasr`.
    pub connect_timeout_ms: u64,
    /// Base exponential reconnect backoff.
    pub reconnect_backoff_base: Duration,
    /// Maximum exponential reconnect backoff.
    pub reconnect_backoff_max: Duration,
    /// Opus frame packetization size (`10`, `20`, or `40` ms).
    pub opus_frame_ms: u32,
    /// Enable server-side two-pass/three-pass contextual rewrite.
    pub allow_twopass: bool,
}

impl Default for WarmPoolConfig {
    fn default() -> Self {
        Self {
            configured: false,
            idle_keepalive: Duration::from_secs(20),
            max_idle_age: Duration::from_secs(45),
            connect_timeout_ms: 400,
            reconnect_backoff_base: Duration::from_millis(500),
            reconnect_backoff_max: Duration::from_secs(30),
            opus_frame_ms: 20,
            allow_twopass: true,
        }
    }
}

/// Lifecycle state of the warm cloud connection pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolState {
    Disconnected,
    Connecting,
    WarmIdle,
    InSession,
    FallbackLocal,
}

impl PoolState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disconnected => "disconnected",
            Self::Connecting => "connecting",
            Self::WarmIdle => "warm_idle",
            Self::InSession => "in_session",
            Self::FallbackLocal => "fallback_local",
        }
    }
}

/// Keepalive & session-reuse decision returned by [`CloudPool::check_keepalive`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepaliveAction {
    None,
    SendPing,
    RefreshConnection,
    WaitBackoff,
}

/// State machine managing warm connection reuse and fallback policy.
#[derive(Debug)]
pub struct CloudPool {
    cfg: WarmPoolConfig,
    state: PoolState,
    warmed_at: Option<Instant>,
    last_activity_at: Option<Instant>,
    last_failure_at: Option<Instant>,
    consecutive_failures: u32,
    reuse_count: u64,
    reconnect_count: u64,
}

impl CloudPool {
    pub fn new(cfg: WarmPoolConfig) -> Self {
        Self {
            cfg,
            state: PoolState::Disconnected,
            warmed_at: None,
            last_activity_at: None,
            last_failure_at: None,
            consecutive_failures: 0,
            reuse_count: 0,
            reconnect_count: 0,
        }
    }

    pub fn config(&self) -> &WarmPoolConfig {
        &self.cfg
    }

    pub fn state(&self) -> PoolState {
        self.state
    }

    pub fn reuse_count(&self) -> u64 {
        self.reuse_count
    }

    pub fn reconnect_count(&self) -> u64 {
        self.reconnect_count
    }

    pub fn is_available(&self) -> bool {
        self.cfg.configured
    }

    /// Return true if elapsed connect time exceeds the fallback threshold (`> 400ms`).
    pub fn should_fallback_for_latency(&self, connect_elapsed: Duration) -> bool {
        connect_elapsed.as_millis() as u64 > self.cfg.connect_timeout_ms
    }

    /// Mark the pool as having established a warm authenticated connection.
    pub fn mark_warm(&mut self, now: Instant) {
        self.state = PoolState::WarmIdle;
        self.warmed_at = Some(now);
        self.last_activity_at = Some(now);
        self.consecutive_failures = 0;
        self.reconnect_count += 1;
    }

    /// Attempt to borrow the warm connection for a new utterance session.
    ///
    /// Returns `Ok(true)` if an existing warm connection was reused, or `Err(reason)`
    /// when callers should immediately fall back to local `xasr`.
    pub fn acquire_session(&mut self, now: Instant) -> Result<bool, &'static str> {
        if !self.cfg.configured {
            self.state = PoolState::FallbackLocal;
            return Err("cloud_unconfigured");
        }
        match self.state {
            PoolState::WarmIdle => {
                if let Some(warmed_at) = self.warmed_at {
                    if now.duration_since(warmed_at) >= self.cfg.max_idle_age {
                        self.state = PoolState::Disconnected;
                        return Err("cloud_stale");
                    }
                }
                self.state = PoolState::InSession;
                self.last_activity_at = Some(now);
                self.reuse_count += 1;
                Ok(true)
            }
            PoolState::FallbackLocal | PoolState::Disconnected => {
                self.state = PoolState::FallbackLocal;
                Err("cloud_offline")
            }
            PoolState::Connecting => {
                self.state = PoolState::FallbackLocal;
                Err("cloud_connecting")
            }
            PoolState::InSession => Err("cloud_busy"),
        }
    }

    /// Return the connection to `WarmIdle` if the server kept the Task alive.
    pub fn release_session(&mut self, task_reusable: bool, now: Instant) {
        if task_reusable {
            self.state = PoolState::WarmIdle;
            self.last_activity_at = Some(now);
        } else {
            self.state = PoolState::Disconnected;
            self.warmed_at = None;
        }
    }

    /// Record a connection timeout/error and enter local fallback with backoff.
    pub fn record_failure(&mut self, now: Instant) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.last_failure_at = Some(now);
        self.warmed_at = None;
        self.state = PoolState::FallbackLocal;
    }

    /// Compute the current exponential reconnect backoff duration.
    pub fn current_backoff(&self) -> Duration {
        let exp = self.consecutive_failures.saturating_sub(1).min(8);
        let mult = 1u32 << exp;
        self.cfg
            .reconnect_backoff_base
            .saturating_mul(mult)
            .min(self.cfg.reconnect_backoff_max)
    }

    /// Poll the keepalive state machine.
    pub fn check_keepalive(&self, now: Instant) -> KeepaliveAction {
        if !self.cfg.configured {
            return KeepaliveAction::None;
        }
        match self.state {
            PoolState::WarmIdle => {
                if let Some(warmed_at) = self.warmed_at {
                    if now.duration_since(warmed_at) >= self.cfg.max_idle_age {
                        return KeepaliveAction::RefreshConnection;
                    }
                }
                if let Some(last) = self.last_activity_at {
                    if now.duration_since(last) >= self.cfg.idle_keepalive {
                        return KeepaliveAction::SendPing;
                    }
                }
                KeepaliveAction::None
            }
            PoolState::FallbackLocal | PoolState::Disconnected => {
                if let Some(failed_at) = self.last_failure_at {
                    if now.duration_since(failed_at) < self.current_backoff() {
                        return KeepaliveAction::WaitBackoff;
                    }
                }
                KeepaliveAction::RefreshConnection
            }
            PoolState::Connecting | PoolState::InSession => KeepaliveAction::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_pool_reuse_keepalive_and_fallback() {
        let cfg = WarmPoolConfig {
            configured: true,
            idle_keepalive: Duration::from_secs(10),
            max_idle_age: Duration::from_secs(30),
            connect_timeout_ms: 400,
            ..WarmPoolConfig::default()
        };
        let mut pool = CloudPool::new(cfg);
        let t0 = Instant::now();

        assert_eq!(pool.acquire_session(t0), Err("cloud_offline"));
        assert_eq!(pool.state(), PoolState::FallbackLocal);

        pool.mark_warm(t0);
        assert_eq!(pool.state(), PoolState::WarmIdle);
        assert_eq!(pool.acquire_session(t0 + Duration::from_secs(2)), Ok(true));
        assert_eq!(pool.reuse_count(), 1);
        pool.release_session(true, t0 + Duration::from_secs(5));
        assert_eq!(
            pool.check_keepalive(t0 + Duration::from_secs(16)),
            KeepaliveAction::SendPing
        );
        assert_eq!(
            pool.check_keepalive(t0 + Duration::from_secs(31)),
            KeepaliveAction::RefreshConnection
        );

        assert!(pool.should_fallback_for_latency(Duration::from_millis(401)));
        assert!(!pool.should_fallback_for_latency(Duration::from_millis(400)));

        pool.record_failure(t0 + Duration::from_secs(32));
        assert_eq!(pool.state(), PoolState::FallbackLocal);
        assert_eq!(
            pool.check_keepalive(t0 + Duration::from_secs(32)),
            KeepaliveAction::WaitBackoff
        );
    }

    #[test]
    fn unconfigured_pool_always_falls_back_cleanly() {
        let mut pool = CloudPool::new(WarmPoolConfig::default());
        assert_eq!(pool.acquire_session(Instant::now()), Err("cloud_unconfigured"));
        assert_eq!(pool.check_keepalive(Instant::now()), KeepaliveAction::None);
    }
}
