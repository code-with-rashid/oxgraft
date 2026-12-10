//! Sandbox network egress through an allowlist proxy (GRAFT-0174, ADR 0013).
//! Clean-room after Claude Code's sandbox docs: sandboxed commands get no
//! network except HTTP(S) through a proxy the harness runs, which lets through
//! only the hosts listed in `sandbox_network` (empty by default).
//!
//! The proxy runs in the Oxgraft process. It accepts `CONNECT host:port` (for
//! HTTPS and other TLS) and plain-HTTP requests with an absolute URI, checks the
//! host against the allowlist, refuses IP literals, resolves the name itself and
//! refuses loopback, link-local and cloud-metadata addresses (the `web_fetch`
//! guards), then connects. Anything else gets a `403` whose body names the host
//! and the config key.
//!
//! Each sandboxed command has its own way in, so a refusal is reported to the
//! command that caused it (review fix C6 of iterations 265-281). Linux: the
//! sandbox keeps `--unshare-net`, and the command runs under a small forwarder
//! (the `oxgraft` binary in its hidden [`FORWARD_ARG`] mode) that listens on
//! `127.0.0.1` inside the sandbox's own network namespace and hands each
//! accepted connection to the proxy over a socket pair it got as stdin
//! (`SCM_RIGHTS`). The forwarder opens no unix socket, so the sandbox's seccomp
//! filter, which refuses them (`sandbox::seccomp_program`), applies to it too,
//! and there is no socket file to clean up. macOS: the proxy listens on a
//! loopback port for the command, and the Seatbelt profile allows outbound
//! connections to that port only.
//!
//! Everything fails closed: when the proxy or the forwarder can't be set up,
//! the command is refused, never run with the host's network.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The config key holding the allowlist (named in refusals).
pub const CONFIG_KEY: &str = "sandbox_network";

/// The hidden `oxgraft` argument that runs the in-sandbox forwarder:
/// `oxgraft __sandbox-net-forward -- <program> [args…]`, with the proxy channel
/// as stdin.
pub const FORWARD_ARG: &str = "__sandbox-net-forward";

const HEAD_LIMIT: usize = 16 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// How much one proxy takes on (review fix C3 of iterations 265-281): it runs
/// in the Oxgraft process, so a sandboxed command must not be able to use up
/// its threads or memory.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// Connections served at once; more get `503`.
    connections: usize,
    /// The whole request head must arrive within this (not per read: one byte
    /// every 29 s kept a connection open before).
    head: Duration,
    /// A relay with no bytes either way for this long is closed.
    idle: Duration,
    /// How often a blocked relay checks for that.
    poll: Duration,
}

const LIMITS: Limits = Limits {
    connections: 64,
    head: Duration::from_secs(30),
    idle: Duration::from_secs(300),
    poll: Duration::from_secs(15),
};

/// Host names `web_fetch` also refuses: cloud metadata services.
fn is_metadata_name(name: &str) -> bool {
    matches!(name, "metadata.google.internal" | "metadata" | "instance-data")
}

/// The port `CONNECT` tunnels may reach on a listed host without naming it.
const TLS_PORT: u16 = 443;

/// Check one `sandbox_network` entry and return it normalized (lowercase, no
/// trailing dot). An entry is a host name (`crates.io`) or `*.` and a host name
/// (`*.npmjs.org`, any subdomain but not the name itself), optionally with a
/// port (`registry.corp:8443`) that `CONNECT` tunnels may also reach (review
/// fix C3 of iterations 282-296: otherwise only 443). No URLs, IP addresses,
/// other wildcards, `localhost` or metadata hosts.
pub fn normalize_entry(entry: &str) -> Result<String, String> {
    let e = entry.trim().to_ascii_lowercase();
    let bad = |why: &str| Err(format!("invalid `{CONFIG_KEY}` entry {entry:?}: {why}"));
    let (e, port) = match e.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') && !h.starts_with('[') && p.chars().all(|c| c.is_ascii_digit()) => {
            match p.parse::<u16>() {
                Ok(n) if n > 0 => (h.trim_end_matches('.').to_string(), Some(n)),
                _ => return bad("the port must be a number from 1 to 65535"),
            }
        }
        _ => (e.trim_end_matches('.').to_string(), None),
    };
    let name = e.strip_prefix("*.").unwrap_or(&e);
    if name.is_empty() {
        return bad("empty host name");
    }
    if !name.is_ascii() {
        // Review fix 293: the proxy compares the ASCII form clients send.
        return bad("write internationalized names in their punycode form (`xn--…`)");
    }
    if name.contains('/') {
        return bad("give a host name, not a URL");
    }
    if name.starts_with('[') || name.parse::<IpAddr>().is_ok() {
        return bad("IP addresses can't be allowed; list host names");
    }
    if name.contains(':') {
        return bad("give a host name, optionally with one `:port`");
    }
    if name.contains('*') {
        return bad("`*` is only allowed as a leading `*.`");
    }
    if name.rsplit('.').next().is_some_and(|l| l.chars().all(|c| c.is_ascii_digit())) {
        return bad("IP addresses can't be allowed; list host names");
    }
    let label_ok = |l: &str| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    if !name.split('.').all(label_ok) {
        return bad("not a host name");
    }
    if is_metadata_name(name) {
        return bad("cloud metadata endpoints can't be allowed");
    }
    if name == "localhost" || name.ends_with(".localhost") {
        return bad("the host's own services can't be allowed");
    }
    Ok(match port {
        Some(p) => format!("{e}:{p}"),
        None => e,
    })
}

/// An entry's host pattern and its port, if it names one.
fn split_entry(entry: &str) -> (&str, Option<u16>) {
    match entry.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().ok()),
        None => (entry, None),
    }
}

/// The hosts sandboxed commands may reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Allowlist {
    entries: Vec<String>,
}

impl Allowlist {
    pub fn new(entries: &[String]) -> Result<Self, String> {
        let mut out: Vec<String> = Vec::new();
        for e in entries {
            let e = normalize_entry(e)?;
            if !out.contains(&e) {
                out.push(e);
            }
        }
        if out.is_empty() {
            return Err(format!("`{CONFIG_KEY}` is empty"));
        }
        Ok(Self { entries: out })
    }

    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    /// Exact names match themselves; `*.example.com` matches any name ending in
    /// `.example.com` (not `example.com` itself, nor `badexample.com`). An
    /// entry's port doesn't matter here: plain HTTP goes to a listed host on any
    /// port, one request per connection.
    pub fn allows(&self, host: &str) -> bool {
        self.matching(host).next().is_some()
    }

    /// Whether a `CONNECT` tunnel may go to `host` at `port`: 443 on any listed
    /// host, another port only where an entry for the host names it (review fix
    /// C3 of iterations 282-296). A tunnel carries whatever the client sends,
    /// so one to a plain-HTTP port could carry requests naming other hosts
    /// served there.
    pub fn tunnels(&self, host: &str, port: u16) -> bool {
        self.matching(host).any(|p| port == TLS_PORT || p == Some(port))
    }

    /// The ports (`None`: none named) of the entries matching `host`.
    fn matching<'a>(&'a self, host: &str) -> impl Iterator<Item = Option<u16>> + 'a {
        let h = host.trim_end_matches('.').to_ascii_lowercase();
        self.entries.iter().filter_map(move |e| {
            let (pattern, port) = split_entry(e);
            let hit = match pattern.strip_prefix("*.") {
                Some(suffix) => h.ends_with(&format!(".{suffix}")),
                None => pattern == h,
            };
            hit.then_some(port)
        })
    }
}

/// The IPv4 address an IPv6 address stands for where the host or a router
/// translates it: IPv4-mapped and -compatible (`::a.b.c.d`), NAT64
/// (`64:ff9b::/96`) and 6to4 (`2002::/16`) (review fix 293).
pub(crate) fn embedded_v4(v6: Ipv6Addr) -> Option<Ipv4Addr> {
    let o = v6.octets();
    let s = v6.segments();
    if let Some(v4) = v6.to_ipv4_mapped() {
        return Some(v4);
    }
    if s[..6] == [0; 6] || s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        return Some(Ipv4Addr::new(o[12], o[13], o[14], o[15]));
    }
    if s[0] == 0x2002 {
        return Some(Ipv4Addr::new(o[2], o[3], o[4], o[5]));
    }
    None
}

fn blocked_v4(v4: Ipv4Addr, allow_loopback: bool) -> bool {
    (v4.is_loopback() && !allow_loopback)
        || crate::web::blocked_ip(IpAddr::V4(v4))
        || v4.is_multicast()
        || v4.is_broadcast()
}

/// Addresses the proxy never connects to: what `web_fetch` blocks (link-local,
/// unspecified, metadata) plus loopback and multicast, which from the host
/// would reach the host's own services rather than the internet, also when
/// embedded in an IPv6 address ([`embedded_v4`]). Private ranges (RFC 1918,
/// ULA, CGNAT) are reachable: a listed name may be a corporate registry.
fn blocked_for_sandbox(ip: IpAddr, allow_loopback: bool) -> bool {
    match ip {
        IpAddr::V4(v4) => blocked_v4(v4, allow_loopback),
        IpAddr::V6(v6) => {
            // The local-use NAT64 prefix (RFC 8215) puts the IPv4 address at
            // bits that depend on its prefix length: refused as a whole.
            v6.segments()[..3] == [0x64, 0xff9b, 1]
                || (v6.is_loopback() && !allow_loopback)
                || crate::web::blocked_ip(ip)
                || v6.is_multicast()
                || embedded_v4(v6).is_some_and(|v4| blocked_v4(v4, allow_loopback))
        }
    }
}

