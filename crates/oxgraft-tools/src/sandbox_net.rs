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
//! Linux: the sandbox keeps `--unshare-net`. The proxy listens on a unix socket
//! that is bound into the sandbox, and the command runs under a small forwarder
//! (the `oxgraft` binary in its hidden [`FORWARD_ARG`] mode) that listens on
//! `127.0.0.1` inside the sandbox's own network namespace and passes each
//! connection to the socket. macOS: the proxy listens on `127.0.0.1`, and the
//! Seatbelt profile allows outbound connections to that port only.
//!
//! Everything fails closed: when the proxy or the forwarder can't be set up,
//! the command is refused, never run with the host's network.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// The config key holding the allowlist (named in refusals).
pub const CONFIG_KEY: &str = "sandbox_network";

/// The hidden `oxgraft` argument that runs the in-sandbox forwarder:
/// `oxgraft __sandbox-net-forward <socket> -- <program> [args…]`.
pub const FORWARD_ARG: &str = "__sandbox-net-forward";

const HEAD_LIMIT: usize = 16 * 1024;
const HEAD_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Host names `web_fetch` also refuses: cloud metadata services.
fn is_metadata_name(name: &str) -> bool {
    matches!(name, "metadata.google.internal" | "metadata" | "instance-data")
}

/// Check one `sandbox_network` entry and return it normalized (lowercase, no
/// trailing dot). An entry is a host name (`crates.io`) or `*.` and a host name
/// (`*.npmjs.org`, any subdomain but not the name itself). No URLs, ports, IP
/// addresses, other wildcards, `localhost` or metadata hosts.
pub fn normalize_entry(entry: &str) -> Result<String, String> {
    let e = entry.trim().trim_end_matches('.').to_ascii_lowercase();
    let bad = |why: &str| Err(format!("invalid `{CONFIG_KEY}` entry {entry:?}: {why}"));
    let name = e.strip_prefix("*.").unwrap_or(&e);
    if name.is_empty() {
        return bad("empty host name");
    }
    if name.contains('/') {
        return bad("give a host name, not a URL");
    }
    if name.starts_with('[') || name.parse::<IpAddr>().is_ok() {
        return bad("IP addresses can't be allowed; list host names");
    }
    if name.contains(':') {
        return bad("no ports: a listed host may be reached on any port");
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
    Ok(e)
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
    /// `.example.com` (not `example.com` itself, nor `badexample.com`).
    pub fn allows(&self, host: &str) -> bool {
        let h = host.trim_end_matches('.').to_ascii_lowercase();
        self.entries.iter().any(|e| match e.strip_prefix("*.") {
            Some(suffix) => h.ends_with(&format!(".{suffix}")),
            None => *e == h,
        })
    }
}

/// Addresses the proxy never connects to: what `web_fetch` blocks (link-local,
/// unspecified, metadata) plus loopback and multicast, which from the host
/// would reach the host's own services rather than the internet.
fn blocked_for_sandbox(ip: IpAddr, allow_loopback: bool) -> bool {
    let loopback = match ip {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback()),
    };
    crate::web::blocked_ip(ip) || ip.is_multicast() || (loopback && !allow_loopback)
}

/// A byte stream the proxy relays (TCP, or a unix socket on Linux).
trait Conn: Read + Write + Send {
    fn dup(&self) -> io::Result<Box<dyn Conn>>;
    fn shut(&self, how: Shutdown);
    fn timeout(&self, d: Option<Duration>);
}

impl Conn for TcpStream {
    fn dup(&self) -> io::Result<Box<dyn Conn>> {
        Ok(Box::new(self.try_clone()?))
    }
    fn shut(&self, how: Shutdown) {
        let _ = self.shutdown(how);
    }
    fn timeout(&self, d: Option<Duration>) {
        let _ = self.set_read_timeout(d);
    }
}

#[cfg(unix)]
impl Conn for std::os::unix::net::UnixStream {
    fn dup(&self) -> io::Result<Box<dyn Conn>> {
        Ok(Box::new(self.try_clone()?))
    }
    fn shut(&self, how: Shutdown) {
        let _ = self.shutdown(how);
    }
    fn timeout(&self, d: Option<Duration>) {
        let _ = self.set_read_timeout(d);
    }
}

