//! A tiny language server for tests and `oxgraft __lsp-fixture` (GRAFT-0165).
//!
//! After `initialized` it asks the client for `workspace/configuration` and
//! publishes nothing until that is answered. For an opened or changed file it
//! publishes an empty list first, then, 50 ms later, one diagnostic per line
//! containing `ERROR:` (severity 1, code `E1`) or `WARN:` (severity 2). A file
//! containing `HANG` gets no diagnostics at all.
//!
//! With `OXGRAFT_LSP_FIXTURE_PIDFILE` set it writes its process id there; on
//! Unix, with `OXGRAFT_LSP_FIXTURE_CHILD` set too, it also starts a `sleep`
//! child and writes that id on the next line (to check the whole tree is stopped).

use std::io::{BufRead, Write};

use serde_json::{Value, json};

use super::framing::{read_message, write_message};

/// Serve on stdin/stdout until `exit` or end of input.
pub fn serve_fixture() {
    let pids = std::process::id().to_string();
    #[cfg(unix)]
    let (pids, _child) = match std::env::var_os("OXGRAFT_LSP_FIXTURE_CHILD")
        .and_then(|_| std::process::Command::new("sleep").arg("300").spawn().ok())
    {
        Some(child) => (format!("{pids}\n{}", child.id()), Some(child)),
        None => (pids, None),
    };
    if let Some(file) = std::env::var_os("OXGRAFT_LSP_FIXTURE_PIDFILE") {
        let _ = std::fs::write(file, &pids);
    }
    serve(std::io::stdin().lock(), std::io::stdout());
}

/// Serve one client over `input`/`output`.
pub fn serve(mut input: impl BufRead, mut output: impl Write) {
    let mut configured = false;
    let mut pending: Vec<(Value, Value, String)> = Vec::new();
    while let Ok(Some(msg)) = read_message(&mut input) {
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let id = msg.get("id").cloned();
        match method {
            "initialize" => {
                let result = json!({"capabilities": {"textDocumentSync": 1}, "serverInfo": {"name": "fixture"}});
                let _ = write_message(&mut output, &json!({"jsonrpc": "2.0", "id": id, "result": result}));
            }
            "initialized" => {
                let ask = json!({"jsonrpc": "2.0", "id": "cfg-1", "method": "workspace/configuration",
                    "params": {"items": [{"section": "fixture"}]}});
                let _ = write_message(&mut output, &ask);
            }
            "shutdown" => {
                let _ = write_message(&mut output, &json!({"jsonrpc": "2.0", "id": id, "result": null}));
            }
            "exit" => return,
            "textDocument/didOpen" | "textDocument/didChange" => {
                let doc = msg.pointer("/params/textDocument").cloned().unwrap_or_default();
                let text = msg
                    .pointer("/params/textDocument/text")
                    .or_else(|| msg.pointer("/params/contentChanges/0/text"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                pending.push((doc["uri"].clone(), doc["version"].clone(), text));
            }
            "" if id == Some(json!("cfg-1")) => configured = msg.get("result").is_some_and(Value::is_array),
            _ => {}
        }
        if configured {
            for (uri, version, text) in pending.drain(..) {
                publish(&mut output, &uri, &version, &text);
            }
        }
    }
}

fn publish(output: &mut impl Write, uri: &Value, version: &Value, text: &str) {
    if text.contains("HANG") {
        return;
    }
    let send = |output: &mut dyn Write, diagnostics: Vec<Value>| {
        let mut out = output;
        let params = json!({"uri": uri, "version": version, "diagnostics": diagnostics});
        let _ = write_message(
            &mut out,
            &json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": params}),
        );
    };
    send(output, Vec::new());
    std::thread::sleep(std::time::Duration::from_millis(50));
    let mut found = Vec::new();
    for (line, content) in text.lines().enumerate() {
        for (marker, severity) in [("ERROR:", 1), ("WARN:", 2)] {
            if let Some(col) = content.find(marker) {
                let message = content[col + marker.len()..].trim();
                let start = json!({"line": line, "character": col});
                let mut d = json!({"range": {"start": start, "end": start}, "severity": severity,
                    "source": "fixture", "message": message});
                if severity == 1 {
                    d["code"] = json!("E1");
                }
                found.push(d);
            }
        }
    }
    send(output, found);
}
