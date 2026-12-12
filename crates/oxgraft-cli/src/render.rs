//! Human-readable output. Assistant text goes to stdout; activity to stderr.

use oxgraft_protocol::Event;

#[derive(Debug, Default)]
pub struct Human {
    tools: std::collections::HashMap<String, String>,
    /// Text deltas have been printed for the reply in progress (ADR 0007).
    streaming: bool,
    /// Show the live "thinking" line, and how (GRAFT-0180); `None` off a terminal.
    indicator: Option<crate::indicator::Style>,
    /// When the current model request started, while it has produced no text
    /// or tool call yet: a notice printed meanwhile (a retry, a warning such as
    /// elided tool outputs) restarts the line, still counting from here.
    turn_since: Option<std::time::Instant>,
    /// Prompt-cache misses of the run so far, `(reason, harness_caused)`
    /// (GRAFT-0188): summed up after the run, never shown one by one.
    cache_misses: Vec<(String, bool)>,
}

/// Model text without terminal control sequences (GRAFT-0091, after goose 1.61
/// stripping terminal controls from assistant markdown): ESC sequences, carriage
/// returns and other control characters are dropped; newlines and tabs stay.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                // CSI `ESC [ … final`, OSC `ESC ] … BEL|ST`, or a two-character escape.
                match chars.peek() {
                    Some('[') => {
                        chars.next();
                        for n in chars.by_ref() {
                            if ('@'..='~').contains(&n) {
                                break;
                            }
                        }
                    }
                    Some(']') => {
                        chars.next();
                        while let Some(n) = chars.next() {
                            if n == '\u{7}' || (n == '\u{1b}' && chars.peek() == Some(&'\\')) {
                                if n == '\u{1b}' {
                                    chars.next();
                                }
                                break;
                            }
                        }
                    }
                    Some(_) => {
                        chars.next();
                    }
                    None => {}
                }
            }
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            // Bidi overrides could reorder what the reader sees (GRAFT-0130);
            // zero-width joiners stay, as emoji sequences need them.
            c if is_bidi_control(c) => out.push_str(&format!("\\u{{{:04x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Whether `c` is a bidirectional control (embedding, override, isolate or
/// mark), which can make text display in a different order than it runs.
fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{061c}')
}

/// Whether `c` is invisible: zero-width and formatting characters, the soft
/// hyphen, the byte order mark, and line/paragraph separators.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200d}' | '\u{2060}'..='\u{2064}' | '\u{feff}' | '\u{ad}' | '\u{2028}' | '\u{2029}')
}