/// A byte stream the proxy relays (TCP, or a unix socket on Linux).
trait Conn: Read + Write + Send {
    fn dup(&self) -> io::Result<Box<dyn Conn>>;
    fn shut(&self, how: Shutdown);
    fn timeouts(&self, read: Option<Duration>, write: Option<Duration>);
}

impl Conn for TcpStream {
    fn dup(&self) -> io::Result<Box<dyn Conn>> {
        Ok(Box::new(self.try_clone()?))
    }
    fn shut(&self, how: Shutdown) {
        let _ = self.shutdown(how);
    }
    fn timeouts(&self, read: Option<Duration>, write: Option<Duration>) {
        let _ = self.set_read_timeout(read.filter(|d| !d.is_zero()));
        let _ = self.set_write_timeout(write.filter(|d| !d.is_zero()));
    }
}

/// When a relay last moved a byte, either way.
struct Activity {
    epoch: Instant,
    last_ms: AtomicU64,
    idle: Duration,
}

impl Activity {
    fn new(idle: Duration) -> Self {
        Self { epoch: Instant::now(), last_ms: AtomicU64::new(0), idle }
    }
    fn now_ms(&self) -> u64 {
        u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
    fn touch(&self) {
        self.last_ms.store(self.now_ms(), Ordering::Relaxed);
    }
    fn expired(&self) -> bool {
        let idle = u64::try_from(self.idle.as_millis()).unwrap_or(u64::MAX);
        self.now_ms().saturating_sub(self.last_ms.load(Ordering::Relaxed)) >= idle
    }
}

/// Copy `from` into `to` until end of file, an error, `limit` bytes, or no
/// bytes either way for the idle time (review fix C3).
fn copy_idle(from: &mut dyn Conn, to: &mut dyn Conn, act: &Activity, limit: Option<u64>) {
    let mut buf = [0u8; 16 * 1024];
    let mut left = limit;
    loop {
        let want = left.map_or(buf.len(), |l| usize::try_from(l).unwrap_or(usize::MAX).min(buf.len()));
        if want == 0 {
            return;
        }
        match from.read(&mut buf[..want]) {
            Ok(0) => return,
            Ok(n) => {
                if to.write_all(&buf[..n]).is_err() {
                    return;
                }
                act.touch();
                if let Some(l) = &mut left {
                    *l = l.saturating_sub(n as u64);
                }
            }
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                if act.expired() {
                    return;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

/// Copy both ways until either side is done or the relay is idle, then close both.
fn pipe(a: Box<dyn Conn>, b: Box<dyn Conn>, limits: Limits) {
    let act = Arc::new(Activity::new(limits.idle));
    a.timeouts(Some(limits.poll), Some(limits.idle));
    b.timeouts(Some(limits.poll), Some(limits.idle));
    let (Ok(mut a_read), Ok(mut b_write)) = (a.dup(), b.dup()) else {
        a.shut(Shutdown::Both);
        b.shut(Shutdown::Both);
        return;
    };
    let up_act = act.clone();
    let up = std::thread::Builder::new().name("oxgraft-proxy-relay".into()).spawn(move || {
        copy_idle(&mut *a_read, &mut *b_write, &up_act, None);
        b_write.shut(Shutdown::Write);
    });
    let (mut b_read, mut a_write) = (b, a);
    if up.is_ok() {
        copy_idle(&mut *b_read, &mut *a_write, &act, None);
    }
    a_write.shut(Shutdown::Both);
    b_read.shut(Shutdown::Both);
    if let Ok(up) = up {
        let _ = up.join();
    }
}

/// Read a request head (through the blank line) within `within` in all;
/// returns it and any bytes after it.
fn read_head(c: &mut dyn Conn, within: Duration) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let end = Instant::now() + within;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        c.timeouts(Some(left), Some(within));
        let n = c.read(&mut chunk)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let from = buf.len().saturating_sub(3);
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf[from..].windows(4).position(|w| w == b"\r\n\r\n") {
            let end = from + i + 4;
            let rest = buf.split_off(end);
            return Ok((buf, rest));
        }
        if buf.len() > HEAD_LIMIT {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "request head too large"));
        }
    }
}

/// Refuse a request head that a server could read differently from the proxy
/// (review fix C3 of iterations 282-296): lines end in CRLF only (a bare LF
/// is a line end to many servers, so it could carry a second request past
/// the `Connection: close` the proxy adds), no other control characters
/// (tabs only inside header values), no folded header lines, and every
/// header line is `name: value` with a token for a name.
fn check_head(head: &str) -> Result<(), Refusal> {
    let mut lines = head.split("\r\n");
    let request = lines.next().unwrap_or_default();
    let control = |l: &str, tab_ok: bool| l.chars().any(|c| c.is_ascii_control() && !(tab_ok && c == '\t'));
    if control(request, false) {
        return Err(Refusal::new(400, "control characters (bare CR or LF, tabs) in the request line"));
    }
    let tchar = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c);
    for line in lines.filter(|l| !l.is_empty()) {
        if control(line, true) {
            return Err(Refusal::new(400, "control characters (a bare CR or LF) in a header line"));
        }
        if line.starts_with([' ', '\t']) {
            return Err(Refusal::new(400, "folded header lines are not accepted"));
        }
        match line.split_once(':') {
            Some((name, _)) if !name.is_empty() && name.chars().all(tchar) => {}
            _ => return Err(Refusal::new(400, "malformed header line")),
        }
    }
    Ok(())
}

/// Why a request was not relayed.
#[derive(Debug)]
struct Refusal {
    status: u16,
    message: String,
    /// The host, when it was refused for not being on the allowlist.
    denied: Option<String>,
}

impl Refusal {
    fn new(status: u16, message: impl Into<String>) -> Self {
        Self { status, message: message.into(), denied: None }
    }

    fn response(&self) -> String {
        let reason = match self.status {
            400 => "Bad Request",
            403 => "Forbidden",
            501 => "Not Implemented",
            503 => "Service Unavailable",
            _ => "Bad Gateway",
        };
        let body = format!("oxgraft sandbox: {}\n", self.message);
        format!(
            "HTTP/1.1 {} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\
             Connection: close\r\nX-Oxgraft-Sandbox: refused\r\n\r\n{body}",
            self.status,
            body.len()
        )
    }

    /// Answer and close, without waiting long on a client that doesn't read.
    fn send(&self, mut client: Box<dyn Conn>) {
        client.timeouts(Some(Duration::from_secs(1)), Some(Duration::from_secs(1)));
        let _ = client.write_all(self.response().as_bytes());
        client.shut(Shutdown::Both);
    }
}

type Resolver = dyn Fn(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + Sync;

fn system_resolve(host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    Ok((host, port).to_socket_addrs()?.collect())
}

/// What the proxy does with a request.
enum Plan {
    /// `CONNECT`: a tunnel to the checked host.
    Tunnel(TcpStream),
    /// Plain HTTP: one request (`head` rewritten, then `body` bytes) and its answer.
    Http { upstream: TcpStream, head: Vec<u8>, body: u64 },
}

/// Where a background command's refused hosts go as they happen.
type Report = Box<dyn Fn(&str) + Send>;

/// The hosts the proxy refused one command, and where to report later ones.
#[derive(Default)]
struct Sink {
    hosts: Vec<String>,
    forward: Option<Report>,
}

impl Sink {
    fn record(&mut self, host: &str) {
        if let Some(f) = &self.forward {
            f(host);
        } else if !self.hosts.iter().any(|h| h == host) {
            self.hosts.push(host.to_string());
        }
    }
}

type SharedSink = Arc<Mutex<Sink>>;

fn lock(sink: &SharedSink) -> std::sync::MutexGuard<'_, Sink> {
    sink.lock().unwrap_or_else(|e| e.into_inner())
}

/// One sandboxed command's way to the proxy (review fix C6 of iterations
/// 265-281): the hosts refused through it are that command's.
pub struct Session {
    sink: SharedSink,
    /// A per-command loopback listener (macOS, tests), stopped on drop.
    tcp: Option<(SocketAddr, Arc<AtomicBool>)>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session").field("tcp", &self.tcp.as_ref().map(|t| t.0)).finish_non_exhaustive()
    }
}

impl Session {
    fn new(tcp: Option<(SocketAddr, Arc<AtomicBool>)>) -> Self {
        Self { sink: SharedSink::default(), tcp }
    }

    /// Hosts refused for not being on the allowlist since the last call.
    pub fn take_denied(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.sink).hosts)
    }

    /// Report refused hosts to `f` from now on (a background command), starting
    /// with those refused so far.
    pub fn forward_denied(&self, f: impl Fn(&str) + Send + 'static) {
        let mut s = lock(&self.sink);
        for h in std::mem::take(&mut s.hosts) {
            f(&h);
        }
        s.forward = Some(Box::new(f));
    }

    /// The loopback port of a per-command listener (macOS, tests).
    pub fn port(&self) -> Option<u16> {
        self.tcp.as_ref().map(|(a, _)| a.port())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some((addr, stop)) = &self.tcp {
            stop.store(true, Ordering::SeqCst);
            // Wake the accept loop so it sees the flag.
            let _ = TcpStream::connect_timeout(addr, Duration::from_secs(1));
        }
    }
}

/// A connection slot, given back when the connection ends.
struct Slot<'a>(&'a AtomicUsize);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// An egress proxy for one allowlist. It lives until the process exits.
pub struct Proxy {
    allow: Allowlist,
    resolver: Box<Resolver>,
    /// Only for tests with a fake upstream on 127.0.0.1.
    allow_loopback: bool,
    limits: Limits,
    active: AtomicUsize,
}

impl std::fmt::Debug for Proxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Proxy").field("allow", &self.allow).finish_non_exhaustive()
    }
}