/// Copy both ways until either side is done, then close both.
fn pipe(a: Box<dyn Conn>, b: Box<dyn Conn>) {
    a.timeout(None);
    b.timeout(None);
    let (Ok(mut a_read), Ok(mut b_write)) = (a.dup(), b.dup()) else {
        a.shut(Shutdown::Both);
        b.shut(Shutdown::Both);
        return;
    };
    let up = std::thread::spawn(move || {
        let _ = io::copy(&mut *a_read, &mut *b_write);
        b_write.shut(Shutdown::Write);
    });
    let (mut b_read, mut a_write) = (b, a);
    let _ = io::copy(&mut *b_read, &mut *a_write);
    a_write.shut(Shutdown::Both);
    b_read.shut(Shutdown::Both);
    let _ = up.join();
}

/// Read a request head (through the blank line); returns it and any bytes after it.
fn read_head(c: &mut dyn Conn) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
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
}

type Resolver = dyn Fn(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + Sync;

fn system_resolve(host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    Ok((host, port).to_socket_addrs()?.collect())
}

/// Where the proxy listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    /// A unix socket (Linux: bound into the sandbox).
    Unix(PathBuf),
    /// A loopback TCP port (macOS, and tests).
    Tcp(SocketAddr),
}

/// A running egress proxy. It lives until the process exits.
pub struct Proxy {
    allow: Allowlist,
    resolver: Box<Resolver>,
    /// Only for tests with a fake upstream on 127.0.0.1.
    allow_loopback: bool,
    denied: Mutex<Vec<String>>,
    endpoint: Endpoint,
}

impl std::fmt::Debug for Proxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Proxy").field("allow", &self.allow).field("endpoint", &self.endpoint).finish_non_exhaustive()
    }
}

/// Distinct socket directories within one process.
#[cfg(unix)]
static NEXT_SOCKET: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

