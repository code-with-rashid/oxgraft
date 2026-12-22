//! The 2026-12-12 watch round's reproductions of GRAFT-0221, GRAFT-0223 and
//! GRAFT-0224, end to end: `oxgraft run -m ollama/test "hi"` against a local
//! fake OpenAI-compatible server, what it was sent and the hint the run ends with.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

struct Ws(PathBuf);

impl Ws {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("oxgraft-first-run-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Ws(dir)
    }

    /// `oxgraft run -m ollama/test hi` (human output) against `base`.
    fn run_ollama(&self, base: &str) -> Output {
        self.run_ollama_with(base, "")
    }

    /// [`Ws::run_ollama`] with `config` as the user config.
    fn run_ollama_with(&self, base: &str, config: &str) -> Output {
        let dir = self.0.join("user-config");
        std::fs::create_dir_all(dir.join("oxgraft")).unwrap();
        std::fs::write(dir.join("oxgraft/config.toml"), config).unwrap();
        Command::new(env!("CARGO_BIN_EXE_oxgraft"))
            .args(["run", "--model", "ollama/test", "hi"])
            .current_dir(&self.0)
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("ANTHROPIC_AUTH_TOKEN")
            .env_remove("OXGRAFT_MODEL")
            .env("OLLAMA_BASE_URL", base)
            .env("XDG_CONFIG_HOME", &dir)
            .env("APPDATA", &dir)
            .env("OXGRAFT_DATA_DIR", self.0.with_extension("data"))
            .output()
            .unwrap()
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        let _ = std::fs::remove_dir_all(self.0.with_extension("data"));
    }
}

/// The request bodies a fake server was sent.
type Served = Arc<Mutex<Vec<String>>>;

/// A server answering every request with `status` and `body`; the base URL
/// and the request bodies served.
fn serve(status: u16, body: &'static str) -> (String, Served) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let served: Served = Arc::default();
    let bodies = served.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut len = 0usize;
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim_end().is_empty() {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let mut request = vec![0u8; len];
            let _ = reader.read_exact(&mut request);
            bodies.lock().unwrap().push(String::from_utf8_lossy(&request).into_owned());
            let _ = write!(
                stream,
                "HTTP/1.1 {status} ERR\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (format!("http://{addr}/v1"), served)
}

fn hint(out: &Output) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr);
    stderr.lines().find_map(|l| l.strip_prefix("hint: ")).unwrap_or_else(|| panic!("no hint: {stderr}")).to_string()
}

// SPEC-0001 AC162 (GRAFT-0223): a region block from a provider that sends no
// key ends with a refusal hint, never "the API key was rejected".
#[test]
fn a_refused_request_to_ollama_is_not_blamed_on_a_key() {
    let ws = Ws::new("region");
    let (base, served) = serve(403, "Access denied: requests from your region are not allowed.");
    let out = ws.run_ollama(&base);
    assert_eq!(out.status.code(), Some(1), "{}", String::from_utf8_lossy(&out.stderr));
    let hint = hint(&out);
    assert!(!hint.contains("API key was rejected"), "{hint}");
    assert!(hint.contains("refused this request (HTTP 403)") && hint.contains("`ollama` sends no API key"), "{hint}");
    assert_eq!(served.lock().unwrap().len(), 1, "a refusal is not retried");
}

// SPEC-0006 AC438, AC439 (GRAFT-0224): an overflow on the first turn sends no
// summary request and no retry, and the hint no longer advises a lower
// `context_window`. With streaming off that is one request; with it on, the
// provider's existing plain re-send of a 400 before the stream starts (for
// servers that reject streaming) makes it two identical ones.
#[test]
fn a_first_turn_overflow_sends_no_summary_and_names_the_parts() {
    const TOO_LONG: &str = "This model's maximum context length is 8192 tokens. However, you requested 9000 tokens. \
                            Please reduce the length of the messages.";
    for (config, requests) in [("stream = false\n", 1), ("", 2)] {
        let ws = Ws::new("overflow");
        let (base, served) = serve(400, TOO_LONG);
        let out = ws.run_ollama_with(&base, config);
        let stderr = String::from_utf8_lossy(&out.stderr).to_string();
        assert_eq!(out.status.code(), Some(1), "{stderr}");
        let bodies = served.lock().unwrap().clone();
        assert_eq!(bodies.len(), requests, "{config:?}: {stderr}");
        let first: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
        for body in &bodies {
            let body: serde_json::Value = serde_json::from_str(body).unwrap();
            assert_eq!(body["messages"], first["messages"], "the same request, never a summary request");
        }
        assert!(
            stderr.contains("nothing to compact yet") && stderr.contains("built-in and custom tools ("),
            "{stderr}"
        );
        assert!(
            !stderr.contains("compacting and retrying") && !stderr.contains("context compaction failed"),
            "{stderr}"
        );
        let hint = hint(&out);
        assert!(hint.contains("defer_mcp_tools") && !hint.contains("so Oxgraft compacts earlier"), "{hint}");
    }
}

// SPEC-0003 AC182 (GRAFT-0221): a git repository with `AGENTS.md` and
// `CLAUDE.md -> AGENTS.md` sends the instructions once, under `AGENTS.md`,
// saying `CLAUDE.md` reaches the same file.
#[cfg(unix)]
#[test]
fn a_symlinked_claude_md_is_sent_once() {
    let ws = Ws::new("symlink");
    let git = |args: &[&str]| {
        let ok = Command::new("git").args(args).current_dir(&ws.0).output().is_ok_and(|o| o.status.success());
        assert!(ok, "git {args:?}");
    };
    git(&["init", "-q"]);
    std::fs::write(ws.0.join("AGENTS.md"), "Always run the MARKER-42 check.\n").unwrap();
    std::os::unix::fs::symlink("AGENTS.md", ws.0.join("CLAUDE.md")).unwrap();
    let (base, served) = serve(200, r#"{"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}]}"#);
    let out = ws.run_ollama_with(&base, "stream = false\n");
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let body: serde_json::Value = serde_json::from_str(&served.lock().unwrap()[0]).unwrap();
    let system = body["messages"][0]["content"].as_str().unwrap();
    assert_eq!(system.matches("MARKER-42").count(), 1, "{system}");
    assert!(system.contains("<file path=\"AGENTS.md\" also=\"CLAUDE.md\">"), "{system}");
}