impl Proxy {
    fn start(allow: Allowlist, resolver: Box<Resolver>, allow_loopback: bool, limits: Limits) -> Arc<Proxy> {
        Arc::new(Proxy { allow, resolver, allow_loopback, limits, active: AtomicUsize::new(0) })
    }

    pub fn allowlist(&self) -> &Allowlist {
        &self.allow
    }

    /// A loopback port for one command (macOS, tests); closed when the
    /// session is dropped.
    pub fn listen(self: &Arc<Self>) -> Result<Session, String> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("cannot listen on 127.0.0.1: {e}"))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let session = Session::new(Some((addr, stop.clone())));
        let (p, sink) = (self.clone(), session.sink.clone());
        std::thread::Builder::new()
            .name("oxgraft-proxy".into())
            .spawn(move || {
                for conn in listener.incoming() {
                    if stop.load(Ordering::SeqCst) {
                        return;
                    }
                    if let Ok(c) = conn {
                        p.admit(Box::new(c), &sink);
                    }
                }
            })
            .map_err(|e| format!("cannot start the proxy: {e}"))?;
        Ok(session)
    }

    /// A socket pair for one command (Linux): the returned end goes to the
    /// in-sandbox forwarder, which sends each connection it accepts through it.
    #[cfg(target_os = "linux")]
    fn channel(self: &Arc<Self>) -> Result<(Session, std::os::fd::OwnedFd), String> {
        let (ours, theirs) =
            std::os::unix::net::UnixStream::pair().map_err(|e| format!("cannot create the proxy channel: {e}"))?;
        let session = Session::new(None);
        let (p, sink) = (self.clone(), session.sink.clone());
        std::thread::Builder::new()
            .name("oxgraft-proxy-channel".into())
            .spawn(move || p.serve_channel(&ours, &sink))
            .map_err(|e| format!("cannot start the proxy: {e}"))?;
        Ok((session, theirs.into()))
    }

    /// Receive connections from a forwarder until it is gone.
    #[cfg(target_os = "linux")]
    fn serve_channel(self: &Arc<Self>, ctl: &std::os::unix::net::UnixStream, sink: &SharedSink) {
        use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SocketType, recvmsg};
        loop {
            let mut byte = [0u8; 1];
            let mut space = [std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
            let mut anc = RecvAncillaryBuffer::new(&mut space);
            let got = match recvmsg(ctl, &mut [io::IoSliceMut::new(&mut byte)], &mut anc, RecvFlags::CMSG_CLOEXEC) {
                Ok(r) => r,
                Err(rustix::io::Errno::INTR) => continue,
                Err(_) => return,
            };
            let mut fds = Vec::new();
            for m in anc.drain() {
                if let RecvAncillaryMessage::ScmRights(r) = m {
                    fds.extend(r);
                }
            }
            if got.bytes == 0 && fds.is_empty() {
                return;
            }
            for fd in fds {
                if rustix::net::sockopt::socket_type(&fd) == Ok(SocketType::STREAM) {
                    self.admit(Box::new(TcpStream::from(fd)), sink);
                }
            }
        }
    }

    /// Serve a connection on its own thread, within the connection limit; one
    /// over the limit gets `503`, and one whose thread can't start is closed
    /// (review fix C3: a failed spawn used to kill the proxy).
    fn admit(self: &Arc<Self>, client: Box<dyn Conn>, sink: &SharedSink) {
        if self.active.fetch_add(1, Ordering::SeqCst) >= self.limits.connections {
            self.active.fetch_sub(1, Ordering::SeqCst);
            Refusal::new(
                503,
                format!("too many connections through the sandbox proxy at once (at most {})", self.limits.connections),
            )
            .send(client);
            return;
        }
        let (p, sink) = (self.clone(), sink.clone());
        let spawned = std::thread::Builder::new().name("oxgraft-proxy-conn".into()).spawn(move || {
            let _slot = Slot(&p.active);
            p.handle(client, &sink);
        });
        if spawned.is_err() {
            // The closure, and with it the connection, is dropped (closed).
            self.active.fetch_sub(1, Ordering::SeqCst);
        }
    }

    fn handle(&self, mut client: Box<dyn Conn>, sink: &SharedSink) {
        let Ok((head, rest)) = read_head(&mut *client, self.limits.head) else {
            client.shut(Shutdown::Both);
            return;
        };
        match self.plan(&head) {
            Ok(Plan::Tunnel(upstream)) => {
                if client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").is_err() {
                    return;
                }
                let mut upstream = upstream;
                if !rest.is_empty() && upstream.write_all(&rest).is_err() {
                    client.shut(Shutdown::Both);
                    return;
                }
                pipe(client, Box::new(upstream), self.limits);
            }
            Ok(Plan::Http { upstream, head, body }) => self.relay_one(client, Box::new(upstream), &head, &rest, body),
            Err(r) => {
                if let Some(host) = &r.denied {
                    lock(sink).record(host);
                }
                r.send(client);
            }
        }
    }

    /// One plain-HTTP request and its answer, then the connection is closed
    /// (review fix C1 of iterations 265-281): nothing the client sends after
    /// the request's body is read, so a second request on the connection,
    /// with another `Host`, can't reach another site served at the same
    /// address. The body goes up on its own thread while the answer comes back
    /// (`Expect: 100-continue`).
    fn relay_one(&self, client: Box<dyn Conn>, mut upstream: Box<dyn Conn>, head: &[u8], rest: &[u8], body: u64) {
        let limits = self.limits;
        client.timeouts(Some(limits.poll), Some(limits.idle));
        upstream.timeouts(Some(limits.poll), Some(limits.idle));
        let first = &rest[..rest.len().min(usize::try_from(body).unwrap_or(usize::MAX))];
        if upstream.write_all(head).and_then(|_| upstream.write_all(first)).is_err() {
            client.shut(Shutdown::Both);
            upstream.shut(Shutdown::Both);
            return;
        }
        let left = body - first.len() as u64;
        let act = Arc::new(Activity::new(limits.idle));
        let mut up = None;
        if left > 0 {
            let (Ok(mut from), Ok(mut to)) = (client.dup(), upstream.dup()) else {
                client.shut(Shutdown::Both);
                upstream.shut(Shutdown::Both);
                return;
            };
            let act = act.clone();
            match std::thread::Builder::new()
                .name("oxgraft-proxy-body".into())
                .spawn(move || copy_idle(&mut *from, &mut *to, &act, Some(left)))
            {
                Ok(t) => up = Some(t),
                Err(_) => {
                    client.shut(Shutdown::Both);
                    upstream.shut(Shutdown::Both);
                    return;
                }
            }
        }
        let mut client = client;
        copy_idle(&mut *upstream, &mut *client, &act, None);
        client.shut(Shutdown::Both);
        upstream.shut(Shutdown::Both);
        if let Some(t) = up {
            let _ = t.join();
        }
    }

    /// Decide on a request head.
    fn plan(&self, head: &[u8]) -> Result<Plan, Refusal> {
        let head = std::str::from_utf8(head).map_err(|_| Refusal::new(400, "the request head is not valid UTF-8"))?;
        check_head(head)?;
        let mut lines = head.split("\r\n");
        let request = lines.next().unwrap_or_default();
        let parts: Vec<&str> = request.split(' ').collect();
        let [method, target, version] = parts[..] else {
            return Err(Refusal::new(400, "malformed request line"));
        };
        if !version.starts_with("HTTP/1.") {
            return Err(Refusal::new(400, "only HTTP/1.x proxy requests are supported"));
        }
        if method.eq_ignore_ascii_case("CONNECT") {
            let (host, port) = target
                .rsplit_once(':')
                .and_then(|(h, p)| Some((h, p.parse::<u16>().ok()?)))
                .ok_or_else(|| Refusal::new(400, format!("CONNECT needs host:port, got `{target}`")))?;
            let parsed = url::Host::parse(host).map_err(|_| Refusal::new(400, format!("invalid host `{host}`")))?;
            let host = self.check_host(parsed)?;
            if !self.allow.tunnels(&host, port) {
                return Err(Refusal {
                    status: 403,
                    message: format!(
                        "the sandbox proxy opens tunnels (CONNECT) to port {TLS_PORT} only: a tunnel to `{host}:{port}` \
                         could carry plain-HTTP requests for other sites served there. Use http:// URLs for plain \
                         HTTP, or list `{host}:{port}` in `{CONFIG_KEY}` to allow that port."
                    ),
                    denied: Some(format!("{host}:{port}")),
                });
            }
            return Ok(Plan::Tunnel(self.connect(&host, port)?));
        }
        let url = url::Url::parse(target).map_err(|_| {
            Refusal::new(400, "this is the sandbox's HTTP proxy: send absolute http:// URLs, or CONNECT for https")
        })?;
        if url.scheme() != "http" {
            return Err(Refusal::new(
                400,
                format!("only http:// URLs can be proxied directly (use CONNECT for {})", url.scheme()),
            ));
        }
        // Review fix 293: refused rather than dropped without a word.
        if !url.username().is_empty() || url.password().is_some() {
            return Err(Refusal::new(
                400,
                "the sandbox proxy doesn't forward credentials in the URL; send an Authorization header instead",
            ));
        }
        let parsed = url.host().map(|h| h.to_owned()).ok_or_else(|| Refusal::new(400, "no host in the URL"))?;
        let host = self.check_host(parsed)?;
        let port = url.port_or_known_default().unwrap_or(80);
        let path = raw_path(target);
        let authority = if port == 80 { host.clone() } else { format!("{host}:{port}") };
        let mut out = format!("{method} {path} {version}\r\nHost: {authority}\r\n");
        let mut body: Option<u64> = None;
        for line in lines.filter(|l| !l.is_empty()) {
            let (name, value) = line.split_once(':').unwrap_or((line, ""));
            let name = name.trim().to_ascii_lowercase();
            if name == "transfer-encoding" {
                return Err(Refusal::new(
                    501,
                    "the sandbox proxy doesn't relay chunked request bodies over plain http; use https",
                ));
            }
            if name == "content-length" {
                let v = value.trim_matches([' ', '\t']);
                let digits = !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit());
                let n = v
                    .parse::<u64>()
                    .ok()
                    .filter(|_| digits)
                    .ok_or_else(|| Refusal::new(400, "invalid Content-Length"))?;
                if body.is_some_and(|b| b != n) {
                    return Err(Refusal::new(400, "conflicting Content-Length headers"));
                }
                body = Some(n);
            }
            // The checked host is the one asked for; hop-by-hop and proxy headers stay here.
            if name == "host"
                || name.starts_with("proxy-")
                || matches!(name.as_str(), "connection" | "keep-alive" | "upgrade" | "te")
            {
                continue;
            }
            out.push_str(line);
            out.push_str("\r\n");
        }
        out.push_str("Connection: close\r\n\r\n");
        let upstream = self.connect(&host, port)?;
        Ok(Plan::Http { upstream, head: out.into_bytes(), body: body.unwrap_or(0) })
    }

    /// The normalized host name, if it may be reached.
    fn check_host(&self, host: url::Host<String>) -> Result<String, Refusal> {
        let name = match host {
            url::Host::Domain(d) => d.trim_end_matches('.').to_ascii_lowercase(),
            url::Host::Ipv4(ip) => {
                return Err(Refusal::new(
                    403,
                    format!(
                        "IP addresses ({ip}) can't be reached from the sandbox; use a host name listed in `{CONFIG_KEY}`"
                    ),
                ));
            }
            url::Host::Ipv6(ip) => {
                return Err(Refusal::new(
                    403,
                    format!(
                        "IP addresses ({ip}) can't be reached from the sandbox; use a host name listed in `{CONFIG_KEY}`"
                    ),
                ));
            }
        };
        if is_metadata_name(&name) {
            return Err(Refusal::new(403, format!("`{name}` is a cloud metadata endpoint and is always blocked")));
        }
        if !self.allow.allows(&name) {
            return Err(Refusal {
                status: 403,
                message: format!(
                    "network access to `{name}` is blocked: it is not in `{CONFIG_KEY}` (allowed: {}). Add it to \
                     `{CONFIG_KEY}` in your user config (or a trusted workspace's .oxgraft/config.toml) to allow it.",
                    self.allow.entries().join(", ")
                ),
                denied: Some(name),
            });
        }
        Ok(name)
    }

    fn connect(&self, host: &str, port: u16) -> Result<TcpStream, Refusal> {
        let all =
            (self.resolver)(host, port).map_err(|e| Refusal::new(502, format!("cannot resolve `{host}`: {e}")))?;
        let usable: Vec<SocketAddr> =
            all.iter().copied().filter(|a| !blocked_for_sandbox(a.ip(), self.allow_loopback)).collect();
        if usable.is_empty() {
            return Err(if all.is_empty() {
                Refusal::new(502, format!("`{host}` has no addresses"))
            } else {
                Refusal::new(
                    403,
                    format!("`{host}` resolves only to loopback, link-local or metadata addresses, which are blocked"),
                )
            });
        }
        let mut last = None;
        for addr in usable {
            match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
                Ok(s) => return Ok(s),
                Err(e) => last = Some(e),
            }
        }
        Err(Refusal::new(
            502,
            format!("cannot connect to `{host}:{port}`: {}", last.map(|e| e.to_string()).unwrap_or_default()),
        ))
    }
}