impl Proxy {
    fn start(
        allow: Allowlist,
        resolver: Box<Resolver>,
        allow_loopback: bool,
        unix: bool,
    ) -> Result<Arc<Proxy>, String> {
        if unix {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                let n = NEXT_SOCKET.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let dir = std::env::temp_dir().join(format!("oxgraft-net-{}-{n}", std::process::id()));
                let _ = std::fs::remove_dir_all(&dir);
                std::fs::DirBuilder::new()
                    .mode(0o700)
                    .create(&dir)
                    .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
                let socket = dir.join("proxy.sock");
                let listener = std::os::unix::net::UnixListener::bind(&socket)
                    .map_err(|e| format!("cannot listen on {}: {e}", socket.display()))?;
                let proxy = Arc::new(Proxy {
                    allow,
                    resolver,
                    allow_loopback,
                    denied: Mutex::new(Vec::new()),
                    endpoint: Endpoint::Unix(socket),
                });
                let p = proxy.clone();
                std::thread::spawn(move || {
                    for conn in listener.incoming().flatten() {
                        let p = p.clone();
                        std::thread::spawn(move || p.handle(Box::new(conn)));
                    }
                });
                return Ok(proxy);
            }
            #[cfg(not(unix))]
            return Err("unix sockets are not available on this platform".into());
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("cannot listen on 127.0.0.1: {e}"))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let proxy = Arc::new(Proxy {
            allow,
            resolver,
            allow_loopback,
            denied: Mutex::new(Vec::new()),
            endpoint: Endpoint::Tcp(addr),
        });
        let p = proxy.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let p = p.clone();
                std::thread::spawn(move || p.handle(Box::new(conn)));
            }
        });
        Ok(proxy)
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    pub fn allowlist(&self) -> &Allowlist {
        &self.allow
    }

    /// Hosts refused for not being on the allowlist since the last call.
    pub fn take_denied(&self) -> Vec<String> {
        std::mem::take(&mut *self.denied.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn handle(&self, mut client: Box<dyn Conn>) {
        client.timeout(Some(HEAD_TIMEOUT));
        let Ok((head, rest)) = read_head(&mut *client) else {
            client.shut(Shutdown::Both);
            return;
        };
        match self.plan(&head) {
            Ok((upstream, reply, mut send)) => {
                if let Some(reply) = reply
                    && client.write_all(reply.as_bytes()).is_err()
                {
                    return;
                }
                send.extend_from_slice(&rest);
                let mut upstream = upstream;
                if !send.is_empty() && upstream.write_all(&send).is_err() {
                    client.shut(Shutdown::Both);
                    return;
                }
                pipe(client, Box::new(upstream));
            }
            Err(r) => {
                if let Some(host) = &r.denied {
                    let mut d = self.denied.lock().unwrap_or_else(|e| e.into_inner());
                    if !d.contains(host) {
                        d.push(host.clone());
                    }
                }
                let _ = client.write_all(r.response().as_bytes());
                client.shut(Shutdown::Both);
            }
        }
    }

    /// Decide on a request head: the upstream connection, what to answer the
    /// client first, and what to send upstream first.
    fn plan(&self, head: &[u8]) -> Result<(TcpStream, Option<&'static str>, Vec<u8>), Refusal> {
        let head = std::str::from_utf8(head).map_err(|_| Refusal::new(400, "the request head is not valid UTF-8"))?;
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
            let upstream = self.connect(&host, port)?;
            return Ok((upstream, Some("HTTP/1.1 200 Connection established\r\n\r\n"), Vec::new()));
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
        let parsed = url.host().map(|h| h.to_owned()).ok_or_else(|| Refusal::new(400, "no host in the URL"))?;
        let host = self.check_host(parsed)?;
        let port = url.port_or_known_default().unwrap_or(80);
        let path = &url[url::Position::BeforePath..url::Position::AfterQuery];
        let path = if path.is_empty() { "/" } else { path };
        let authority = if port == 80 { host.clone() } else { format!("{host}:{port}") };
        let mut out = format!("{method} {path} {version}\r\nHost: {authority}\r\n");
        for line in lines.filter(|l| !l.is_empty()) {
            let name = line.split_once(':').map_or(line, |(n, _)| n).trim().to_ascii_lowercase();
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
        Ok((upstream, None, out.into_bytes()))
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

    /// The proxy URL for a TCP endpoint.
    fn tcp_port(&self) -> Result<u16, String> {
        match &self.endpoint {
            Endpoint::Tcp(a) => Ok(a.port()),
            Endpoint::Unix(_) => Err("the proxy listens on a unix socket".into()),
        }
    }
}

/// Variables pointing a command at the proxy.
pub type ProxyEnv = Vec<(&'static str, String)>;

/// Environment for a command whose proxy is `127.0.0.1:port`; `NO_PROXY` is
/// emptied so nothing bypasses it.
pub fn proxy_env(port: u16) -> ProxyEnv {
    let url = format!("http://127.0.0.1:{port}");
    let mut env: Vec<(&'static str, String)> =
        ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"]
            .into_iter()
            .map(|k| (k, url.clone()))
            .collect();
    env.extend([("NO_PROXY", String::new()), ("no_proxy", String::new())]);
    env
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
    let p = Proxy::start(allow, Box::new(system_resolve), false, cfg!(target_os = "linux"))?;
    all.push(p.clone());
    Ok(p)
}

/// The program that runs the in-sandbox forwarder (Linux).
static FORWARDER: OnceLock<PathBuf> = OnceLock::new();

/// Register the binary that understands [`FORWARD_ARG`] (the `oxgraft` CLI
/// registers itself). Without one, proxied sandbox commands are refused on Linux.
pub fn set_forwarder(program: PathBuf) {
    let _ = FORWARDER.set(program);
}

/// The registered forwarder, if any.
pub(crate) fn forwarder() -> Option<&'static Path> {
    FORWARDER.get().map(PathBuf::as_path)
}

/// bubblewrap arguments for a proxied command: `args` from `bwrap_args` (with
/// `--unshare-net`), plus the proxy socket and the forwarder bound in, and the
/// forwarder in front of `sh -c`.
pub(crate) fn bwrap_route(args: Vec<String>, proxy: &Proxy, forwarder: Option<&Path>) -> Result<Vec<String>, String> {
    let Endpoint::Unix(socket) = &proxy.endpoint else {
        return Err("the sandbox network proxy has no unix socket".into());
    };
    let fwd = forwarder.ok_or(
        "no in-sandbox network forwarder is available (only the oxgraft binary provides one), so the command \
         was not run",
    )?;
    let n = args.len();
    if n < 4 || args[n - 4] != "--" || args[n - 3] != "sh" || !args.iter().any(|a| a == "--unshare-net") {
        return Err("unexpected bubblewrap arguments for a proxied command".into());
    }
    let s = |p: &Path| p.to_string_lossy().to_string();
    let mut out = args[..n - 4].to_vec();
    // Last mounts: the socket (inside the private /tmp, so nothing else of the
    // host's temp dir shows) and the forwarder, read-only even when it lives in
    // the workspace or /tmp.
    out.extend(["--bind".into(), s(socket), s(socket), "--ro-bind".into(), s(fwd), s(fwd)]);
    out.extend(["--".into(), s(fwd), FORWARD_ARG.into(), s(socket), "--".into()]);
    out.extend(args[n - 3..].iter().cloned());
    Ok(out)
}

/// The Seatbelt rule letting a command reach the proxy's loopback port, and
/// nothing else on the network.
pub(crate) fn seatbelt_rule(proxy: &Proxy) -> Result<(String, ProxyEnv), String> {
    let port = proxy.tcp_port()?;
    Ok((format!("(allow network-outbound (remote ip \"localhost:{port}\"))"), proxy_env(port)))
}

/// A sandboxed command whose network is the proxy for `hosts`. Keep the proxy
/// to report refused hosts afterwards.
pub(crate) fn confined_proxied(
    command: &str,
    workspace: &Path,
    writable: &[String],
    hosts: &[String],
) -> Result<(Command, crate::sandbox::Placeholders, Arc<Proxy>), String> {
    let proxy = shared(hosts).map_err(|e| format!("the sandbox network proxy could not start: {e}"))?;
    let (c, held) = crate::sandbox::confined_net(command, workspace, writable, false, Some(&proxy))?;
    Ok((c, held, proxy))
}

/// The note added to a sandboxed command's output when the proxy refused hosts.
pub(crate) fn denied_note(hosts: &[String]) -> String {
    format!(
        "[note: the sandbox's network proxy refused {}: not in `{CONFIG_KEY}`. Don't retry or work around it; tell \
         the user which hosts are needed.]\n",
        hosts.iter().map(|h| format!("`{h}`")).collect::<Vec<_>>().join(", ")
    )
}

/// `oxgraft __sandbox-net-forward <socket> -- <program> [args…]`: inside the
/// sandbox, listen on 127.0.0.1, pass each connection to the proxy's socket,
/// run the program with the proxy variables set, and exit with its status.
pub fn forward_main(args: &[std::ffi::OsString]) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if args.len() < 3 || args[1] != "--" {
            eprintln!("usage: oxgraft {FORWARD_ARG} <socket> -- <program> [args...]");
            return 2;
        }
        let socket = PathBuf::from(&args[0]);
        let listener = match TcpListener::bind(("127.0.0.1", 0)) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("oxgraft sandbox: cannot start the network forwarder: {e}");
                return 125;
            }
        };
        let port = match listener.local_addr() {
            Ok(a) => a.port(),
            Err(e) => {
                eprintln!("oxgraft sandbox: cannot start the network forwarder: {e}");
                return 125;
            }
        };
        std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let socket = socket.clone();
                std::thread::spawn(move || match std::os::unix::net::UnixStream::connect(&socket) {
                    Ok(up) => pipe(Box::new(conn), Box::new(up)),
                    Err(e) => {
                        let r = Refusal::new(502, format!("the network proxy is gone: {e}"));
                        let mut conn = conn;
                        let _ = conn.write_all(r.response().as_bytes());
                    }
                });
            }
        });
        let mut cmd = Command::new(&args[2]);
        cmd.args(&args[3..]).envs(proxy_env(port));
        match cmd.status() {
            Ok(s) => s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0)),
            Err(e) => {
                eprintln!("oxgraft sandbox: cannot run {}: {e}", Path::new(&args[2]).display());
                127
            }
        }
    }
    #[cfg(not(unix))]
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
        unix: bool,
    ) -> Result<Arc<Proxy>, String> {
        Proxy::start(Allowlist::new(hosts)?, Box::new(resolve), true, unix)
    }

    /// Run `command` in the OS sandbox with `proxy` as its only network.
    pub fn run_sandboxed(command: &str, workspace: &Path, proxy: &Proxy) -> Result<std::process::Output, String> {
        let (mut c, _held) = crate::sandbox::confined_net(command, workspace, &[], false, Some(proxy))?;
        c.current_dir(workspace).output().map_err(|e| e.to_string())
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
            "crates.io:443",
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

    fn test_proxy(allow: &[&str], upstream: SocketAddr, allow_loopback: bool) -> Arc<Proxy> {
        let resolve = move |h: &str, _p: u16| -> io::Result<Vec<SocketAddr>> {
            if h.ends_with(".test") { Ok(vec![upstream]) } else { Err(io::Error::other("no DNS in tests")) }
        };
        Proxy::start(Allowlist::new(&hosts(allow)).unwrap(), Box::new(resolve), allow_loopback, false).unwrap()
    }

    fn ask(proxy: &Proxy, request: &str) -> String {
        let Endpoint::Tcp(addr) = proxy.endpoint() else { panic!("tcp proxy expected") };
        let mut s = TcpStream::connect(addr).unwrap();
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
        let ok = ask(
            &p,
            "GET http://allowed.test/x?y=1 HTTP/1.1\r\nHost: other.test\r\nProxy-Authorization: Basic eA==\r\n\
             Proxy-Connection: keep-alive\r\nAccept: */*\r\n\r\n",
        );
        assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
        assert!(ok.contains("GET /x?y=1 HTTP/1.1") && ok.contains("Host: allowed.test"), "{ok}");
        assert!(ok.contains("Accept: */*") && !ok.contains("other.test") && !ok.contains("Proxy-"), "{ok}");
        let no = ask(&p, "GET http://blocked.test/ HTTP/1.1\r\nHost: blocked.test\r\n\r\n");
        assert!(no.starts_with("HTTP/1.1 403"), "{no}");
        assert!(no.contains("`blocked.test`") && no.contains("`sandbox_network`"), "{no}");
        let _ = ask(&p, "CONNECT blocked.test:443 HTTP/1.1\r\n\r\n");
        assert_eq!(p.take_denied(), ["blocked.test"]);
        assert!(p.take_denied().is_empty());
    }

    // GRAFT-0174 (SPEC-0006 AC82): CONNECT tunnels to a listed host carry bytes both ways.
    #[test]
    fn connect_tunnels_to_listed_hosts() {
        let up = fake_upstream();
        let p = test_proxy(&["*.allowed.test"], up, true);
        let out = ask(
            &p,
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
        for req in [
            "CONNECT 127.0.0.1:443 HTTP/1.1\r\n\r\n",
            "CONNECT [::1]:443 HTTP/1.1\r\n\r\n",
            "GET http://169.254.169.254/latest/meta-data/ HTTP/1.1\r\n\r\n",
            "GET http://0x7f.1/ HTTP/1.1\r\n\r\n",
            "GET http://2130706433/ HTTP/1.1\r\n\r\n",
        ] {
            let out = ask(&p, req);
            assert!(out.starts_with("HTTP/1.1 403") && out.contains("IP addresses"), "{req}: {out}");
        }
        let meta = ask(&p, "GET http://metadata.google.internal/ HTTP/1.1\r\n\r\n");
        assert!(meta.starts_with("HTTP/1.1 403") && meta.contains("metadata"), "{meta}");
        // Listed, but it resolves to 127.0.0.1: the host's own services stay out of reach.
        let lo = ask(&p, "GET http://allowed.test/ HTTP/1.1\r\n\r\n");
        assert!(lo.starts_with("HTTP/1.1 403") && lo.contains("loopback"), "{lo}");
        let origin = ask(&p, "GET / HTTP/1.1\r\nHost: allowed.test\r\n\r\n");
        assert!(origin.starts_with("HTTP/1.1 400"), "{origin}");
        let https = ask(&p, "GET https://allowed.test/ HTTP/1.1\r\n\r\n");
        assert!(https.starts_with("HTTP/1.1 400"), "{https}");
        assert!(p.take_denied().is_empty(), "only allowlist misses are reported");
        assert!(blocked_for_sandbox("::ffff:127.0.0.1".parse().unwrap(), false));
        assert!(blocked_for_sandbox("169.254.169.254".parse().unwrap(), true));
        assert!(!blocked_for_sandbox("93.184.216.34".parse().unwrap(), false));
    }

    // GRAFT-0174 (SPEC-0006 AC84): the forwarder is spliced in before `sh -c`,
    // after every mount, and only for a sandbox without network.
    #[cfg(unix)]
    #[test]
    fn bwrap_route_runs_the_command_under_the_forwarder() {
        let p =
            Proxy::start(Allowlist::new(&hosts(&["a.test"])).unwrap(), Box::new(system_resolve), false, true).unwrap();
        let Endpoint::Unix(sock) = p.endpoint().clone() else { panic!() };
        let sock = sock.display().to_string();
        let base: Vec<String> =
            ["--ro-bind", "/", "/", "--unshare-net", "--die-with-parent", "--", "sh", "-c", "curl x"]
                .map(String::from)
                .into();
        let fwd = Some(Path::new("/opt/oxgraft"));
        assert!(bwrap_route(base.clone(), &p, None).unwrap_err().contains("forwarder"), "fails closed");
        let args = bwrap_route(base.clone(), &p, fwd).unwrap();
        let tail: Vec<&str> = args.iter().map(String::as_str).skip(5).collect();
        assert_eq!(
            tail,
            [
                "--bind",
                &sock,
                &sock,
                "--ro-bind",
                "/opt/oxgraft",
                "/opt/oxgraft",
                "--",
                "/opt/oxgraft",
                FORWARD_ARG,
                &sock,
                "--",
                "sh",
                "-c",
                "curl x"
            ]
        );
        let open: Vec<String> = base.into_iter().filter(|a| a != "--unshare-net").collect();
        assert!(bwrap_route(open, &p, fwd).is_err(), "never with the host's network");
    }
}
