//! A fallback chain of models (GRAFT-0200, after Janus; SPEC-0001 AC109–AC118).
//!
//! `[provider] fallback = ["provider/model", …]` wraps the configured model and
//! the listed ones in one [`Provider`]. A request goes to the first model that
//! is not resting; when it fails with an error that another model may not have
//! (rate limit, overload, server error, quota, refused key), that model rests
//! for a time that depends on the cause and the same request goes to the next.
//! Errors are classified by their typed kind and HTTP status, never by message
//! text. Anything else (a client error, a context overflow, a refusal, which is
//! a completed answer) is returned as it is, with no second request.
//!
//! A provider call never runs a tool: tool calls are run by the loop after the
//! completion returns. So a turn that broke off midway may be sent to the next
//! model: nothing of it was executed or kept.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use oxgraft_seams::{Block, Completion, CompletionRequest, ErrorKind, Provider, ProviderError};

/// Why a model was rested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// HTTP 429, retryable.
    RateLimit,
    /// HTTP 503 or 529.
    Overloaded,
    /// Another HTTP 5xx.
    ServerError,
    /// A retryable error with no HTTP status: network, stalled or broken stream.
    Unavailable,
    /// Out of quota or credit (HTTP 402, or a 429 that waiting won't fix, GRAFT-0156).
    Quota,
    /// The key was refused (HTTP 401 or 403): every model behind it rests.
    Auth,
    /// A fallback model (not the configured one) failed with an error that is
    /// no reason to move, e.g. a client error: its window or limits are
    /// smaller, or it can't take this history. It can't take the request, so
    /// the request moves on (SPEC-0001 AC119). Never from [`Cause::of`].
    Rejected,
}

impl Cause {
    /// The `reason` of a `provider_fallback` event.
    pub fn name(self) -> &'static str {
        match self {
            Cause::RateLimit => "rate_limit",
            Cause::Overloaded => "overloaded",
            Cause::ServerError => "server_error",
            Cause::Unavailable => "unavailable",
            Cause::Quota => "quota",
            Cause::Auth => "auth",
            Cause::Rejected => "rejected",
        }
    }

    /// Classify a provider error by its kind and status (SPEC-0001 AC110).
    /// `None`: not a reason to try another model.
    pub fn of(err: &ProviderError) -> Option<Cause> {
        match (err.kind, err.status) {
            (ErrorKind::Transient, Some(429)) => Some(Cause::RateLimit),
            (ErrorKind::Transient, Some(503 | 529)) => Some(Cause::Overloaded),
            (ErrorKind::Transient, Some(500..=599)) => Some(Cause::ServerError),
            (ErrorKind::Transient, None) => Some(Cause::Unavailable),
            (ErrorKind::BadRequest, Some(402 | 429)) => Some(Cause::Quota),
            (ErrorKind::Auth, _) => Some(Cause::Auth),
            _ => None,
        }
    }

    /// How long the model rests, in milliseconds from `now_ms` (SPEC-0001 AC111).
    fn rest_ms(self, err: &ProviderError, now_ms: u64) -> u64 {
        let hint = err.retry_after_ms.map(|ms| ms.min(DAY_MS));
        match self {
            Cause::RateLimit | Cause::Overloaded => hint.unwrap_or(60_000),
            Cause::Unavailable => 60_000,
            Cause::ServerError => hint.unwrap_or(300_000),
            // Daily quotas reset at 00:00 UTC unless the server says otherwise.
            Cause::Quota => hint.unwrap_or(DAY_MS - now_ms % DAY_MS),
            Cause::Auth => 6 * 3_600_000,
            // Such errors tend to repeat for the same conversation.
            Cause::Rejected => 300_000,
        }
    }
}

const DAY_MS: u64 = 86_400_000;

/// Conversations whose serving fallback model is remembered at once.
const MAX_CONVERSATIONS: usize = 256;

/// A model switch, reported as a `provider_fallback` event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub from: String,
    pub to: String,
    pub reason: &'static str,
    pub rest_secs: u64,
}

/// One model of the chain.
pub struct Member {
    /// As the user wrote it, e.g. `anthropic/claude-opus-5-5`.
    pub label: String,
    /// The model name sent in requests.
    pub model: String,
    /// Models with the same key share credentials: a refused key rests them all.
    pub key: String,
    pub provider: Box<dyn Provider>,
}

impl std::fmt::Debug for Member {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Member").field("label", &self.label).field("key", &self.key).finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Chain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Chain").field("members", &self.members).finish_non_exhaustive()
    }
}

struct Rest {
    until_ms: u64,
    error: ProviderError,
    /// The server said how long (Retry-After).
    hinted: bool,
}

impl Rest {
    /// A rest the chain chose itself after an error worth retrying (a 5xx, a
    /// network error, a 429 or 529 with no Retry-After): when no model is
    /// awake, such a model is asked anyway, paced by the caller's retry
    /// backoff (SPEC-0001 AC121).
    fn soft(&self) -> bool {
        self.error.retryable() && !self.hinted
    }
}

type Clock = Box<dyn Fn() -> u64 + Send + Sync>;