/// The request target's path and query exactly as the client sent them
/// (review fix 293: the `url` crate's form resolves `..` and re-encodes bytes).
fn raw_path(target: &str) -> String {
    let rest = target.split_once("://").map_or(target, |(_, r)| r);
    let rest = rest.split_once('#').map_or(rest, |(r, _)| r);
    match rest.find(['/', '?']) {
        Some(i) if rest[i..].starts_with('?') => format!("/{}", &rest[i..]),
        Some(i) => rest[i..].to_string(),
        None => "/".into(),
    }
}

/// Whether a variable is a proxy setting some tool prefers over `HTTPS_PROXY`
/// (review fix C2 of iterations 265-281): `npm_config_https_proxy`,
/// `npm_config_noproxy`, `YARN_HTTPS_PROXY`, `PIP_PROXY`, `CARGO_HTTP_PROXY`,
/// `GLOBAL_AGENT_HTTPS_PROXY`, `CLOUDSDK_PROXY_*`, `GIT_PROXY_COMMAND`… From
/// the host they point at the host's proxy, which inside the sandbox is
/// nothing (or lets hosts bypass Oxgraft's). `GOPROXY`/`GONOPROXY` name module
/// mirrors, not proxies, and stay.
fn is_proxy_var(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    if n == "goproxy" || n == "gonoproxy" {
        return false;
    }
    n.ends_with("_proxy")
        || n.ends_with("-proxy")
        || n.ends_with("noproxy")
        || n.starts_with("cloudsdk_proxy_")
        || n == "git_proxy_command"
}

/// Java's proxy system properties (`-Dhttps.proxyHost=…`).
fn is_java_proxy_flag(token: &str) -> bool {
    let t = token.to_ascii_lowercase();
    t.starts_with("-d")
        && ["proxyhost", "proxyport", "nonproxyhosts", "usesystemproxies", "proxyset"].iter().any(|k| t.contains(k))
}

const JAVA_OPTION_VARS: [&str; 3] = ["JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS", "JDK_JAVA_OPTIONS"];

/// How to change an inherited environment so every tool uses the proxy at
/// `127.0.0.1:port`: `(name, None)` removes, `(name, Some(v))` sets, in order.
/// Host proxy settings ([`is_proxy_var`]) go; `HTTP(S)_PROXY`, `ALL_PROXY`
/// (and lowercase), npm's and Yarn's settings point at the proxy; `NO_PROXY`
/// is emptied so nothing bypasses it. Java's proxy properties in
/// `JAVA_TOOL_OPTIONS` and the like are replaced with the proxy's.
pub fn proxy_env(
    port: u16,
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, Option<OsString>)> {
    let url = format!("http://127.0.0.1:{port}");
    let mut out: Vec<(OsString, Option<OsString>)> = Vec::new();
    for (k, v) in inherited {
        let name = k.to_string_lossy().to_string();
        if is_proxy_var(&name) {
            out.push((k, None));
        } else if JAVA_OPTION_VARS.contains(&name.as_str()) {
            let v = v.to_string_lossy();
            let all: Vec<&str> = v.split_whitespace().collect();
            let mut kept: Vec<String> = all.iter().filter(|t| !is_java_proxy_flag(t)).map(|t| t.to_string()).collect();
            if kept.len() != all.len() {
                kept.extend(
                    ["http", "https"]
                        .iter()
                        .flat_map(|s| [format!("-D{s}.proxyHost=127.0.0.1"), format!("-D{s}.proxyPort={port}")]),
                );
                kept.push("-Dhttp.nonProxyHosts=".into());
                out.push((k, Some(kept.join(" ").into())));
            }
        }
    }
    for k in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "npm_config_proxy",
        "npm_config_https_proxy",
        "YARN_HTTP_PROXY",
        "YARN_HTTPS_PROXY",
    ] {
        out.push((k.into(), Some(url.clone().into())));
    }
    for k in ["NO_PROXY", "no_proxy", "npm_config_noproxy"] {
        out.push((k.into(), Some(OsString::new())));
    }
    out
}

/// Apply [`proxy_env`] to `cmd`.
fn set_proxy_env(cmd: &mut Command, port: u16) {
    for (k, v) in proxy_env(port, std::env::vars_os()) {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
}

/// Proxies started for sandboxed commands, one per allowlist.
static SHARED: Mutex<Vec<Arc<Proxy>>> = Mutex::new(Vec::new());

/// The running proxy for `hosts`, started on first use.
pub(crate) fn shared(hosts: &[String]) -> Result<Arc<Proxy>, String> {
    let allow = Allowlist::new(hosts)?;
    let mut all = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = all.iter().find(|p| p.allow == allow) {
        return Ok(p.clone());
    }
    let p = Proxy::start(allow, Box::new(system_resolve), false, LIMITS);
    all.push(p.clone());
    Ok(p)
}

/// The binary that runs the in-sandbox forwarder (Linux), opened once when it
/// is registered. If the file at its path is replaced later (an upgrade during
/// a session), the sandbox gets a copy of the one opened instead (review fix
/// 292 of iterations 265-281): binding the path would fail, or run another
/// version.
pub struct Forwarder {
    path: PathBuf,
    file: Result<std::fs::File, String>,
}

impl std::fmt::Debug for Forwarder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Forwarder").field("path", &self.path).field("open", &self.file.is_ok()).finish()
    }
}

/// Where the sandbox gets the forwarder's copy (bubblewrap's own `/dev`).
#[cfg(target_os = "linux")]
const FORWARDER_COPY: &str = "/dev/.oxgraft-net-forward";

/// Stands for the number of the descriptor [`Route::pass`] in [`Route::args`].
#[cfg(target_os = "linux")]
pub(crate) const PASS_FD: &str = "\u{0}oxgraft-pass-fd";

impl Forwarder {
    /// Open `program`, which must understand [`FORWARD_ARG`].
    pub fn open(program: PathBuf) -> Self {
        let file = std::fs::File::open(&program).map_err(|e| e.to_string());
        Self { path: program, file }
    }

    /// The running `oxgraft` binary: on Linux opened through `/proc/self/exe`,
    /// which works even when the file was already replaced.
    pub fn current() -> Result<Self, String> {
        let path = std::env::current_exe().map_err(|e| e.to_string())?;
        let file =
            if cfg!(target_os = "linux") { std::fs::File::open("/proc/self/exe") } else { std::fs::File::open(&path) };
        Ok(Self { path, file: file.map_err(|e| e.to_string()) })
    }

