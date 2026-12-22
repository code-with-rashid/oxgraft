//! Provider retries with exponential backoff (SPEC-0001 AC5).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use oxgraft_seams::{Completion, CompletionRequest, Provider, ProviderError};

#[derive(Debug, Clone, Copy)]
pub struct RetryPolicy {
    pub max_attempts: u32,
    pub base: Duration,
    pub max_wait: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self { max_attempts: 6, base: Duration::from_millis(1_000), max_wait: Duration::from_secs(60) }
    }
}

impl RetryPolicy {
    /// Wait before retry number `attempt` (1-based), honouring a server hint.
    pub fn wait(&self, attempt: u32, hint_ms: Option<u64>) -> Duration {
        if let Some(ms) = hint_ms {
            return Duration::from_millis(ms).min(self.max_wait);
        }
        let factor = 2u32.saturating_pow(attempt.saturating_sub(1).min(16));
        let jitter = Duration::from_millis(u64::from(
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_millis()).unwrap_or(0)
                % 250,
        ));
        (self.base * factor + jitter).min(self.max_wait)
    }
}

/// Call the provider, retrying transient failures. `on_retry(attempt, wait, error)` is called before each wait.
/// Once `cancel` is set (Ctrl-C) no further attempt is made, and a wait between
/// attempts ends early, within [`CANCEL_POLL`] (SPEC-0006 AC300).
pub fn complete_with_retries(
    provider: &dyn Provider,
    request: &CompletionRequest,
    policy: &RetryPolicy,
    sleep: &dyn Fn(Duration),
    cancel: &AtomicBool,
    on_retry: &mut dyn FnMut(u32, Duration, &ProviderError),
) -> Result<Completion, ProviderError> {
    with_retries(policy, sleep, cancel, on_retry, &mut || provider.complete(request))
}

/// Stream from the provider (ADR 0007), retrying transient failures. Text already
/// delivered by a failed attempt is followed by `on_retry`, so renderers can start over.
pub fn stream_with_retries(
    provider: &dyn Provider,
    request: &CompletionRequest,
    policy: &RetryPolicy,
    sleep: &dyn Fn(Duration),
    cancel: &AtomicBool,
    on_retry: &mut dyn FnMut(u32, Duration, &ProviderError),
    on_text: &mut dyn FnMut(&str),
) -> Result<Completion, ProviderError> {
    with_retries(policy, sleep, cancel, on_retry, &mut || provider.stream(request, on_text))
}

/// How often a wait between attempts checks for Ctrl-C (SPEC-0006 AC300).
pub const CANCEL_POLL: Duration = Duration::from_millis(100);

/// Note added to the last error when Ctrl-C ended the retries.
const NOT_RETRIED: &str = "(interrupted by the user; not retried)";

/// Prefix of provider errors for streams that stopped making progress
/// (kept equal to `oxgraft_providers::http::STALLED`; core can't depend on providers).
pub const STALLED: &str = "stream stalled";