/// The configured model followed by its fallbacks, as one provider.
pub struct Chain {
    members: Vec<Member>,
    rests: Mutex<Vec<Option<Rest>>>,
    /// The model that answered the latest request, per conversation (the
    /// request's session id), so a subagent never moves its parent's tool
    /// loop (SPEC-0001 AC124). Only fallback models are kept.
    served: Mutex<Recent<Option<String>, usize>>,
    /// Fallback models that rejected a conversation's request ([`Cause::Rejected`])
    /// and until when: such a rest holds for that conversation only, so a
    /// subagent's context overflow doesn't rest the model for its parent
    /// (SPEC-0001 AC126).
    rejected: Mutex<Recent<(Option<String>, usize), u64>>,
    notify: Arc<dyn Fn(&Notice) + Send + Sync>,
    clock: Clock,
    cancel: Option<Arc<AtomicBool>>,
}

impl Chain {
    /// `members[0]` is the configured model; `notify` hears of each switch.
    pub fn new(members: Vec<Member>, notify: Arc<dyn Fn(&Notice) + Send + Sync>) -> Self {
        let rests = Mutex::new(members.iter().map(|_| None).collect());
        Self {
            members,
            rests,
            served: Mutex::new(Recent::new(MAX_CONVERSATIONS)),
            rejected: Mutex::new(Recent::new(MAX_CONVERSATIONS)),
            notify,
            clock: Box::new(now_ms),
            cancel: None,
        }
    }

    /// Use another clock (unix milliseconds), for tests.
    pub fn with_clock(mut self, clock: impl Fn() -> u64 + Send + Sync + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    /// Never try another model once `cancel` is set (the user interrupted).
    pub fn with_cancel(mut self, cancel: Arc<AtomicBool>) -> Self {
        self.cancel = Some(cancel);
        self
    }

    /// Whether model `i` may be asked now for the conversation `session`;
    /// with `probe`, a soft rest doesn't count (see [`Rest::soft`]).
    fn awake(&self, i: usize, now: u64, images: bool, probe: bool, session: &Option<String>) -> bool {
        let rejected = self.rejected.lock().unwrap_or_else(|e| e.into_inner()).get(&(session.clone(), i)).copied();
        let rests = self.rests.lock().unwrap_or_else(|e| e.into_inner());
        let member = &self.members[i];
        rests[i].as_ref().is_none_or(|r| r.until_ms <= now || (probe && r.soft()))
            && rejected.is_none_or(|until| until <= now)
            && (!images || member.provider.accepts_images(&member.model))
    }

    /// The order to try the models in: list order, except that a request
    /// continuing a tool loop (its last message carries tool results) goes
    /// first to the model that answered the previous request, so models change
    /// at turn boundaries unless that one fails too (SPEC-0001 AC115).
    fn order(&self, request: &CompletionRequest) -> Vec<usize> {
        let continuing =
            request.messages.last().is_some_and(|m| m.content.iter().any(|b| matches!(b, Block::ToolResult { .. })));
        let served =
            self.served.lock().unwrap_or_else(|e| e.into_inner()).get(&request.session_id).copied().unwrap_or(0);
        let mut order: Vec<usize> = (0..self.members.len()).collect();
        if continuing && served != 0 {
            order.retain(|&i| i != served);
            order.insert(0, served);
        }
        order
    }

    fn run(
        &self,
        request: &CompletionRequest,
        call: &mut dyn FnMut(&dyn Provider, &CompletionRequest) -> Result<Completion, ProviderError>,
    ) -> Result<Completion, ProviderError> {
        let images = has_images(request);
        let order = self.order(request);
        // No model awake: the ones on a soft rest are asked anyway.
        let start = (self.clock)();
        let session = &request.session_id;
        let probe = !order.iter().any(|&i| self.awake(i, start, images, false, session));
        // The configured model's failure in this call, and the latest one.
        let mut head: Option<ProviderError> = None;
        let mut last: Option<ProviderError> = None;
        let mut at = 0;
        while at < order.len() {
            let i = order[at];
            let now = (self.clock)();
            if !self.awake(i, now, images, probe, session) {
                at += 1;
                continue;
            }
            let member = &self.members[i];
            let result = if i == 0 {
                call(member.provider.as_ref(), request)
            } else {
                call(member.provider.as_ref(), &self.for_member(request, i))
            };
            let err = match result {
                Ok(mut c) => {
                    let mut served = self.served.lock().unwrap_or_else(|e| e.into_inner());
                    if i == 0 {
                        served.remove(&request.session_id);
                    } else {
                        // Bounded: a long chat with many subagents forgets
                        // the conversation used longest ago, never all of
                        // them at once (a live tool loop would move back to
                        // the head mid-loop, SPEC-0001 AC127).
                        served.insert(request.session_id.clone(), i);
                    }
                    drop(served);
                    self.rests.lock().unwrap_or_else(|e| e.into_inner())[i] = None;
                    if i != 0 {
                        self.tag(&mut c, i);
                    }
                    return Ok(c);
                }
                Err(e) => e,
            };
            let cause = match Cause::of(&err) {
                Some(cause) => cause,
                // The configured model's own answer: what the user gets without
                // a chain (SPEC-0001 AC113).
                None if i == 0 => return Err(err),
                // A fallback model that can't take this request must not turn
                // an error worth waiting for into a fatal one (SPEC-0001 AC119).
                None => Cause::Rejected,
            };
            let now = (self.clock)();
            let rest_ms = cause.rest_ms(&err, now);
            if cause == Cause::Rejected {
                // This conversation's request, not the model (SPEC-0001 AC126).
                self.rejected.lock().unwrap_or_else(|e| e.into_inner()).insert((session.clone(), i), now + rest_ms);
            } else {
                let mut rests = self.rests.lock().unwrap_or_else(|e| e.into_inner());
                for (j, m) in self.members.iter().enumerate() {
                    if j == i || (cause == Cause::Auth && m.key == member.key) {
                        let hinted = err.retry_after_ms.is_some();
                        rests[j] = Some(Rest { until_ms: now + rest_ms, error: err.clone(), hinted });
                    }
                }
            }
            if self.cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(err);
            }
            match (at + 1..order.len()).find(|&k| self.awake(order[k], now, images, probe, session)) {
                Some(next) => {
                    (self.notify)(&Notice {
                        from: member.label.clone(),
                        to: self.members[order[next]].label.clone(),
                        reason: cause.name(),
                        rest_secs: rest_ms.div_ceil(1000),
                    });
                    at = next;
                }
                None => at = order.len(),
            }
            if i == 0 {
                head = Some(err.clone());
            }
            last = Some(err);
        }
        Err(self.all_resting(head, last))
    }