    /// bubblewrap arguments that put the forwarder in the sandbox, the path to
    /// run it at there, and a descriptor bubblewrap copies it from, if any.
    #[cfg(target_os = "linux")]
    fn mount(&self, bwrap: &Path) -> Result<(Vec<String>, String, Option<std::os::fd::OwnedFd>), String> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::MetadataExt;
        let file = self.file.as_ref().map_err(|e| {
            format!(
                "the oxgraft binary ({}) can't be opened for the sandbox's network forwarder: {e}",
                self.path.display()
            )
        })?;
        let held = file.metadata().map_err(|e| format!("the sandbox's network forwarder: {e}"))?;
        let same = std::fs::metadata(&self.path).is_ok_and(|m| (m.dev(), m.ino()) == (held.dev(), held.ino()));
        if same {
            let p = self.path.to_string_lossy().to_string();
            return Ok((vec!["--ro-bind".into(), p.clone(), p.clone()], p, None));
        }
        // `--perms` needs bubblewrap 0.5 (review fix M3 of iterations
        // 282-296); without it `--file` makes a file that can't be run.
        let version = Command::new(bwrap).arg("--version").output().map_err(|e| e.to_string());
        perms_supported(version.map(|o| String::from_utf8_lossy(&o.stdout).to_string()), &self.path)?;
        // A fresh open file description: bubblewrap reads it from the start.
        let copy = std::fs::File::open(format!("/proc/self/fd/{}", file.as_raw_fd())).map_err(|e| {
            format!(
                "the oxgraft binary ({}) was replaced or removed during this session and the running one can't \
                 be read ({e}); restart oxgraft",
                self.path.display()
            )
        })?;
        let args = ["--perms", "0555", "--file", PASS_FD, FORWARDER_COPY].map(String::from).into();
        Ok((args, FORWARDER_COPY.into(), Some(copy.into())))
    }
}

/// Whether the bubblewrap whose `--version` printed `version` has `--perms`
/// (0.5 and later), which the forwarder's copy needs; else why not, as an
/// error naming the replaced binary `path` (fail closed).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn perms_supported(version: Result<String, String>, path: &Path) -> Result<(), String> {
    let why = |found: &str| {
        format!(
            "the oxgraft binary ({}) was replaced or removed during this session, and giving the sandbox a copy of \
             the running one needs bubblewrap 0.5 or later ({found}); restart oxgraft, or install a newer bubblewrap",
            path.display()
        )
    };
    let text = version.map_err(|e| why(&format!("`bwrap --version` failed: {e}")))?;
    let v = text.split_whitespace().nth(1).unwrap_or_default();
    let mut parts = v.split('.').map(|p| p.parse::<u32>());
    match (parts.next(), parts.next()) {
        (Some(Ok(major)), Some(Ok(minor))) if (major, minor) >= (0, 5) => Ok(()),
        (Some(Ok(_)), Some(Ok(_))) => Err(why(&format!("found {v}"))),
        _ => Err(why(&format!("unknown version {:?}", text.trim()))),
    }
}

/// The program that runs the in-sandbox forwarder (Linux).
static FORWARDER: OnceLock<Forwarder> = OnceLock::new();

/// Register the binary that understands [`FORWARD_ARG`]. Without one,
/// proxied sandbox commands are refused on Linux.
pub fn set_forwarder(program: PathBuf) {
    let _ = FORWARDER.set(Forwarder::open(program));
}

/// Register the running `oxgraft` binary as the forwarder (the CLI does).
pub fn set_current_forwarder() {
    if let Ok(f) = Forwarder::current() {
        let _ = FORWARDER.set(f);
    }
}

/// The registered forwarder, if any.
pub(crate) fn forwarder() -> Option<&'static Forwarder> {
    FORWARDER.get()
}

/// How a proxied command runs under bubblewrap (Linux).
#[cfg(target_os = "linux")]
pub(crate) struct Route {
    /// bubblewrap's arguments; [`PASS_FD`] stands for `pass`'s number.
    pub args: Vec<String>,
    /// A descriptor bubblewrap reads (the forwarder's copy), if any.
    pub pass: Option<std::os::fd::OwnedFd>,
    /// bubblewrap's stdin: the forwarder's channel to the proxy.
    pub control: std::process::Stdio,
    pub session: Session,
}

/// bubblewrap arguments for a proxied command: `args` from `bwrap_args` (with
/// `--unshare-net`), plus the forwarder mounted read-only after every other
/// mount and run in front of `sh -c`, with a channel to the proxy as stdin.
#[cfg(target_os = "linux")]
pub(crate) fn bwrap_route(
    args: Vec<String>,
    proxy: &Arc<Proxy>,
    forwarder: Option<&Forwarder>,
    bwrap: &Path,
) -> Result<Route, String> {
    let fwd = forwarder.ok_or(
        "no in-sandbox network forwarder is available (only the oxgraft binary provides one), so the command \
         was not run",
    )?;
    let n = args.len();
    if n < 4 || args[n - 4] != "--" || args[n - 3] != "sh" || !args.iter().any(|a| a == "--unshare-net") {
        return Err("unexpected bubblewrap arguments for a proxied command".into());
    }
    let (mount, exec, pass) = fwd.mount(bwrap)?;
    let (session, control) = proxy.channel()?;
    let mut out = args[..n - 4].to_vec();
    out.extend(mount);
    out.extend(["--".into(), exec, FORWARD_ARG.into(), "--".into()]);
    out.extend(args[n - 3..].iter().cloned());
    Ok(Route { args: out, pass, control: control.into(), session })
}

/// The Seatbelt rule letting a command reach its own proxy port, and nothing
/// else on the network; sets the command's proxy variables (macOS).
pub(crate) fn seatbelt_route(proxy: &Arc<Proxy>, cmd: &mut Command) -> Result<(Session, String), String> {
    let session = proxy.listen()?;
    let port = session.port().ok_or("the proxy has no port")?;
    set_proxy_env(cmd, port);
    Ok((session, format!("(allow network-outbound (remote ip \"localhost:{port}\"))")))
}

/// A sandboxed command whose network is the proxy for `hosts`. Keep the
/// session to report the hosts refused to it.
pub(crate) fn confined_proxied(
    command: &str,
    workspace: &Path,
    writable: &[String],
    hosts: &[String],
) -> Result<(Command, crate::sandbox::Placeholders, Session), String> {
    let proxy = shared(hosts).map_err(|e| format!("the sandbox network proxy could not start: {e}"))?;
    let (c, held, session) =
        crate::sandbox::confined_net(command, workspace, writable, false, Some((&proxy, forwarder())))?;
    let session = session.ok_or("the sandbox network proxy has no session")?;
    Ok((c, held, session))
}

/// The note added to a sandboxed command's output when the proxy refused hosts.
pub(crate) fn denied_note(hosts: &[String]) -> String {
    format!(
        "[note: the sandbox's network proxy refused {}: not in `{CONFIG_KEY}`. Don't retry or work around it; tell \
         the user which hosts are needed.]\n",
        hosts.iter().map(|h| format!("`{h}`")).collect::<Vec<_>>().join(", ")
    )
}

/// `oxgraft __sandbox-net-forward -- <program> [args…]`, with the proxy channel
/// as stdin: inside the sandbox, listen on 127.0.0.1, hand each connection to
/// the proxy, run the program (stdin `/dev/null`) with the proxy variables set,
/// and exit with its status.
pub fn forward_main(args: &[OsString]) -> i32 {
    #[cfg(target_os = "linux")]
    {
        use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, SocketType, sendmsg};
        use std::os::fd::AsFd;
        use std::os::unix::process::ExitStatusExt;
        if args.len() < 2 || args[0] != "--" {
            eprintln!("usage: oxgraft {FORWARD_ARG} -- <program> [args...] (with the proxy channel as stdin)");
            return 2;
        }
        let fail = |e: &dyn std::fmt::Display| {
            eprintln!("oxgraft sandbox: cannot start the network forwarder: {e}");
            125
        };
        let ctl = match io::stdin().as_fd().try_clone_to_owned() {
            Ok(fd) => fd,
            Err(e) => return fail(&e),
        };
        if rustix::net::sockopt::socket_type(&ctl) != Ok(SocketType::STREAM) {
            return fail(&"stdin is not the proxy's channel");
        }
        let listener = match TcpListener::bind(("127.0.0.1", 0)) {
            Ok(l) => l,
            Err(e) => return fail(&e),
        };
        let port = match listener.local_addr() {
            Ok(a) => a.port(),
            Err(e) => return fail(&e),
        };
        let accept = std::thread::Builder::new().spawn(move || {
            for conn in listener.incoming().flatten() {
                let mut space = [std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
                let mut anc = SendAncillaryBuffer::new(&mut space);
                let fds = [conn.as_fd()];
                anc.push(SendAncillaryMessage::ScmRights(&fds));
                if let Err(e) = sendmsg(&ctl, &[io::IoSlice::new(b"c")], &mut anc, SendFlags::empty()) {
                    Refusal::new(502, format!("the network proxy is gone: {e}")).send(Box::new(conn));
                }
            }
        });
        if let Err(e) = accept {
            return fail(&e);
        }
        let mut cmd = Command::new(&args[1]);
        cmd.args(&args[2..]).stdin(std::process::Stdio::null());
        set_proxy_env(&mut cmd, port);
        match cmd.status() {
            Ok(s) => s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0)),
            Err(e) => {
                eprintln!("oxgraft sandbox: cannot run {}: {e}", Path::new(&args[1]).display());
                127
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = args;
        eprintln!("oxgraft sandbox: the network forwarder is only used on Linux");
        2
    }
}