/// Model-supplied text shown for the user to judge, e.g. a command in an
/// approval prompt (GRAFT-0130, after Kilo Code's escaped approval display):
/// C0 and C1 controls, DEL, bidi controls and invisible characters are shown
/// escaped (`\x1b`, `\u{202e}`), so the text can't repaint the screen, hide
/// part of itself or display in another order than it runs.
pub fn escape_for_display(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() {
            out.push_str(&format!("\\x{:02x}", c as u32));
        } else if is_bidi_control(c) || is_invisible(c) {
            out.push_str(&format!("\\u{{{:04x}}}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// [`escape_for_display`] line by line: line breaks are kept, every other
/// control character is escaped. For messages that may carry
/// repository-sourced text (paths, config values, descriptions) and may span
/// lines (review fix, SPEC-0004 AC56).
pub fn escape_lines(text: &str) -> String {
    text.split('\n').map(|l| escape_for_display(l.strip_suffix('\r').unwrap_or(l))).collect::<Vec<_>>().join("\n")
}

/// Print `oxgraft: warning: <message>` on stderr, escaped with
/// [`escape_lines`]: a warning can echo repository text (SPEC-0004 AC56).
pub fn warn(message: impl std::fmt::Display) {
    eprintln!("oxgraft: warning: {}", escape_lines(&message.to_string()));
}

fn one_line(s: &str, max: usize) -> String {
    let cleaned = escape_for_display(&plain(s).replace('\t', " "));
    let line = cleaned.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    if line.chars().count() > max {
        format!("{}…", line.chars().take(max).collect::<String>())
    } else {
        line.to_string()
    }
}

impl Human {
    /// A renderer that shows the live "thinking" line in `style` (GRAFT-0180).
    pub fn with_indicator(style: Option<crate::indicator::Style>) -> Self {
        Human {
            tools: Default::default(),
            streaming: false,
            indicator: style,
            turn_since: None,
            cache_misses: Vec::new(),
        }
    }

    pub fn event(&mut self, event: &Event) {
        // Erase the "thinking" line before anything else is printed (GRAFT-0080, GRAFT-0180).
        if self.indicator.is_some() {
            crate::indicator::clear();
        }
        if let Event::TurnStarted { .. } = event {
            let now = std::time::Instant::now();
            self.turn_since = Some(now);
            if let Some(style) = self.indicator {
                crate::indicator::start(style, now);
            }
            return;
        }
        // The model answered (or the run ended): no longer waiting.
        if matches!(
            event,
            Event::TextDelta { .. }
                | Event::Message { .. }
                | Event::ToolCall { .. }
                | Event::ToolResult { .. }
                | Event::ApprovalRequested { .. }
                | Event::SessionFinished { .. }
        ) {
            self.turn_since = None;
        }
        self.print(event);
        // Anything else printed while the request is still waiting (a retry, a
        // warning before the request) erased the line: draw it again, counting
        // from the request's start (SPEC-0004 AC44).
        if let (Some(style), Some(since)) = (self.indicator, self.turn_since) {
            crate::indicator::start(style, since);
        }
    }

    fn print(&mut self, event: &Event) {
        // Through `stdout` (GRAFT-0216): a full or closed pipe never panics.
        use crate::stdout;
        if self.streaming && !matches!(event, Event::TextDelta { .. }) {
            // End the streamed line before anything else is printed.
            stdout::print("\n");
            self.streaming = false;
            if matches!(event, Event::Message { .. }) {
                return; // already shown as it streamed
            }
        }
        match event {
            Event::TextDelta { text } => {
                if !self.streaming {
                    stdout::print("\n");
                    self.streaming = true;
                }
                stdout::print(&plain(text));
            }
            Event::Message { text, .. } => stdout::line(&format!("\n{}", plain(text.trim()))),
            Event::ToolCall { id, tool, input } => {
                let arg = ["path", "command", "pattern"]
                    .iter()
                    .find_map(|k| input.get(k).and_then(|v| v.as_str()))
                    .unwrap_or("");
                eprintln!("  → {} {}", escape_for_display(tool), one_line(arg, 100));
                self.tools.insert(id.clone(), tool.clone());
            }
            Event::ToolResult { ok, output, .. } => {
                if !ok {
                    eprintln!("    ✗ {}", one_line(output, 160));
                }
            }
            Event::Retrying { attempt, wait_ms, message } => {
                eprintln!("  … retry {attempt} in {:.1}s: {}", *wait_ms as f64 / 1000.0, one_line(message, 120));
            }
            // Warnings can quote model text (an unknown tool's name) or
            // repository text: escaped like every prompt (SPEC-0004 AC79).
            Event::Warning { message } => eprintln!("  ! {}", escape_lines(message).replace('\n', "\n    ")),
            // GRAFT-0200: say which model took over, and for how long the other rests.
            Event::ProviderFallback { from, to, reason, rest_secs } => eprintln!(
                "  … {} failed ({}); continuing on {} ({} rests {})",
                escape_for_display(from),
                escape_for_display(reason),
                escape_for_display(to),
                escape_for_display(from),
                rest_duration(*rest_secs)
            ),
            // GRAFT-0179: say why the model keeps going after "done".
            Event::FinishChecklist { .. } => eprintln!("  · files changed: asking the model to check its work once"),
            // GRAFT-0191: the answer that follows is a wrap-up, not a finish.
            Event::WrapUp { limit } => eprintln!(
                "  · {} reached: asking the model for a short wrap-up (no tools run)",
                if limit == "max_turns" { "turn limit" } else { "token budget" }
            ),
            Event::InstructionsUpdated { files, added, removed } => eprintln!(
                "  · instructions changed ({}: +{added} -{removed}); the diff goes with this message",
                escape_for_display(&files.join(", "))
            ),
            // GRAFT-0163: one line per criterion, so a person sees why "done" was refused.
            Event::RubricGraded { round, passed, criteria, error } => {
                let met = criteria.iter().filter(|c| c.pass).count();
                match error {
                    Some(e) => eprintln!("  rubric round {round}: {}", one_line(e, 160)),
                    None => eprintln!(
                        "  rubric round {round}: {met}/{} criteria met{}",
                        criteria.len(),
                        if *passed { "" } else { "; sending failures back" }
                    ),
                }
                for c in criteria.iter().filter(|c| !c.pass) {
                    eprintln!("    ✗ {}: {}", one_line(&c.criterion, 80), one_line(&c.reason, 120));
                }
            }
            Event::CacheMiss { reason, harness_caused, .. } => {
                self.cache_misses.push((reason.clone(), *harness_caused))
            }
            Event::SessionFinished { ok, reason, turns, input_tokens, output_tokens, cached_input_tokens } => {
                let status = if *ok {
                    "done".to_string()
                } else {
                    format!("stopped: {}", escape_lines(reason.as_deref().unwrap_or("?")))
                };
                let cached =
                    if *cached_input_tokens > 0 { format!(" ({cached_input_tokens} cached)") } else { String::new() };
                eprintln!("\n[{status} · {turns} turns · {input_tokens} in{cached} / {output_tokens} out tokens]");
                if let Some(line) = cache_summary(&std::mem::take(&mut self.cache_misses)) {
                    eprintln!("{line}");
                }
                if let Some(hint) = reason.as_deref().and_then(failure_hint) {
                    eprintln!("hint: {hint}");
                }
            }
            _ => {}
        }
    }
}

/// `45 s`, `5 min`, `6 h` (GRAFT-0200).
fn rest_duration(secs: u64) -> String {
    match secs {
        0..120 => format!("{secs} s"),
        120..7200 => format!("{} min", secs.div_ceil(60)),
        _ => format!("{} h", secs.div_ceil(3600)),
    }
}

/// One line about the run's prompt-cache misses (GRAFT-0188), if any: how
/// many, why, and how many Oxgraft caused.
fn cache_summary(misses: &[(String, bool)]) -> Option<String> {
    if misses.is_empty() {
        return None;
    }
    let mut reasons: Vec<(&str, usize)> = Vec::new();
    for (reason, _) in misses {
        match reasons.iter_mut().find(|(r, _)| r == reason) {
            Some((_, n)) => *n += 1,
            None => reasons.push((reason, 1)),
        }
    }
    let why: Vec<String> =
        reasons.iter().map(|(r, n)| if *n > 1 { format!("{r} x{n}") } else { r.to_string() }).collect();
    let ours = misses.iter().filter(|(_, h)| *h).count();
    let caused =
        if ours > 0 { format!("; {ours} caused by Oxgraft changing the cached prefix") } else { String::new() };
    Some(format!("prompt cache missed {} time(s): {}{caused}", misses.len(), why.join(", ")))
}

impl Drop for Human {
    fn drop(&mut self) {
        // Never leave the line behind (e.g. a run that ends without a final event).
        if self.indicator.is_some() {
            crate::indicator::clear();
        }
    }
}

/// A likely fix for a provider failure, from its message.
pub fn failure_hint(reason: &str) -> Option<String> {
    let r = reason.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| r.contains(n));
    if has(&[
        "does not support tools",
        "tool use is not supported",
        "tools are not supported",
        "function calling is not",
    ]) {
        return Some(
            "this model can't call tools, which Oxgraft needs; pick a tool-calling model (`oxgraft doctor --live` checks)"
                .into(),
        );
    }
    if let Some(hint) = auth_hint(reason) {
        return Some(hint);
    }
    let hint = if has(&["http 404", "model not found", "not_found_error", "no such model", "does not exist"]) {
        "the model name wasn't found; check it with the provider (`oxgraft models` shows the format; `ollama list` for Ollama)"
    } else if has(&[
        "connection refused",
        "network error calling http://localhost",
        "network error calling http://127.0.0.1",
    ]) {
        "nothing answered on the local server; is it running (`ollama serve`, LM Studio's server)?"
    } else if r.contains(oxgraft_core::context::FIXED_PART_MARKER) {
        // GRAFT-0224: what doesn't fit is what compaction can't shrink.
        "the system prompt and tool definitions don't fit the model's window, and compacting can't shrink them: \
         use a model or server setting with a larger window (Ollama: `OLLAMA_CONTEXT_LENGTH`), turn off or defer \
         MCP servers (`defer_mcp_tools = true`), or shorten the instruction files named above; a lower \
         `context_window` won't help"
    } else if has(&["context length", "context window", "maximum context", "prompt is too long", "too many tokens"]) {
        "the conversation is larger than the model's window; set `context_window` lower so Oxgraft compacts earlier"
    } else if has(&["http 429", "rate limit", "overloaded"]) {
        "the provider is rate-limiting or overloaded; wait, then `oxgraft run --resume last \"continue\"`"
    } else {
        return None;
    };
    Some(hint.into())
}

/// The hint for a request the provider refused (GRAFT-0223, SPEC-0001
/// AC161, AC162): a rejected key (HTTP 401, `authentication_error`, key
/// wording) is told apart from a refusal (HTTP 403, `permission_error`,
/// `PERMISSION_DENIED`) of a request whose key was accepted or not needed,
/// and a provider that sends no key is never told its key was rejected.
fn auth_hint(reason: &str) -> Option<String> {
    let r = reason.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| r.contains(n));
    let status = http_status(&r);
    // `ollama: HTTP 403: …`: the provider id the error starts with.
    let provider = reason.split_once(": ").map(|(p, _)| p.trim()).unwrap_or_default();
    let keyless = oxgraft_providers::openai::PRESETS.iter().any(|p| p.id == provider && p.key_env.is_none());
    let key_words = has(&[
        "invalid x-api-key",
        "invalid api key",
        "incorrect api key",
        "invalid_api_key",
        "api key not valid",
        "api_key_invalid",
        "authentication_error",
    ]);
    let refusal_words = has(&["permission_error", "permission_denied", "accessdenied", "forbidden"]);
    // The words count only where the status doesn't decide: a 401 is a key
    // problem, a 403 a refusal unless its text names the key.
    let rejected_key = match status {
        Some(401) => true,
        Some(403) => key_words,
        Some(_) => false,
        None => key_words || (r.contains("unauthorized") && !refusal_words),
    };
    if rejected_key {
        return Some(if keyless {
            format!(
                "the server asked for credentials, but `{provider}` sends no API key; if it sits behind a proxy or \
                 gateway that wants one, give it with `headers_command` for this provider"
            )
        } else {
            "the API key was rejected; check the key env var for this provider (`oxgraft models` lists them)".into()
        });
    }
    if status != Some(403) && !(status.is_none() && refusal_words) {
        return None;
    }
    let kind = error_type_in(reason).map(|k| format!(", {k}")).unwrap_or_default();
    Some(if keyless {
        format!(
            "the server refused this request (HTTP 403{kind}); `{provider}` sends no API key, so this is not a key \
             problem: look for a proxy, firewall or gateway policy in front of the server, or a region or IP block"
        )
    } else {
        format!(
            "the provider refused this request (HTTP 403{kind}), which is not how a rejected key is answered (that is \
             401): access to this model, a region or IP block, or a gateway or account policy; the provider's \
             message above says which"
        )
    })
}

/// The first `http NNN` status in a lower-cased failure reason.
fn http_status(r: &str) -> Option<u16> {
    r.match_indices("http ").find_map(|(i, _)| {
        let digits = r.get(i + 5..i + 8)?;
        let after = r[i + 8..].chars().next();
        (digits.bytes().all(|b| b.is_ascii_digit()) && !after.is_some_and(|c| c.is_ascii_digit()))
            .then(|| digits.parse().ok())
            .flatten()
    })
}

/// The provider's error type a refused request's message carries
/// (`… (error type: permission_error)`, added by the providers).
fn error_type_in(reason: &str) -> Option<&str> {
    let start = reason.find("(error type: ")? + "(error type: ".len();
    let rest = &reason[start..];
    Some(&rest[..rest.find(')')?])
}

pub fn models() {
    println!("Model strings are provider/model. Credentials come from environment variables.\n");
    println!("{:<12} {:<34} {:<26} EXAMPLE", "PROVIDER", "BASE URL (override env)", "API KEY ENV");
    println!(
        "{:<12} {:<34} {:<26} anthropic/{}",
        "anthropic",
        "https://api.anthropic.com",
        "ANTHROPIC_API_KEY",
        oxgraft_providers::anthropic::DEFAULT_MODEL
    );
    println!(
        "{:<12} {:<34} {:<26} {}",
        "bedrock",
        "AWS_ENDPOINT_URL_BEDROCK_RUNTIME",
        "AWS_ACCESS_KEY_ID (*)",
        oxgraft_providers::bedrock::EXAMPLE
    );
    println!(
        "{:<12} {:<34} {:<26} {}",
        "vertex",
        "ANTHROPIC_VERTEX_BASE_URL",
        "GOOGLE_OAUTH_ACCESS_TOKEN (†)",
        oxgraft_providers::vertex::EXAMPLE
    );
    for p in oxgraft_providers::openai::PRESETS {
        println!("{:<12} {:<34} {:<26} {}", p.id, p.base_env, p.key_env.unwrap_or("(none, local)"), p.example);
    }
    println!(
        "\n(*) bedrock: AWS_ACCESS_KEY_ID + AWS_SECRET_ACCESS_KEY (+ AWS_SESSION_TOKEN), or a Bedrock API key in \
         AWS_BEARER_TOKEN_BEDROCK, else the static keys of profile AWS_PROFILE (or AWS_DEFAULT_PROFILE, else \
         `default`) in ~/.aws/credentials or ~/.aws/config; region from AWS_REGION or the profile. SSO and assumed roles: export them first with \
         `eval \"$(aws configure export-credentials --format env)\"`."
    );
    println!(
        "(†) vertex: ANTHROPIC_VERTEX_PROJECT_ID and CLOUD_ML_REGION (`global` or e.g. `us-east5`); the token comes \
         from GOOGLE_OAUTH_ACCESS_TOKEN or VERTEX_ACCESS_TOKEN, else application-default credentials \
         (GOOGLE_APPLICATION_CREDENTIALS or `gcloud auth application-default login`; user credentials only), else \
         `gcloud auth print-access-token`."
    );
    println!("{:<12} {:<34} {:<26} mock:tests/fixtures/hello.json", "mock", "-", "-");
    println!("\nShort names:");
    for (alias, full) in oxgraft_providers::ALIASES {
        println!("  {alias:<8} {full}");
    }
    println!("\nSet a default in .oxgraft/config.toml or ~/.config/oxgraft/config.toml:  model = \"provider/model\"");
}

pub fn strategies(json: bool) -> Result<(), String> {
    let catalog = oxgraft_strategies::catalog();
    if json {
        println!("{}", serde_json::to_string_pretty(&catalog).map_err(|e| e.to_string())?);
        return Ok(());
    }
    println!("{:<12} {:<22} {:<11} {:<10} SUMMARY", "SEAM", "ID", "ORIGIN", "DONOR");
    for s in catalog {
        let origin = serde_json::to_value(s.provenance.origin).map_err(|e| e.to_string())?;
        println!(
            "{:<12} {:<22} {:<11} {:<10} {}",
            s.seam.as_str(),
            s.id,
            origin.as_str().unwrap_or("?"),
            s.provenance.harness.unwrap_or("-"),
            s.summary
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::failure_hint;

    // SPEC-0004 AC56: multi-line messages keep their line breaks; every other
    // control character, a lone carriage return included, is escaped.
    #[test]
    fn messages_are_escaped_line_by_line() {
        use super::escape_lines as e;
        assert_eq!(e("one\ntwo"), "one\ntwo");
        assert_eq!(e("a\u{1b}]52;c;x\u{7}b\r\nc\rd"), "a\\x1b]52;c;x\\x07b\nc\\x0dd");
        assert_eq!(e(""), "");
    }

    // GRAFT-0130
    #[test]
    fn hidden_characters_are_escaped_for_display() {
        use super::escape_for_display as e;
        let cases = [
            ("ls -la", "ls -la"),
            ("echo safe\r\u{1b}[2Kecho evil", r"echo safe\x0d\x1b[2Kecho evil"),
            ("a\tb\nc\u{0}d\u{7f}", r"a\x09b\x0ac\x00d\x7f"),
            ("c1\u{85}\u{9b}", r"c1\x85\x9b"),
            ("rm \u{202e}fdp.exe", r"rm \u{202e}fdp.exe"),
            ("\u{202a}\u{202b}\u{202c}\u{202d}", r"\u{202a}\u{202b}\u{202c}\u{202d}"),
            ("\u{2066}\u{2067}\u{2068}\u{2069}", r"\u{2066}\u{2067}\u{2068}\u{2069}"),
            ("\u{200e}\u{200f}\u{61c}", r"\u{200e}\u{200f}\u{061c}"),
            ("z\u{200b}\u{200c}\u{200d}w", r"z\u{200b}\u{200c}\u{200d}w"),
            ("\u{2060}\u{2061}\u{2062}\u{2063}\u{2064}", r"\u{2060}\u{2061}\u{2062}\u{2063}\u{2064}"),
            ("\u{feff}soft\u{ad}hy", r"\u{feff}soft\u{00ad}hy"),
            ("l\u{2028}p\u{2029}", r"l\u{2028}p\u{2029}"),
            ("café 日本 ✓", "café 日本 ✓"),
        ];
        for (input, want) in cases {
            assert_eq!(e(input), want, "{input:?}");
        }
        assert_eq!(super::one_line("run \u{202e}x\u{1b}[31m", 100), r"run \u{202e}x");
    }

    // GRAFT-0188, SPEC-0001 AC107: cache misses are summed up once per run, not shown one by one.
    #[test]
    fn cache_misses_are_summed_up() {
        assert_eq!(super::cache_summary(&[]), None);
        let misses = [("system_changed".to_string(), true), ("expired".into(), false), ("system_changed".into(), true)];
        assert_eq!(
            super::cache_summary(&misses).unwrap(),
            "prompt cache missed 3 time(s): system_changed x2, expired; 2 caused by Oxgraft changing the cached prefix"
        );
        assert_eq!(super::cache_summary(&misses[1..2]).unwrap(), "prompt cache missed 1 time(s): expired");
        let mut human = super::Human::default();
        human.print(&oxgraft_protocol::Event::CacheMiss {
            reason: "expired".into(),
            harness_caused: false,
            expected_tokens: 5000,
            cached_tokens: 0,
            detail: String::new(),
        });
        assert_eq!(human.cache_misses, [("expired".to_string(), false)]);
        human.print(&oxgraft_protocol::Event::finished(true));
        assert!(human.cache_misses.is_empty(), "reset after the summary");
    }

    #[test]
    fn terminal_controls_are_stripped() {
        use super::plain;
        assert_eq!(plain("a\u{1b}[2Jb\u{1b}[31mc\u{1b}[0m"), "abc");
        assert_eq!(plain("x\u{1b}]0;title\u{7}y"), "xy");
        assert_eq!(plain("x\u{1b}]8;;http://e\u{1b}\\link\u{1b}]8;;\u{1b}\\y"), "xlinky");
        assert_eq!(plain("over\rwrite\u{8}\u{7}"), "overwrite");
        assert_eq!(plain("keep\n\tlines"), "keep\n\tlines");
        assert_eq!(plain("a\u{202e}b\u{200d}c"), "a\\u{202e}b\u{200d}c");
    }

    #[test]
    fn hints_for_common_provider_failures() {
        let cases = [
            ("ollama: HTTP 400: registry.ollama.ai/library/gemma does not support tools", "can't call tools"),
            ("anthropic: HTTP 401: invalid x-api-key", "API key"),
            ("openai: HTTP 404: The model `gpt-x` does not exist", "model name"),
            (
                "ollama: network error calling http://localhost:11434/v1/chat/completions: Connection refused",
                "local server",
            ),
            ("anthropic: HTTP 400: prompt is too long: 210000 tokens", "context_window"),
            ("anthropic: HTTP 529: Overloaded", "rate-limiting"),
        ];
        for (reason, expect) in cases {
            assert!(failure_hint(reason).is_some_and(|h| h.contains(expect)), "{reason}");
        }
        assert!(failure_hint("reached max turns (50)").is_none());
    }

    // SPEC-0001 AC161, AC162 (GRAFT-0223): one case per cause, each with the
    // message a provider gives (AC160); no case gets a wrong hint.
    #[test]
    fn refusals_are_told_apart_from_rejected_keys() {
        let key = "the API key was rejected";
        let hint = |reason: &str| failure_hint(reason).unwrap_or_else(|| panic!("no hint for {reason}"));
        // A rejected key, however it is said.
        for reason in [
            "anthropic: HTTP 401: invalid x-api-key (error type: authentication_error)",
            "openai: HTTP 401: Incorrect API key provided (error type: invalid_api_key)",
            "anthropic: stream error: bad key (error type: authentication_error)",
            "gemini: HTTP 403: API key not valid. Please pass a valid API key.",
            "openrouter: Unauthorized",
        ] {
            assert!(hint(reason).contains(key), "{reason}: {}", hint(reason));
        }
        // A refusal: the key was accepted, or never needed.
        for (reason, kind) in [
            ("anthropic: HTTP 403: no access to this model (error type: permission_error)", "permission_error"),
            ("anthropic: stream error: no access (error type: permission_error)", "permission_error"),
            ("gemini: HTTP 403: denied (error type: PERMISSION_DENIED)", "PERMISSION_DENIED"),
            ("openai: HTTP 403: Forbidden by gateway policy", ""),
            ("openai: HTTP 403: Unauthorized region", ""),
        ] {
            let h = hint(reason);
            assert!(!h.contains(key) && h.contains("refused this request") && h.contains(kind), "{reason}: {h}");
            assert!(h.contains("region or IP block"), "{reason}: {h}");
        }
        // A provider that sends no key is never told its key was rejected.
        let region = hint("ollama: HTTP 403: Access denied: requests from your region are not allowed.");
        assert!(!region.contains(key) && region.contains("`ollama` sends no API key"), "{region}");
        let asked = hint("lmstudio: HTTP 401: Unauthorized");
        assert!(!asked.contains(key) && asked.contains("headers_command"), "{asked}");
        // Other failures are untouched.
        assert!(failure_hint("openai: HTTP 400: bad request").is_none());
        assert!(hint("openai: HTTP 404: The model `gpt-x` does not exist").contains("model name"));
        assert_eq!(super::http_status("x: http 4031: y http 403: z"), Some(403));
    }

    // SPEC-0006 AC439 (GRAFT-0224): an overflow that names the part compaction
    // can't shrink gets advice that can help; other overflows keep theirs.
    #[test]
    fn overflows_of_the_fixed_part_get_their_own_hint() {
        let reason = format!(
            "ollama: HTTP 400: This model's maximum context length is 8192 tokens; not compacted, as there is \
             nothing to compact yet: the request is ~9000 tokens, {}; largest parts: MCP server `big` ~7000 tokens",
            oxgraft_core::context::FIXED_PART_MARKER
        );
        let hint = failure_hint(&reason).unwrap();
        assert!(hint.contains("defer_mcp_tools") && hint.contains("OLLAMA_CONTEXT_LENGTH"), "{hint}");
        assert!(hint.contains("won't help") && !hint.contains("so Oxgraft compacts earlier"), "{hint}");
        let plain = failure_hint("anthropic: HTTP 400: prompt is too long: 210000 tokens").unwrap();
        assert!(plain.contains("set `context_window` lower"), "{plain}");
    }

    // SPEC-0004 AC44 (review fix M3, iteration 333): a notice printed while a
    // request is still waiting (the elided-outputs warning comes right after
    // `TurnStarted`, a retry) erases the line and then draws it again; once
    // the model answers, nothing redraws it until the next turn.
    #[test]
    fn notices_before_the_reply_keep_the_thinking_line() {
        use crate::indicator::{Style, testing};
        use oxgraft_protocol::{Event, Role};
        let _serial = testing::serial();
        let mut human = super::Human::with_indicator(Some(Style::Plain));
        human.event(&Event::TurnStarted { turn: 1 });
        assert!(testing::take().contains("thinking…"), "drawn at the start");
        human.event(&Event::Warning { message: "elided 3 older tool outputs".into() });
        let out = testing::take();
        assert!(out.starts_with(crate::indicator::ERASE) && out.contains("thinking…"), "{out:?}");
        assert!(testing::waiting(), "still waiting for the reply");
        human.event(&Event::Retrying { attempt: 1, wait_ms: 10, message: "429".into() });
        assert!(testing::take().contains("thinking…") && testing::waiting());
        human.event(&Event::Message { role: Role::Assistant, text: "hi".into() });
        human.event(&Event::Warning { message: "after the reply".into() });
        assert!(!testing::waiting(), "the reply ended the wait");
        assert!(!testing::take().contains("thinking…"));
        drop(human);
    }

    // GRAFT-0200: rests read in the largest unit that fits.
    #[test]
    fn rests_are_shown_in_readable_units() {
        assert_eq!(super::rest_duration(60), "60 s");
        assert_eq!(super::rest_duration(300), "5 min");
        assert_eq!(super::rest_duration(6 * 3600), "6 h");
    }
}