    /// The request as model `i` (not the first) gets it: its own model name,
    /// and only the provider-specific blocks it wrote (thinking is bound to the
    /// model that wrote it, as with `/model`, GRAFT-0083). The history itself
    /// is not changed.
    fn for_member(&self, request: &CompletionRequest, i: usize) -> CompletionRequest {
        let suffix = format!("@{}", self.members[i].label);
        let mut moved = request.clone();
        moved.model = self.members[i].model.clone();
        for message in &mut moved.messages {
            message.content.retain_mut(|b| match b {
                Block::Opaque { provider, .. } => match provider.strip_suffix(&suffix) {
                    Some(own) => {
                        *provider = own.to_string();
                        true
                    }
                    None => false,
                },
                _ => true,
            });
        }
        moved
    }

    /// Mark the provider-specific blocks model `i` wrote as its own, so they
    /// go back to it alone (the first model drops them as another provider's).
    fn tag(&self, completion: &mut Completion, i: usize) {
        for block in &mut completion.content {
            if let Block::Opaque { provider, .. } = block {
                *provider = format!("{provider}@{}", self.members[i].label);
            }
        }
    }

    /// No model could take the request (SPEC-0001 AC114, AC120, AC121). The
    /// error is one worth waiting for if any model rests on one: that of the
    /// model that wakes first. Its retry hint is only ever a server's: none
    /// while a model rests softly (the caller's backoff paces the next try,
    /// which asks that model again), else the time until the first model
    /// wakes. Otherwise the configured model's failure in this call, or the
    /// latest one, or that of the model that wakes first.
    fn all_resting(&self, head: Option<ProviderError>, last: Option<ProviderError>) -> ProviderError {
        let now = (self.clock)();
        let rests = self.rests.lock().unwrap_or_else(|e| e.into_inner());
        let resting = || rests.iter().flatten().filter(|r| r.until_ms > now);
        let retryable = resting().filter(|r| r.error.retryable()).min_by_key(|r| r.until_ms);
        let soonest = retryable.or_else(|| resting().min_by_key(|r| r.until_ms));
        let soft = resting().any(Rest::soft);
        let mut err = match (retryable, head.or(last), soonest) {
            (Some(r), _, _) => r.error.clone(),
            (None, Some(e), _) => e,
            (None, None, Some(r)) => r.error.clone(),
            (None, None, None) => {
                ProviderError::new("oxgraft", ErrorKind::Config, "no model in the fallback chain can take this request")
            }
        };
        if soft && err.retryable() {
            err.message = format!("{}; no model in the fallback chain could take the request", err.message);
            err.retry_after_ms = None;
        } else if let Some(r) = soonest {
            let wait = r.until_ms - now;
            err.message = format!(
                "{}; every model in the fallback chain is resting (the first wakes in {} s)",
                err.message,
                wait.div_ceil(1000)
            );
            if err.retryable() {
                err.retry_after_ms = Some(wait);
            }
        }
        err
    }
}

/// The chain answers as the configured model (SPEC-0001 AC125): its provider
/// id (fallback models' opaque blocks are told apart by their tag), and
/// whether it takes images (when it doesn't, the loop sends images as text or
/// refuses them, and a fallback model never sees one). The seam has no way to
/// say which model served a completion, so the loop counts usage, cost and
/// the context window as the configured model's.
impl Provider for Chain {
    fn id(&self) -> &str {
        self.members[0].provider.id()
    }

    fn accepts_images(&self, model: &str) -> bool {
        self.members[0].provider.accepts_images(model)
    }

    fn complete(&self, request: &CompletionRequest) -> Result<Completion, ProviderError> {
        self.run(request, &mut |p, r| p.complete(r))
    }

    fn stream(&self, request: &CompletionRequest, on_text: &mut dyn FnMut(&str)) -> Result<Completion, ProviderError> {
        self.run(request, &mut |p, r| p.stream(r, on_text))
    }
}

/// A map of at most `cap` entries that forgets the one used longest ago
/// when full (SPEC-0001 AC127).
struct Recent<K, V> {
    map: HashMap<K, (V, u64)>,
    tick: u64,
    cap: usize,
}