/// For tests only: proxies with a fake resolver that may reach a fake upstream
/// on 127.0.0.1, and running a command in the real sandbox through one.
#[doc(hidden)]
pub mod testing {
    use super::*;

    /// A proxy for `hosts` whose names resolve through `resolve`, allowed to
    /// connect to loopback (where tests run their fake upstream).
    pub fn proxy(
        hosts: &[String],
        resolve: impl Fn(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + Sync + 'static,
    ) -> Result<Arc<Proxy>, String> {
        Ok(Proxy::start(Allowlist::new(hosts)?, Box::new(resolve), true, LIMITS))
    }

    /// Run `command` in the OS sandbox with `proxy` as its only network and
    /// `forwarder` (default: the registered one) in it; returns its output and
    /// the hosts refused to it.
    pub fn run_sandboxed(
        command: &str,
        workspace: &Path,
        proxy: &Arc<Proxy>,
        forwarder: Option<&Forwarder>,
    ) -> Result<(std::process::Output, Vec<String>), String> {
        let route = (proxy, forwarder.or(super::forwarder()));
        let (mut c, mut held, session) = crate::sandbox::confined_net(command, workspace, &[], false, Some(route))?;
        let out = held.output(c.current_dir(workspace)).map_err(|e| e.to_string())?;
        Ok((out, session.map(|s| s.take_denied()).unwrap_or_default()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;

    fn hosts(h: &[&str]) -> Vec<String> {
        h.iter().map(|s| s.to_string()).collect()
    }

    // GRAFT-0174 (SPEC-0006 AC81): exact names and `*.` suffixes only.
    #[test]
    fn allowlist_matches_exact_names_and_subdomains() {
        let a = Allowlist::new(&hosts(&["crates.io", "*.npmjs.org", "Static.Crates.IO."])).unwrap();
        assert_eq!(a.entries(), ["crates.io", "*.npmjs.org", "static.crates.io"]);
        assert!(a.allows("crates.io") && a.allows("CRATES.IO.") && a.allows("static.crates.io"));
        assert!(a.allows("registry.npmjs.org") && a.allows("a.b.npmjs.org"));
        assert!(!a.allows("npmjs.org"), "`*.` is subdomains only");
        assert!(!a.allows("evilnpmjs.org") && !a.allows("xcrates.io") && !a.allows("crates.io.evil.com"));
        assert!(!a.allows("index.crates.io"), "an exact name doesn't cover its subdomains");
    }

    // GRAFT-0174 (SPEC-0006 AC81): entries that can't be checked by name are refused.
    #[test]
    fn invalid_entries_are_refused() {
        for bad in [
            "",
            "*",
            "*.",
            "https://crates.io",
            "crates.io/api",
            "crates.io:0",
            "crates.io:65536",
            "crates.io:",
            "crates.io:x",
            "*:443",
            "127.0.0.1",
            "10.0.0.1",
            "[::1]",
            "::1",
            "foo.*.com",
            "*foo.com",
            "localhost",
            "metadata.google.internal",
            "a..b",
            "-x.com",
            "x y.com",
            "127.0.0.1:443",
            "localhost:8080",
        ] {
            assert!(normalize_entry(bad).is_err(), "{bad:?} should be refused");
        }
        assert!(normalize_entry("1.2.3.4").unwrap_err().contains("IP addresses"));
        assert_eq!(normalize_entry(" GitHub.com ").unwrap(), "github.com");
        assert!(Allowlist::new(&[]).is_err());
    }

    /// A fake upstream on 127.0.0.1 that answers every request with what it got.
    fn fake_upstream() -> SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut r = io::BufReader::new(s.try_clone().unwrap());
                    let mut head = String::new();
                    loop {
                        let mut line = String::new();
                        if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                            break;
                        }
                        head.push_str(&line);
                    }
                    let body = format!("upstream saw:\n{head}");
                    let mut s = s;
                    let _ = write!(
                        s,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                });
            }
        });
        addr
    }

    fn test_proxy_with(allow: &[&str], upstream: SocketAddr, allow_loopback: bool, limits: Limits) -> Arc<Proxy> {
        let resolve = move |h: &str, _p: u16| -> io::Result<Vec<SocketAddr>> {
            if h.ends_with(".test") { Ok(vec![upstream]) } else { Err(io::Error::other("no DNS in tests")) }
        };
        Proxy::start(Allowlist::new(&hosts(allow)).unwrap(), Box::new(resolve), allow_loopback, limits)
    }

    fn test_proxy(allow: &[&str], upstream: SocketAddr, allow_loopback: bool) -> Arc<Proxy> {
        test_proxy_with(allow, upstream, allow_loopback, LIMITS)
    }

    fn ask(session: &Session, request: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", session.port().unwrap())).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s.write_all(request.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    // GRAFT-0174 (SPEC-0006 AC82): plain HTTP to a listed host is relayed with
    // the checked Host header and without proxy headers; others get a 403
    // naming the host and the config key, and are reported once.
    #[test]
    fn proxy_relays_listed_hosts_and_refuses_others() {
        let up = fake_upstream();
        let p = test_proxy(&["allowed.test"], up, true);
        let s = p.listen().unwrap();
        let ok = ask(
            &s,
            "GET http://allowed.test/x?y=1 HTTP/1.1\r\nHost: other.test\r\nProxy-Authorization: Basic eA==\r\n\
             Proxy-Connection: keep-alive\r\nAccept: */*\r\n\r\n",
        );
        assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
        assert!(ok.contains("GET /x?y=1 HTTP/1.1") && ok.contains("Host: allowed.test"), "{ok}");
        assert!(ok.contains("Accept: */*") && !ok.contains("other.test") && !ok.contains("Proxy-"), "{ok}");
        let no = ask(&s, "GET http://blocked.test/ HTTP/1.1\r\nHost: blocked.test\r\n\r\n");
        assert!(no.starts_with("HTTP/1.1 403"), "{no}");
        assert!(no.contains("`blocked.test`") && no.contains("`sandbox_network`"), "{no}");
        let _ = ask(&s, "CONNECT blocked.test:443 HTTP/1.1\r\n\r\n");
        assert_eq!(s.take_denied(), ["blocked.test"]);
        assert!(s.take_denied().is_empty());
    }

    // GRAFT-0174 (SPEC-0006 AC82): CONNECT tunnels to a listed host carry bytes both ways.
    #[test]
    fn connect_tunnels_to_listed_hosts() {
        let up = fake_upstream();
        let p = test_proxy(&["*.allowed.test"], up, true);
        let s = p.listen().unwrap();
        let out = ask(
            &s,
            "CONNECT api.allowed.test:443 HTTP/1.1\r\nHost: api.allowed.test:443\r\n\r\nGET /t HTTP/1.1\r\n\r\n",
        );
        assert!(out.starts_with("HTTP/1.1 200 Connection established\r\n\r\nHTTP/1.1 200 OK"), "{out}");
        assert!(out.contains("GET /t HTTP/1.1"), "{out}");
    }

    // GRAFT-0174 (SPEC-0006 AC83): IP literals (any spelling), metadata hosts,
    // names that resolve to loopback, and non-proxy requests are refused.
    #[test]
    fn ip_literals_metadata_and_loopback_are_refused() {
        let up = fake_upstream();
        let p = test_proxy(&["allowed.test"], up, false);
        let s = p.listen().unwrap();
        for req in [
            "CONNECT 127.0.0.1:443 HTTP/1.1\r\n\r\n",
            "CONNECT [::1]:443 HTTP/1.1\r\n\r\n",
            "GET http://169.254.169.254/latest/meta-data/ HTTP/1.1\r\n\r\n",
            "GET http://0x7f.1/ HTTP/1.1\r\n\r\n",
            "GET http://2130706433/ HTTP/1.1\r\n\r\n",
        ] {
            let out = ask(&s, req);
            assert!(out.starts_with("HTTP/1.1 403") && out.contains("IP addresses"), "{req}: {out}");
        }
        let meta = ask(&s, "GET http://metadata.google.internal/ HTTP/1.1\r\n\r\n");
        assert!(meta.starts_with("HTTP/1.1 403") && meta.contains("metadata"), "{meta}");
        // Listed, but it resolves to 127.0.0.1: the host's own services stay out of reach.
        let lo = ask(&s, "GET http://allowed.test/ HTTP/1.1\r\n\r\n");
        assert!(lo.starts_with("HTTP/1.1 403") && lo.contains("loopback"), "{lo}");
        let origin = ask(&s, "GET / HTTP/1.1\r\nHost: allowed.test\r\n\r\n");
        assert!(origin.starts_with("HTTP/1.1 400"), "{origin}");
        let https = ask(&s, "GET https://allowed.test/ HTTP/1.1\r\n\r\n");
        assert!(https.starts_with("HTTP/1.1 400"), "{https}");
        assert!(s.take_denied().is_empty(), "only allowlist misses are reported");
        assert!(blocked_for_sandbox("::ffff:127.0.0.1".parse().unwrap(), false));
        assert!(blocked_for_sandbox("169.254.169.254".parse().unwrap(), true));
        assert!(!blocked_for_sandbox("93.184.216.34".parse().unwrap(), false));
    }

    /// A raw connection to a session's port.
    fn connect(session: &Session) -> TcpStream {
        let s = TcpStream::connect(("127.0.0.1", session.port().unwrap())).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s
    }

    /// A fake upstream that logs every request line it reads on a connection,
    /// answering each one, as a keep-alive server would.
    fn keep_alive_upstream() -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let log = log.clone();
                std::thread::spawn(move || {
                    let mut r = io::BufReader::new(s.try_clone().unwrap());
                    let mut s = s;
                    loop {
                        let mut head = String::new();
                        loop {
                            let mut line = String::new();
                            if r.read_line(&mut line).unwrap_or(0) == 0 {
                                return;
                            }
                            if line == "\r\n" {
                                break;
                            }
                            head.push_str(&line);
                        }
                        let len = head
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().to_string())
                            })
                            .and_then(|v| v.parse::<usize>().ok())
                            .unwrap_or(0);
                        let mut body = vec![0u8; len];
                        let _ = r.read_exact(&mut body);
                        log.lock().unwrap().push(format!(
                            "{}|{}",
                            head.replace("\r\n", " ").trim(),
                            String::from_utf8_lossy(&body)
                        ));
                        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
                        // Anything smuggled after it arrives at once; then give up.
                        let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
                    }
                });
            }
        });
        (addr, seen)
    }

    // SPEC-0006 AC101 (review fix C1): only the first request on a plain-HTTP
    // connection is relayed, body included; what follows it is never read.
    #[test]
    fn plain_http_relays_one_request_per_connection() {
        let (up, seen) = keep_alive_upstream();
        let p = test_proxy(&["allowed.test"], up, true);
        let s = p.listen().unwrap();
        let mut c = connect(&s);
        c.write_all(
            b"POST http://allowed.test/a HTTP/1.1\r\nHost: allowed.test\r\nContent-Length: 5\r\n\r\nhello\
              GET /b HTTP/1.1\r\nHost: evil.example\r\n\r\n",
        )
        .unwrap();
        let mut out = String::new();
        let _ = c.read_to_string(&mut out);
        assert!(out.starts_with("HTTP/1.1 200") && out.ends_with("ok"), "{out}");
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert!(seen[0].starts_with("POST /a HTTP/1.1 Host: allowed.test") && seen[0].ends_with("|hello"), "{seen:?}");
        // Chunked bodies can't be delimited without parsing them: refused.
        let chunked = ask(&s, "POST http://allowed.test/c HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n");
        assert!(chunked.starts_with("HTTP/1.1 501"), "{chunked}");
    }

    // SPEC-0006 AC120 (review fix C3 of iterations 282-296): a head a server
    // could split differently from the proxy is refused, so no second request
    // rides behind the first one's `Connection: close`.
    #[test]
    fn malformed_heads_are_refused() {
        let (up, seen) = keep_alive_upstream();
        let p = test_proxy(&["allowed.test"], up, true);
        let s = p.listen().unwrap();
        for req in [
            // The probe of the review: a bare LF ends the first request early.
            "GET http://allowed.test/ HTTP/1.1\r\nX: y\n\nGET /secret HTTP/1.1\nHost: other.internal\r\n\r\n",
            "GET http://allowed.test/ HTTP/1.1\r\nX: y\rGET /s HTTP/1.1\r\n\r\n",
            "GET http://allowed.test/\nHost: x HTTP/1.1\r\n\r\n",
            "GET http://allowed.test/\tx HTTP/1.1\r\n\r\n",
            "GET http://allowed.test/ HTTP/1.1\r\nX: y\r\n z\r\n\r\n",
            "GET http://allowed.test/ HTTP/1.1\r\nX: y\r\n\tz\r\n\r\n",
            "GET http://allowed.test/ HTTP/1.1\r\nTransfer-Encoding : chunked\r\n\r\n",
            "GET http://allowed.test/ HTTP/1.1\r\nno colon here\r\n\r\n",
            "GET http://allowed.test/ HTTP/1.1\r\nX: a\u{0}b\r\n\r\n",
            "POST http://allowed.test/ HTTP/1.1\r\nContent-Length: +5\r\n\r\nhello",
            "CONNECT allowed.test:443 HTTP/1.1\r\nX: y\n\r\n\r\n",
        ] {
            let out = ask(&s, req);
            assert!(out.starts_with("HTTP/1.1 400"), "{req:?}: {out}");
        }
        assert!(seen.lock().unwrap().is_empty(), "{:?}", seen.lock().unwrap());
        // Tabs inside a header value are fine.
        let ok = ask(&s, "GET http://allowed.test/ok HTTP/1.1\r\nX: a\tb\r\n\r\n");
        assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
    }

    // SPEC-0006 AC121 (review fix C3 of iterations 282-296): tunnels go to 443,
    // or to a port an entry names; a tunnel to a plain-HTTP port would carry
    // requests naming any host served there.
    #[test]
    fn connect_goes_to_443_or_a_listed_port() {
        let a = Allowlist::new(&hosts(&["allowed.test", "*.corp.test:8443", "Plain.Test:80"])).unwrap();
        assert_eq!(a.entries(), ["allowed.test", "*.corp.test:8443", "plain.test:80"]);
        assert!(a.allows("allowed.test") && a.allows("r.corp.test") && a.allows("plain.test"));
        assert!(!a.allows("corp.test"));
        assert!(a.tunnels("allowed.test", 443) && !a.tunnels("allowed.test", 80) && !a.tunnels("allowed.test", 8443));
        assert!(a.tunnels("r.corp.test", 8443) && a.tunnels("r.corp.test", 443) && !a.tunnels("r.corp.test", 80));
        assert!(a.tunnels("plain.test", 80) && !a.tunnels("other.test", 443));
        let (up, seen) = keep_alive_upstream();
        let p = test_proxy(&["allowed.test", "plain.test:80"], up, true);
        let s = p.listen().unwrap();
        // The probe of the review: two plaintext requests for other hosts through `CONNECT :80`.
        let out = ask(
            &s,
            "CONNECT allowed.test:80 HTTP/1.1\r\n\r\nGET / HTTP/1.1\r\nHost: other.internal\r\n\r\n\
             GET /2 HTTP/1.1\r\nHost: third.internal\r\n\r\n",
        );
        assert!(out.starts_with("HTTP/1.1 403") && out.contains("`allowed.test:80`"), "{out}");
        assert!(seen.lock().unwrap().is_empty(), "{:?}", seen.lock().unwrap());
        assert_eq!(s.take_denied(), ["allowed.test:80"]);
        let out = ask(&s, "CONNECT plain.test:80 HTTP/1.1\r\n\r\nGET /listed HTTP/1.1\r\nHost: plain.test\r\n\r\n");
        assert!(out.starts_with("HTTP/1.1 200 Connection established"), "{out}");
    }

    // SPEC-0006 AC103 (review fix C3): a proxy serves a bounded number of
    // connections at once, a request head must arrive within a deadline in
    // all, and an idle relay is closed.
    #[test]
    fn proxy_connections_are_bounded() {
        let up = fake_upstream();
        let limits = Limits {
            connections: 2,
            head: Duration::from_millis(800),
            idle: Duration::from_millis(600),
            poll: Duration::from_millis(100),
        };
        let p = test_proxy_with(&["allowed.test"], up, true, limits);
        let s = p.listen().unwrap();
        // Two idle connections take the slots; the third is told why.
        let idle: Vec<TcpStream> = (0..2).map(|_| connect(&s)).collect();
        std::thread::sleep(Duration::from_millis(100));
        let mut third = connect(&s);
        let mut out = String::new();
        let _ = third.read_to_string(&mut out);
        assert!(out.starts_with("HTTP/1.1 503") && out.contains("too many connections"), "{out}");
        // A head trickled a byte at a time is cut off at the deadline, not per read.
        let start = Instant::now();
        let mut slow = idle.into_iter().next().unwrap();
        for b in b"GET http://allowed.test/ HTTP/1.1\r\n".iter() {
            if slow.write_all(&[*b]).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let mut rest = Vec::new();
        let _ = slow.read_to_end(&mut rest);
        assert!(start.elapsed() < Duration::from_secs(5), "closed at the head deadline");
        // Slots come back: an idle tunnel is closed after the idle time.
        std::thread::sleep(Duration::from_millis(1000));
        let mut tunnel = connect(&s);
        tunnel.write_all(b"CONNECT api.allowed.test:443 HTTP/1.1\r\n\r\n").unwrap_or(());
        let start = Instant::now();
        let mut buf = Vec::new();
        let _ = tunnel.read_to_end(&mut buf);
        assert!(String::from_utf8_lossy(&buf).starts_with("HTTP/1.1 403"), "not listed: {buf:?}");
        let p2 = test_proxy_with(&["*.allowed.test"], up, true, limits);
        let s2 = p2.listen().unwrap();
        let mut tunnel = connect(&s2);
        tunnel.write_all(b"CONNECT api.allowed.test:443 HTTP/1.1\r\n\r\n").unwrap();
        let _ = tunnel.read_to_end(&mut buf);
        assert!(start.elapsed() < Duration::from_secs(5), "idle tunnel closed");
    }

    // SPEC-0006 AC104 (review fix C6): each session collects its own refusals;
    // a background command's go to it as they happen.
    #[test]
    fn refusals_go_to_the_session_that_caused_them() {
        let up = fake_upstream();
        let p = test_proxy(&["allowed.test"], up, true);
        let (a, b) = (p.listen().unwrap(), p.listen().unwrap());
        let _ = ask(&a, "GET http://one.test/ HTTP/1.1\r\n\r\n");
        let _ = ask(&b, "GET http://two.test/ HTTP/1.1\r\n\r\n");
        assert_eq!(a.take_denied(), ["one.test"]);
        assert_eq!(b.take_denied(), ["two.test"]);
        let got = Arc::new(Mutex::new(Vec::new()));
        let sink = got.clone();
        let _ = ask(&a, "GET http://three.test/ HTTP/1.1\r\n\r\n");
        a.forward_denied(move |h| sink.lock().unwrap().push(h.to_string()));
        let _ = ask(&a, "CONNECT four.test:443 HTTP/1.1\r\n\r\n");
        assert_eq!(*got.lock().unwrap(), ["three.test", "four.test"]);
        assert!(a.take_denied().is_empty() && b.take_denied().is_empty());
        // A dropped session's port is closed.
        let port = b.port().unwrap();
        drop(b);
        std::thread::sleep(Duration::from_millis(100));
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    }

    // SPEC-0006 AC102 (review fix C2): host proxy settings are removed or
    // pointed at the proxy; Go's module mirror settings stay.
    #[test]
    fn host_proxy_variables_are_replaced() {
        let inherited = [
            ("npm_config_https_proxy", "http://10.0.0.1:3128"),
            ("npm_config_noproxy", "registry.npmjs.org"),
            ("PIP_PROXY", "http://10.0.0.1:3128"),
            ("CARGO_HTTP_PROXY", "http://10.0.0.1:3128"),
            ("GLOBAL_AGENT_HTTPS_PROXY", "x"),
            ("CLOUDSDK_PROXY_ADDRESS", "10.0.0.1"),
            ("GIT_PROXY_COMMAND", "corkscrew"),
            ("GOPROXY", "https://proxy.golang.org"),
            ("GONOPROXY", "corp.example"),
            ("JAVA_TOOL_OPTIONS", "-Xmx1g -Dhttps.proxyHost=10.0.0.1 -Dhttps.proxyPort=3128 -Dhttp.nonProxyHosts=x"),
            ("_JAVA_OPTIONS", "-Xss2m"),
        ]
        .map(|(k, v)| (OsString::from(k), OsString::from(v)));
        let changes = proxy_env(4242, inherited.clone());
        let mut env: std::collections::BTreeMap<String, Option<String>> = inherited
            .iter()
            .map(|(k, v)| (k.to_string_lossy().to_string(), Some(v.to_string_lossy().to_string())))
            .collect();
        for (k, v) in changes {
            env.insert(k.to_string_lossy().to_string(), v.map(|v| v.to_string_lossy().to_string()));
        }
        let get = |k: &str| env.get(k).cloned().flatten();
        let url = Some("http://127.0.0.1:4242".to_string());
        for k in
            ["HTTPS_PROXY", "http_proxy", "ALL_PROXY", "npm_config_https_proxy", "npm_config_proxy", "YARN_HTTPS_PROXY"]
        {
            assert_eq!(get(k), url, "{k}");
        }
        for k in ["NO_PROXY", "no_proxy", "npm_config_noproxy"] {
            assert_eq!(get(k).as_deref(), Some(""), "{k}");
        }
        for k in
            ["PIP_PROXY", "CARGO_HTTP_PROXY", "GLOBAL_AGENT_HTTPS_PROXY", "CLOUDSDK_PROXY_ADDRESS", "GIT_PROXY_COMMAND"]
        {
            assert_eq!(get(k), None, "{k}");
        }
        assert_eq!(get("GOPROXY").as_deref(), Some("https://proxy.golang.org"));
        assert_eq!(get("GONOPROXY").as_deref(), Some("corp.example"));
        let java = get("JAVA_TOOL_OPTIONS").unwrap();
        assert!(java.starts_with("-Xmx1g ") && !java.contains("10.0.0.1"), "{java}");
        assert!(java.contains("-Dhttps.proxyHost=127.0.0.1 -Dhttps.proxyPort=4242"), "{java}");
        assert_eq!(get("_JAVA_OPTIONS").as_deref(), Some("-Xss2m"), "left alone without proxy flags");
    }

    // SPEC-0006 AC105 (review fix 293): IPv6 forms of blocked IPv4 addresses,
    // non-ASCII entries, URL credentials and the request path.
    #[test]
    fn embedded_addresses_idn_credentials_and_paths() {
        for blocked in [
            "64:ff9b::a9fe:a9fe",
            "64:ff9b::7f00:1",
            "64:ff9b:1::1",
            "::a9fe:a9fe",
            "::127.0.0.1",
            "2002:a9fe:a9fe::1",
            "2002:7f00:1::",
            "::ffff:169.254.169.254",
            "fe80::1",
            "ff02::1",
            "255.255.255.255",
        ] {
            assert!(blocked_for_sandbox(blocked.parse().unwrap(), false), "{blocked}");
        }
        for ok in ["64:ff9b::5db8:d822", "2002:5db8:d822::1", "2606:4700::1111", "10.1.2.3", "fd00::1"] {
            assert!(!blocked_for_sandbox(ok.parse().unwrap(), false), "{ok}");
        }
        let idn = normalize_entry("bücher.example").unwrap_err();
        assert!(idn.contains("punycode"), "{idn}");
        assert_eq!(normalize_entry("xn--bcher-kva.example").unwrap(), "xn--bcher-kva.example");
        let (up, seen) = keep_alive_upstream();
        let p = test_proxy(&["allowed.test"], up, true);
        let s = p.listen().unwrap();
        let creds = ask(&s, "GET http://user:pw@allowed.test/ HTTP/1.1\r\n\r\n");
        assert!(creds.starts_with("HTTP/1.1 400") && creds.contains("Authorization"), "{creds}");
        let _ = ask(&s, "GET http://allowed.test/a/../b%7e%2F?q=%20x HTTP/1.1\r\n\r\n");
        let _ = ask(&s, "GET http://allowed.test?only HTTP/1.1\r\n\r\n");
        let seen = seen.lock().unwrap().clone();
        assert!(seen[0].starts_with("GET /a/../b%7e%2F?q=%20x HTTP/1.1"), "{seen:?}");
        assert!(seen[1].starts_with("GET /?only HTTP/1.1"), "{seen:?}");
        assert_eq!(raw_path("http://h.test"), "/");
        assert_eq!(raw_path("http://h.test:8080/x#frag"), "/x");
    }

    // GRAFT-0174 (SPEC-0006 AC84, AC106): the forwarder is mounted read-only
    // after every other mount and spliced in before `sh -c`, only for a sandbox
    // without network; once the file it was opened from is replaced, the
    // sandbox gets a copy of the opened one.
    #[cfg(target_os = "linux")]
    #[test]
    fn bwrap_route_runs_the_command_under_the_forwarder() {
        let p = Proxy::start(Allowlist::new(&hosts(&["a.test"])).unwrap(), Box::new(system_resolve), false, LIMITS);
        let dir = std::env::temp_dir().join(format!("oxgraft-fwd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("oxgraft");
        std::fs::write(&bin, "#!/bin/sh\n").unwrap();
        let b = bin.display().to_string();
        let base: Vec<String> =
            ["--ro-bind", "/", "/", "--unshare-net", "--die-with-parent", "--", "sh", "-c", "curl x"]
                .map(String::from)
                .into();
        let fwd = Forwarder::open(bin.clone());
        let bw = Path::new("/usr/bin/bwrap");
        assert!(bwrap_route(base.clone(), &p, None, bw).err().unwrap().contains("forwarder"), "fails closed");
        let route = bwrap_route(base.clone(), &p, Some(&fwd), bw).unwrap();
        assert!(route.pass.is_none());
        let tail: Vec<&str> = route.args.iter().map(String::as_str).skip(5).collect();
        assert_eq!(tail, ["--ro-bind", &b, &b, "--", &b, FORWARD_ARG, "--", "sh", "-c", "curl x"]);
        let open: Vec<String> = base.iter().filter(|a| *a != "--unshare-net").cloned().collect();
        assert!(bwrap_route(open, &p, Some(&fwd), bw).is_err(), "never with the host's network");
        // Replaced (an upgrade): a copy of the opened file, which needs a
        // bubblewrap with `--perms` (SPEC-0006 AC123); fails closed when
        // its version can't be told.
        std::fs::remove_file(&bin).unwrap();
        std::fs::write(&bin, "new").unwrap();
        let err = bwrap_route(base.clone(), &p, Some(&fwd), &dir.join("no-bwrap")).err().unwrap();
        assert!(err.contains("bubblewrap 0.5 or later") && err.contains("restart oxgraft"), "{err}");
        if !bw.exists() {
            eprintln!("skipping the copy: no /usr/bin/bwrap");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let route = bwrap_route(base.clone(), &p, Some(&fwd), bw).unwrap();
        assert!(route.pass.is_some());
        let tail: Vec<&str> = route.args.iter().map(String::as_str).skip(5).collect();
        assert_eq!(
            tail,
            [
                "--perms",
                "0555",
                "--file",
                PASS_FD,
                FORWARDER_COPY,
                "--",
                FORWARDER_COPY,
                FORWARD_ARG,
                "--",
                "sh",
                "-c",
                "curl x"
            ]
        );
        let missing = Forwarder::open(dir.join("nothing"));
        assert!(bwrap_route(base, &p, Some(&missing), bw).err().unwrap().contains("can't be opened"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // SPEC-0006 AC123 (review fix M3 of iterations 282-296): `--perms` arrived
    // in bubblewrap 0.5; older or unknown versions fail closed, saying why.
    #[test]
    fn forwarder_copy_needs_bubblewrap_0_5() {
        let path = Path::new("/usr/bin/oxgraft");
        let ok = |v: &str| perms_supported(Ok(v.to_string()), path);
        assert!(ok("bubblewrap 0.5.0\n").is_ok() && ok("bubblewrap 0.9.0").is_ok() && ok("bubblewrap 1.0").is_ok());
        for old in ["bubblewrap 0.4.1", "bubblewrap 0.3.3", "", "bubblewrap", "bubblewrap x.y"] {
            let err = ok(old).unwrap_err();
            assert!(err.contains("/usr/bin/oxgraft") && err.contains("bubblewrap 0.5 or later"), "{old:?}: {err}");
        }
        assert!(ok("bubblewrap 0.4.1").unwrap_err().contains("found 0.4.1"));
        assert!(perms_supported(Err("not found".into()), path).unwrap_err().contains("not found"));
    }
}