fn with_retries(
    policy: &RetryPolicy,
    sleep: &dyn Fn(Duration),
    cancel: &AtomicBool,
    on_retry: &mut dyn FnMut(u32, Duration, &ProviderError),
    call: &mut dyn FnMut() -> Result<Completion, ProviderError>,
) -> Result<Completion, ProviderError> {
    let mut attempt = 0;
    let mut stalls = 0;
    loop {
        attempt += 1;
        match call() {
            Ok(c) => return Ok(c),
            // A stalled stream usually stalls again at the same point (e.g. a provider
            // holding back huge tool arguments): retry it once, not `max_attempts` times
            // of a long idle timeout each (GRAFT-0137, after Qwen Code).
            Err(e) if e.message.starts_with(STALLED) && stalls >= 1 => return Err(e),
            // The server asked for a longer pause than we'd wait: retrying sooner only
            // burns attempts against the same limit (GRAFT-0156, after Codewhale).
            Err(mut e)
                if e.retryable() && e.retry_after_ms.is_some_and(|ms| ms > policy.max_wait.as_millis() as u64) =>
            {
                let secs = e.retry_after_ms.unwrap_or(0).div_ceil(1000);
                e.message = format!("{} (the server asked to wait {secs} s; not retried)", e.message);
                return Err(e);
            }
            // Ctrl-C while a request was failing: no further attempt (SPEC-0006 AC300).
            Err(mut e) if e.retryable() && cancel.load(Ordering::Relaxed) => {
                e.message = format!("{} {NOT_RETRIED}", e.message);
                return Err(e);
            }
            Err(mut e) if e.retryable() && attempt < policy.max_attempts => {
                if e.message.starts_with(STALLED) {
                    stalls += 1;
                }
                let wait = policy.wait(attempt, e.retry_after_ms);
                on_retry(attempt, wait, &e);
                // The wait is cut into slices so Ctrl-C ends it early.
                let mut left = wait;
                while !left.is_zero() && !cancel.load(Ordering::Relaxed) {
                    let step = left.min(CANCEL_POLL);
                    sleep(step);
                    left -= step;
                }
                if cancel.load(Ordering::Relaxed) {
                    e.message = format!("{} {NOT_RETRIED}", e.message);
                    return Err(e);
                }
            }
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxgraft_seams::{ErrorKind, Message, StopReason, Usage};
    use std::sync::Mutex;

    struct Flaky {
        failures: Mutex<Vec<ErrorKind>>,
    }

    impl Provider for Flaky {
        fn id(&self) -> &str {
            "flaky"
        }
        fn complete(&self, _r: &CompletionRequest) -> Result<Completion, ProviderError> {
            match self.failures.lock().unwrap().pop() {
                Some(kind) => Err(ProviderError::new("flaky", kind, "nope")),
                None => Ok(Completion { content: vec![], stop: StopReason::EndTurn, usage: Usage::default() }),
            }
        }
    }

    fn req() -> CompletionRequest {
        CompletionRequest {
            model: "m".into(),
            system: String::new(),
            messages: vec![Message::user("x")],
            tools: vec![],
            max_tokens: 1,
            session_id: None,
        }
    }

    // SPEC-0001 AC5
    #[test]
    fn retries_transient_then_succeeds() {
        let p = Flaky { failures: Mutex::new(vec![ErrorKind::Transient, ErrorKind::Transient]) };
        let mut retries = 0;
        let r = complete_with_retries(
            &p,
            &req(),
            &RetryPolicy::default(),
            &|_| {},
            &AtomicBool::new(false),
            &mut |_, _, _| retries += 1,
        );
        assert!(r.is_ok());
        assert_eq!(retries, 2);
    }

    #[test]
    fn does_not_retry_auth_errors_and_gives_up_eventually() {
        let p = Flaky { failures: Mutex::new(vec![ErrorKind::Auth]) };
        let mut retries = 0;
        assert!(
            complete_with_retries(
                &p,
                &req(),
                &RetryPolicy::default(),
                &|_| {},
                &AtomicBool::new(false),
                &mut |_, _, _| retries += 1
            )
            .is_err()
        );
        assert_eq!(retries, 0);
        let p = Flaky { failures: Mutex::new(vec![ErrorKind::Transient; 10]) };
        let policy = RetryPolicy { max_attempts: 3, ..RetryPolicy::default() };
        let mut retries = 0;
        assert!(
            complete_with_retries(&p, &req(), &policy, &|_| {}, &AtomicBool::new(false), &mut |_, _, _| retries += 1)
                .is_err()
        );
        assert_eq!(retries, 2);
    }

    // GRAFT-0137: a stalled stream is retried once, not max_attempts times.
    #[test]
    fn stalled_streams_are_retried_only_once() {
        struct Stalls;
        impl Provider for Stalls {
            fn id(&self) -> &str {
                "stalls"
            }
            fn complete(&self, _r: &CompletionRequest) -> Result<Completion, ProviderError> {
                Err(ProviderError::new("stalls", ErrorKind::Transient, format!("{STALLED}: no data for 180 s")))
            }
        }
        let mut retries = 0;
        let r = complete_with_retries(
            &Stalls,
            &req(),
            &RetryPolicy::default(),
            &|_| {},
            &AtomicBool::new(false),
            &mut |_, _, _| retries += 1,
        );
        assert!(r.is_err());
        assert_eq!(retries, 1);
    }

    #[test]
    fn waits_grow_and_respect_hints() {
        let p = RetryPolicy::default();
        assert!(p.wait(3, None) >= Duration::from_secs(4));
        assert_eq!(p.wait(1, Some(1500)), Duration::from_millis(1500));
        assert_eq!(p.wait(30, None), p.max_wait);
        assert_eq!(p.wait(1, Some(10_000_000)), p.max_wait);
    }

    // GRAFT-0156: a server wait longer than max_wait ends the retries at once.
    #[test]
    fn long_server_waits_are_reported_not_retried_early() {
        struct Limited;
        impl Provider for Limited {
            fn id(&self) -> &str {
                "limited"
            }
            fn complete(&self, _r: &CompletionRequest) -> Result<Completion, ProviderError> {
                let mut e = ProviderError::new("limited", ErrorKind::Transient, "HTTP 429: slow down");
                e.retry_after_ms = Some(300_000);
                Err(e)
            }
        }
        let mut retries = 0;
        let slept = Mutex::new(Duration::ZERO);
        let err = complete_with_retries(
            &Limited,
            &req(),
            &RetryPolicy::default(),
            &|d| *slept.lock().unwrap() += d,
            &AtomicBool::new(false),
            &mut |_, _, _| retries += 1,
        )
        .unwrap_err();
        assert_eq!(retries, 0);
        assert_eq!(*slept.lock().unwrap(), Duration::ZERO);
        assert!(err.message.contains("asked to wait 300 s"), "{}", err.message);
        // A short hint is still honoured.
        assert_eq!(RetryPolicy::default().wait(1, Some(5_000)), Duration::from_secs(5));
    }

    // SPEC-0006 AC300: Ctrl-C during a failing request ends the retries, and
    // Ctrl-C during a wait ends the wait within one poll slice.
    #[test]
    fn ctrl_c_stops_retries_and_cuts_the_wait_short() {
        struct Cancels<'a>(&'a AtomicBool, Mutex<u32>);
        impl Provider for Cancels<'_> {
            fn id(&self) -> &str {
                "cancels"
            }
            fn complete(&self, _r: &CompletionRequest) -> Result<Completion, ProviderError> {
                *self.1.lock().unwrap() += 1;
                self.0.store(true, Ordering::SeqCst);
                Err(ProviderError::new("cancels", ErrorKind::Transient, "overloaded"))
            }
        }
        let cancel = AtomicBool::new(false);
        let p = Cancels(&cancel, Mutex::new(0));
        let mut retries = 0;
        let err =
            complete_with_retries(&p, &req(), &RetryPolicy::default(), &|_| {}, &cancel, &mut |_, _, _| retries += 1)
                .unwrap_err();
        assert_eq!(*p.1.lock().unwrap(), 1);
        assert_eq!(retries, 0);
        assert!(err.message.contains("interrupted by the user"), "{}", err.message);

        // Ctrl-C arrives during the second slice of a 60 s wait.
        let cancel = AtomicBool::new(false);
        let slept = Mutex::new(Vec::new());
        let p = Flaky { failures: Mutex::new(vec![ErrorKind::Transient; 3]) };
        let policy = RetryPolicy { base: Duration::from_secs(60), ..RetryPolicy::default() };
        let err = complete_with_retries(
            &p,
            &req(),
            &policy,
            &|d| {
                let mut slept = slept.lock().unwrap();
                slept.push(d);
                if slept.len() == 2 {
                    cancel.store(true, Ordering::SeqCst);
                }
            },
            &cancel,
            &mut |_, _, _| {},
        )
        .unwrap_err();
        let slept = slept.into_inner().unwrap();
        assert_eq!(slept, vec![CANCEL_POLL, CANCEL_POLL]);
        assert!(err.message.contains("not retried"), "{}", err.message);
        assert_eq!(p.failures.lock().unwrap().len(), 2, "only the first attempt was made");
    }
}