impl<K: std::hash::Hash + Eq + Clone, V> Recent<K, V> {
    fn new(cap: usize) -> Self {
        Self { map: HashMap::new(), tick: 0, cap }
    }

    /// The value of `key`, which counts as a use.
    fn get(&mut self, key: &K) -> Option<&V> {
        self.tick += 1;
        let tick = self.tick;
        self.map.get_mut(key).map(|(v, used)| {
            *used = tick;
            &*v
        })
    }

    fn insert(&mut self, key: K, value: V) {
        self.tick += 1;
        if !self.map.contains_key(&key)
            && self.map.len() >= self.cap
            && let Some(oldest) = self.map.iter().min_by_key(|(_, (_, used))| *used).map(|(k, _)| k.clone())
        {
            self.map.remove(&oldest);
        }
        self.map.insert(key, (value, self.tick));
    }

    fn remove(&mut self, key: &K) {
        self.map.remove(key);
    }
}

fn has_images(request: &CompletionRequest) -> bool {
    request.messages.iter().flat_map(|m| &m.content).any(|b| match b {
        Block::Image { .. } => true,
        Block::ToolResult { images, .. } => !images.is_empty(),
        _ => false,
    })
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{Mock, Script};
    use oxgraft_seams::{Message, StopReason};
    use std::sync::atomic::AtomicU64;

    fn mock(turns: serde_json::Value) -> Box<dyn Provider> {
        let script: Script = serde_json::from_value(serde_json::json!({ "turns": turns })).unwrap();
        Box::new(Mock::new(script))
    }

    fn member(label: &str, key: &str, turns: serde_json::Value) -> Member {
        Member { label: label.into(), model: format!("{label}-model"), key: key.into(), provider: mock(turns) }
    }

    fn req() -> CompletionRequest {
        CompletionRequest {
            model: "a-model".into(),
            system: String::new(),
            messages: vec![Message::user("hi")],
            tools: vec![],
            max_tokens: 100,
            session_id: None,
        }
    }

    type Log = Arc<Mutex<Vec<Notice>>>;

    fn chain(members: Vec<Member>) -> (Chain, Log, Arc<AtomicU64>) {
        let log: Log = Arc::default();
        let sink = log.clone();
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let time = clock.clone();
        let chain = Chain::new(members, Arc::new(move |n: &Notice| sink.lock().unwrap().push(n.clone())))
            .with_clock(move || time.load(Ordering::Relaxed));
        (chain, log, clock)
    }

    fn text(c: &Completion) -> String {
        c.content.iter().filter_map(|b| if let Block::Text { text } = b { Some(text.clone()) } else { None }).collect()
    }

    // GRAFT-0200, SPEC-0001 AC109, AC112: a rate limit moves the same request
    // to the next model at once, and the event names both and the rest.
    #[test]
    fn rate_limit_moves_to_the_next_model() {
        let (chain, log, _) = chain(vec![
            member("a", "ka", serde_json::json!([{"error": "rate_limit", "retry_after_ms": 30_000}])),
            member("b", "kb", serde_json::json!([{"text": "from b"}])),
        ]);
        let c = chain.complete(&req()).unwrap();
        assert_eq!(text(&c), "from b");
        assert_eq!(
            log.lock().unwrap().as_slice(),
            [Notice { from: "a".into(), to: "b".into(), reason: "rate_limit", rest_secs: 30 }]
        );
    }

    // GRAFT-0200, SPEC-0001 AC111: a resting model is not asked again before its
    // rest ends; then it is first again.
    #[test]
    fn a_resting_model_is_skipped_until_it_wakes() {
        let (chain, log, clock) = chain(vec![
            member("a", "ka", serde_json::json!([{"error": "overloaded"}, {"text": "a again"}])),
            member("b", "kb", serde_json::json!([{"text": "b1"}, {"text": "b2"}])),
        ]);
        assert_eq!(text(&chain.complete(&req()).unwrap()), "b1");
        assert_eq!(log.lock().unwrap()[0].rest_secs, 60, "overload rests 60 s without Retry-After");
        clock.fetch_add(59_000, Ordering::Relaxed);
        assert_eq!(text(&chain.complete(&req()).unwrap()), "b2", "a still rests");
        clock.fetch_add(1_000, Ordering::Relaxed);
        assert_eq!(text(&chain.complete(&req()).unwrap()), "a again");
        assert_eq!(log.lock().unwrap().len(), 1, "skipping a resting model is not a new switch");
    }

    // GRAFT-0200, SPEC-0001 AC111: rest times by cause.
    #[test]
    fn rests_depend_on_the_cause() {
        let now = 3 * DAY_MS + 3_600_000; // 01:00 UTC
        let mut e = ProviderError::new("p", ErrorKind::BadRequest, "x");
        e.status = Some(429);
        assert_eq!(Cause::of(&e), Some(Cause::Quota));
        assert_eq!(Cause::Quota.rest_ms(&e, now), 23 * 3_600_000, "until 00:00 UTC");
        e.retry_after_ms = Some(5_000);
        assert_eq!(Cause::Quota.rest_ms(&e, now), 5_000, "a known reset wins");
        e.retry_after_ms = Some(10 * DAY_MS);
        assert_eq!(Cause::RateLimit.rest_ms(&e, now), DAY_MS, "capped at a day");
        assert_eq!(Cause::Auth.rest_ms(&e, now), 6 * 3_600_000);
        assert_eq!(Cause::ServerError.rest_ms(&ProviderError::new("p", ErrorKind::Transient, "x"), now), 300_000);
    }

    // GRAFT-0200, SPEC-0001 AC110: typed kind and status decide, not the message.
    #[test]
    fn classification_uses_kind_and_status_only() {
        let err = |kind, status: Option<u16>, msg: &str| {
            let mut e = ProviderError::new("p", kind, msg);
            e.status = status;
            e
        };
        assert_eq!(Cause::of(&err(ErrorKind::Transient, Some(429), "")), Some(Cause::RateLimit));
        assert_eq!(Cause::of(&err(ErrorKind::Transient, Some(529), "")), Some(Cause::Overloaded));
        assert_eq!(Cause::of(&err(ErrorKind::Transient, Some(502), "")), Some(Cause::ServerError));
        assert_eq!(Cause::of(&err(ErrorKind::Transient, None, "stream stalled")), Some(Cause::Unavailable));
        assert_eq!(Cause::of(&err(ErrorKind::BadRequest, Some(402), "")), Some(Cause::Quota));
        assert_eq!(Cause::of(&err(ErrorKind::Auth, Some(401), "")), Some(Cause::Auth));
        // Never: a client 400 (even one that talks about rate limits), a context
        // overflow (400 or 413), a protocol error, a config error.
        assert_eq!(Cause::of(&err(ErrorKind::BadRequest, Some(400), "rate limit exceeded")), None);
        assert_eq!(Cause::of(&err(ErrorKind::BadRequest, Some(400), "prompt is too long")), None);
        assert_eq!(Cause::of(&err(ErrorKind::BadRequest, Some(413), "too large")), None);
        assert_eq!(Cause::of(&err(ErrorKind::BadRequest, None, "quota")), None);
        assert_eq!(Cause::of(&err(ErrorKind::Protocol, None, "")), None);
        assert_eq!(Cause::of(&err(ErrorKind::Config, None, "")), None);
        assert_eq!(Cause::of(&err(ErrorKind::Transient, Some(409), "")), None, "retried in place, not moved");
    }

    // GRAFT-0200, SPEC-0001 AC113: a refusal, a client error or a context
    // overflow ends the request on that model: no second request anywhere.
    #[test]
    fn refusals_and_client_errors_never_fall_back() {
        for first in [
            serde_json::json!({"text": "no", "stop": "refusal"}),
            serde_json::json!({"error": "bad_request"}),
            serde_json::json!({"error": "context_overflow"}),
        ] {
            let (chain, log, _) = chain(vec![
                member("a", "ka", serde_json::json!([first.clone()])),
                member("b", "kb", serde_json::json!([{"text": "should not be asked"}])),
            ]);
            match chain.complete(&req()) {
                Ok(c) => assert_eq!(c.stop, StopReason::Refusal),
                Err(e) => assert_ne!(e.kind, ErrorKind::Transient, "{e}"),
            }
            assert!(log.lock().unwrap().is_empty(), "{first}");
            // b still has its turn: it was never asked.
            assert_eq!(text(&chain.members[1].provider.complete(&req()).unwrap()), "should not be asked");
        }
    }

    // GRAFT-0200, SPEC-0001 AC111: a refused key rests every model behind it.
    #[test]
    fn a_refused_key_rests_every_model_behind_it() {
        let (chain, log, _) = chain(vec![
            member("a", "shared", serde_json::json!([{"error": "auth"}])),
            member("b", "shared", serde_json::json!([{"text": "should not be asked"}])),
            member("c", "other", serde_json::json!([{"text": "from c"}, {"text": "c again"}])),
        ]);
        assert_eq!(text(&chain.complete(&req()).unwrap()), "from c");
        assert_eq!(
            log.lock().unwrap().as_slice(),
            [Notice { from: "a".into(), to: "c".into(), reason: "auth", rest_secs: 6 * 3600 }]
        );
        assert_eq!(text(&chain.complete(&req()).unwrap()), "c again");
    }

    // GRAFT-0200, SPEC-0001 AC114: when every model rests, the error carries the
    // wait until the first wakes; a non-retryable one stays non-retryable.
    #[test]
    fn every_model_resting_reports_the_soonest_wake() {
        let (chain, log, _) = chain(vec![
            member("a", "ka", serde_json::json!([{"error": "rate_limit", "retry_after_ms": 20_000}])),
            member("b", "kb", serde_json::json!([{"error": "rate_limit", "retry_after_ms": 45_000}])),
        ]);
        let e = chain.complete(&req()).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Transient);
        assert_eq!(e.retry_after_ms, Some(20_000));
        assert!(e.message.contains("every model in the fallback chain is resting"), "{e}");
        assert_eq!(log.lock().unwrap().len(), 1, "no switch after the last model");
        let again = chain.complete(&req()).unwrap_err();
        assert_eq!(again.retry_after_ms, Some(20_000), "nothing asked while all rest");

        let (chain, _, _) = chain_of_quota();
        let e = chain.complete(&req()).unwrap_err();
        assert_eq!(e.kind, ErrorKind::BadRequest);
        assert_eq!(e.retry_after_ms, None);
    }

    fn chain_of_quota() -> (Chain, Log, Arc<AtomicU64>) {
        chain(vec![
            member("a", "ka", serde_json::json!([{"error": "quota"}])),
            member("b", "kb", serde_json::json!([{"error": "quota"}])),
        ])
    }

    // GRAFT-0200, SPEC-0001 AC115: an answer cut off midway is retried on the
    // next model; the request it gets names that model.
    #[test]
    fn a_cut_off_stream_moves_to_the_next_model() {
        let (chain, log, _) = chain(vec![
            member("a", "ka", serde_json::json!([{"text": "half an ans", "error": "transient"}])),
            member("b", "kb", serde_json::json!([{"text": "whole answer"}])),
        ]);
        let mut seen = Vec::new();
        let c = chain.stream(&req(), &mut |t| seen.push(t.to_string())).unwrap();
        assert_eq!(text(&c), "whole answer");
        assert_eq!(seen, ["half an ans", "whole answer"]);
        assert_eq!(log.lock().unwrap()[0].reason, "unavailable");
    }

    // GRAFT-0200, SPEC-0001 AC118: a fallback member gets its own model name; the first gets
    // the request unchanged.
    #[test]
    fn each_member_is_asked_for_its_own_model() {
        struct Echo;
        impl Provider for Echo {
            fn id(&self) -> &str {
                "echo"
            }
            fn complete(&self, r: &CompletionRequest) -> Result<Completion, ProviderError> {
                Ok(Completion {
                    content: vec![Block::text(r.model.clone())],
                    stop: StopReason::EndTurn,
                    usage: Default::default(),
                })
            }
        }
        let (chain, _, _) = chain(vec![
            member("a", "ka", serde_json::json!([{"error": "server_error"}])),
            Member { label: "b".into(), model: "b-model".into(), key: "kb".into(), provider: Box::new(Echo) },
        ]);
        assert_eq!(text(&chain.complete(&req()).unwrap()), "b-model");
        assert_eq!(chain.id(), "mock", "the chain answers as the configured provider");
    }

    // GRAFT-0200, SPEC-0001 AC115: in a tool loop the model that answered keeps
    // the turn; a new user message goes back to list order.
    #[test]
    fn models_change_at_turn_boundaries() {
        let (chain, _, clock) = chain(vec![
            member("a", "ka", serde_json::json!([{"error": "rate_limit"}, {"text": "a back"}])),
            member("b", "kb", serde_json::json!([{"text": "b1"}, {"text": "b2"}])),
        ]);
        assert_eq!(text(&chain.complete(&req()).unwrap()), "b1");
        clock.fetch_add(120_000, Ordering::Relaxed); // a is awake again
        let mut tool_loop = req();
        tool_loop.messages.push(Message::assistant(vec![Block::ToolUse {
            id: "t".into(),
            name: "read".into(),
            input: serde_json::json!({}),
        }]));
        tool_loop
            .messages
            .push(Message { role: oxgraft_seams::Role::User, content: vec![Block::tool_result("t", "x", false)] });
        assert_eq!(text(&chain.complete(&tool_loop).unwrap()), "b2", "b keeps the tool loop");
        assert_eq!(text(&chain.complete(&req()).unwrap()), "a back", "a new turn starts at the head");
    }

    // GRAFT-0200 review fix, SPEC-0001 AC124: the model that keeps a tool loop
    // is the one that answered that conversation, not a subagent's.
    #[test]
    fn a_subagent_does_not_move_the_parents_tool_loop() {
        let (chain, _, clock) = chain(vec![
            member(
                "a",
                "ka",
                serde_json::json!([{"error": "rate_limit"}, {"text": "a for the subagent"}, {"text": "a"}]),
            ),
            member("b", "kb", serde_json::json!([{"text": "b1"}, {"text": "b keeps the loop"}])),
        ]);
        let mut parent = req();
        parent.session_id = Some("parent".into());
        assert_eq!(text(&chain.complete(&parent).unwrap()), "b1");
        clock.fetch_add(120_000, Ordering::Relaxed);
        let mut sub = req();
        sub.session_id = Some("sub".into());
        assert_eq!(text(&chain.complete(&sub).unwrap()), "a for the subagent");
        parent
            .messages
            .push(Message { role: oxgraft_seams::Role::User, content: vec![Block::tool_result("t", "x", false)] });
        assert_eq!(text(&chain.complete(&parent).unwrap()), "b keeps the loop");
    }

    // GRAFT-0200, SPEC-0001 AC118: provider-specific blocks (thinking) go back only to the model
    // that wrote them, whatever their provider id.
    #[test]
    fn thinking_goes_back_only_to_the_model_that_wrote_it() {
        struct Thinker(&'static str);
        impl Provider for Thinker {
            fn id(&self) -> &str {
                "anthropic"
            }
            fn complete(&self, r: &CompletionRequest) -> Result<Completion, ProviderError> {
                let seen: Vec<String> = r
                    .messages
                    .iter()
                    .flat_map(|m| &m.content)
                    .filter_map(|b| match b {
                        Block::Opaque { provider, raw } => {
                            Some(format!("{provider}:{}", raw["by"].as_str().unwrap_or("")))
                        }
                        _ => None,
                    })
                    .collect();
                Ok(Completion {
                    content: vec![
                        Block::Opaque { provider: "anthropic".into(), raw: serde_json::json!({"by": self.0}) },
                        Block::text(seen.join(",")),
                    ],
                    stop: StopReason::EndTurn,
                    usage: Default::default(),
                })
            }
        }
        let (chain, _, _) = chain(vec![
            Member { label: "a".into(), model: "a".into(), key: "k".into(), provider: Box::new(Thinker("a")) },
            Member { label: "b".into(), model: "b".into(), key: "k".into(), provider: Box::new(Thinker("b")) },
        ]);
        let mut r = req();
        r.messages.push(Message::assistant(vec![Block::Opaque {
            provider: "anthropic".into(),
            raw: serde_json::json!({"by": "a"}),
        }]));
        // b's own earlier thinking, as the chain tagged it.
        let from_b = chain.tag_for_test(1);
        r.messages.push(Message::assistant(vec![from_b]));
        r.messages.push(Message::user("go on"));
        let to_b = chain.for_member(&r, 1);
        let opaque: Vec<&Block> =
            to_b.messages.iter().flat_map(|m| &m.content).filter(|b| matches!(b, Block::Opaque { .. })).collect();
        assert_eq!(opaque, [&Block::Opaque { provider: "anthropic".into(), raw: serde_json::json!({"by": "b"}) }]);
        assert_eq!(r.messages[1].content.len(), 1, "the history is not changed");
        // What b answers is tagged as b's, so the first model drops it.
        let mut c = Thinker("b").complete(&req()).unwrap();
        chain.tag(&mut c, 1);
        assert!(matches!(&c.content[0], Block::Opaque { provider, .. } if provider == "anthropic@b"));
    }

    impl Chain {
        fn tag_for_test(&self, i: usize) -> Block {
            let mut c = Completion {
                content: vec![Block::Opaque { provider: "anthropic".into(), raw: serde_json::json!({"by": "b"}) }],
                stop: StopReason::EndTurn,
                usage: Default::default(),
            };
            self.tag(&mut c, i);
            c.content.remove(0)
        }
    }

    // GRAFT-0200, SPEC-0001 AC118: a model that can't take the request's images is skipped.
    #[test]
    fn text_only_models_are_skipped_for_images() {
        let text_only: Script =
            serde_json::from_value(serde_json::json!({"images": false, "turns": [{"text": "no eyes"}]})).unwrap();
        let (chain, log, _) = chain(vec![
            member("a", "ka", serde_json::json!([{"error": "rate_limit"}])),
            Member { label: "b".into(), model: "b".into(), key: "kb".into(), provider: Box::new(Mock::new(text_only)) },
            member("c", "kc", serde_json::json!([{"text": "{images}"}])),
        ]);
        let mut r = req();
        r.messages[0].content.push(Block::Image { media_type: "image/png".into(), data: "AAAA".into() });
        assert_eq!(text(&chain.complete(&r).unwrap()), "image/png:3");
        assert_eq!(log.lock().unwrap()[0].to, "c");
    }

    // GRAFT-0200 review fix, SPEC-0001 AC119, AC120: a fallback model that
    // rejects the request (a client error, a refused key) never turns the
    // configured model's error worth waiting for into a fatal one.
    #[test]
    fn a_fallback_that_rejects_the_request_keeps_the_retryable_error() {
        for second in [serde_json::json!({"error": "bad_request"}), serde_json::json!({"error": "auth"})] {
            let (chain, log, _) = chain(vec![
                member("a", "ka", serde_json::json!([{"error": "rate_limit", "retry_after_ms": 2_000}])),
                member("b", "kb", serde_json::json!([second.clone()])),
            ]);
            let e = chain.complete(&req()).unwrap_err();
            assert_eq!(
                (e.kind, e.status, e.retry_after_ms),
                (ErrorKind::Transient, Some(429), Some(2_000)),
                "{second}"
            );
            assert_eq!(log.lock().unwrap().len(), 1, "{second}");
        }
        // With a third model, the request moves on past the one that rejected it.
        let (moved, log, _) = chain(vec![
            member("a", "ka", serde_json::json!([{"error": "rate_limit"}])),
            member("b", "kb", serde_json::json!([{"error": "context_overflow"}])),
            member("c", "kc", serde_json::json!([{"text": "from c"}])),
        ]);
        assert_eq!(text(&moved.complete(&req()).unwrap()), "from c");
        let log = log.lock().unwrap();
        assert_eq!((log[1].from.as_str(), log[1].to.as_str(), log[1].reason), ("b", "c", "rejected"));
        assert_eq!(log[1].rest_secs, 300);
        // The configured model's own client error still ends the request (AC113).
        let (own, _, _) = chain(vec![
            member("a", "ka", serde_json::json!([{"error": "bad_request"}])),
            member("b", "kb", serde_json::json!([{"text": "should not be asked"}])),
        ]);
        assert_eq!(own.complete(&req()).unwrap_err().kind, ErrorKind::BadRequest);
    }

    // GRAFT-0200 review fix, SPEC-0001 AC119: in a tool loop on a fallback
    // model, that model's client error goes back to the configured model,
    // whose answer is the one the user would get without a chain.
    #[test]
    fn a_rejected_tool_loop_goes_back_to_the_configured_model() {
        let (chain, _, clock) = chain(vec![
            member("a", "ka", serde_json::json!([{"error": "rate_limit"}, {"text": "a again"}])),
            member("b", "kb", serde_json::json!([{"text": "b1"}, {"error": "bad_request"}])),
        ]);
        assert_eq!(text(&chain.complete(&req()).unwrap()), "b1");
        clock.fetch_add(120_000, Ordering::Relaxed);
        let mut tool_loop = req();
        tool_loop
            .messages
            .push(Message { role: oxgraft_seams::Role::User, content: vec![Block::tool_result("t", "x", false)] });
        assert_eq!(text(&chain.complete(&tool_loop).unwrap()), "a again");
    }

    // GRAFT-0200 review fix, SPEC-0001 AC121: a rest the chain chose itself (a
    // 5xx or network error with no Retry-After) is not a server's hint: the
    // caller's own backoff paces the retry, which asks such a model again.
    #[test]
    fn rests_without_a_server_hint_leave_retries_to_the_caller() {
        for error in ["server_error", "transient", "overloaded"] {
            let (chain, _, _) = chain(vec![
                member("a", "ka", serde_json::json!([{"error": error}, {"text": "a back"}])),
                member("b", "kb", serde_json::json!([{"error": error}, {"text": "should not be asked"}])),
            ]);
            let e = chain.complete(&req()).unwrap_err();
            assert_eq!((e.kind, e.retry_after_ms), (ErrorKind::Transient, None), "{error}: {e}");
            assert!(!e.message.contains("wakes"), "{e}");
            assert_eq!(text(&chain.complete(&req()).unwrap()), "a back", "{error}: asked again on the retry");
        }
        // A server's hint is kept, and nobody is asked before it ends.
        let (chain, _, clock) = chain(vec![
            member("a", "ka", serde_json::json!([{"error": "server_error", "retry_after_ms": 5_000}, {"text": "a"}])),
            member("b", "kb", serde_json::json!([{"error": "transient"}, {"text": "b back"}])),
        ]);
        assert_eq!(chain.complete(&req()).unwrap_err().retry_after_ms, None, "b may be asked again at once");
        assert_eq!(text(&chain.complete(&req()).unwrap()), "b back", "a's hint holds");
        clock.fetch_add(5_000, Ordering::Relaxed);
        assert_eq!(text(&chain.complete(&req()).unwrap()), "a");
    }

    // GRAFT-0200, SPEC-0001 AC113: after the user interrupted, no other model is asked.
    #[test]
    fn no_fallback_after_an_interrupt() {
        let cancel = Arc::new(AtomicBool::new(true));
        let (chain, log, _) = chain(vec![
            member("a", "ka", serde_json::json!([{"error": "rate_limit"}])),
            member("b", "kb", serde_json::json!([{"text": "should not be asked"}])),
        ]);
        let chain = chain.with_cancel(cancel);
        assert_eq!(chain.complete(&req()).unwrap_err().status, Some(429));
        assert!(log.lock().unwrap().is_empty());
    }

    // Review fix 448, SPEC-0001 AC126: a fallback model that rejected one
    // conversation's request (a subagent's context overflow) rests for that
    // conversation only, not for its parent.
    #[test]
    fn a_rejection_rests_the_model_for_that_conversation_only() {
        let (chain, _, _) = chain(vec![
            member("a", "ka", serde_json::json!([{"error": "rate_limit", "retry_after_ms": 600_000}])),
            member("b", "kb", serde_json::json!([{"error": "context_overflow"}, {"text": "b for the parent"}])),
            member("c", "kc", serde_json::json!([{"text": "c for the subagent"}, {"text": "c again"}])),
        ]);
        let mut sub = req();
        sub.session_id = Some("sub".into());
        assert_eq!(text(&chain.complete(&sub).unwrap()), "c for the subagent");
        let mut parent = req();
        parent.session_id = Some("parent".into());
        assert_eq!(text(&chain.complete(&parent).unwrap()), "b for the parent");
        // The subagent still skips the model that rejected it.
        assert_eq!(text(&chain.complete(&sub).unwrap()), "c again");
    }

    // Review fix 448, SPEC-0001 AC127: past 256 conversations the one used
    // longest ago is forgotten, never a live tool loop's model.
    #[test]
    fn a_live_tool_loop_keeps_its_model_past_the_bound() {
        let others = MAX_CONVERSATIONS;
        let b_turns: Vec<serde_json::Value> =
            (0..others + 3).map(|i| serde_json::json!({"text": format!("b{i}")})).collect();
        let (chain, _, clock) = chain(vec![
            member("a", "ka", serde_json::json!([{"error": "rate_limit", "retry_after_ms": 1_000}, {"text": "a"}])),
            member("b", "kb", serde_json::Value::Array(b_turns)),
        ]);
        let mut parent = req();
        parent.session_id = Some("parent".into());
        assert_eq!(text(&chain.complete(&parent).unwrap()), "b0");
        parent
            .messages
            .push(Message { role: oxgraft_seams::Role::User, content: vec![Block::tool_result("t", "x", false)] });
        for n in 0..others {
            if n == others / 2 {
                // The parent's tool loop goes on meanwhile.
                assert!(text(&chain.complete(&parent).unwrap()).starts_with('b'));
            }
            let mut sub = req();
            sub.session_id = Some(format!("sub{n}"));
            assert!(text(&chain.complete(&sub).unwrap()).starts_with('b'));
        }
        clock.fetch_add(2_000, Ordering::Relaxed);
        assert!(text(&chain.complete(&parent).unwrap()).starts_with('b'), "the loop stays on b");
    }
}
