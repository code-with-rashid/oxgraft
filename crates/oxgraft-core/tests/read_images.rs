//! Images in tool results (GRAFT-0181, ADR 0016, SPEC-0001 AC50-AC59): the
//! `read` tool returns image files as images when `read_images` is on, and core
//! checks them against the model and the caps, end to end with the mock.

use std::path::PathBuf;
use std::sync::Mutex;

use oxgraft_core::{Agent, AgentConfig, Answer, Available, Fixed, Profile, Session, Status, Toolkit};
use oxgraft_protocol::Event;
use oxgraft_providers::mock::{Mock, Script};
use oxgraft_seams::{Block, Completion, CompletionRequest, Message, Provider, ProviderError};
use serde_json::json;

/// A PNG header with its size (1x1 px): 24 bytes.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01";

struct Ws(PathBuf);

impl Ws {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("oxgraft-read-images-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("shot.png"), PNG).unwrap();
        Ws(dir.canonicalize().unwrap())
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn toolkit() -> Toolkit {
    let profile = Profile::from_toml(
        "name = \"test\"\n[strategies]\nedit_format = \"search_replace\"\ncontext = \"pinned_then_in_order\"\napproval = \"ordered_rules\"\nsandbox = \"none\"\n",
    )
    .unwrap();
    let available = Available {
        edit_formats: oxgraft_strategies::edit_formats(),
        contexts: oxgraft_strategies::contexts(),
        approvals: oxgraft_strategies::approvals(),
        sandboxes: oxgraft_strategies::sandboxes(),
    };
    Toolkit::assemble(profile, available).unwrap()
}

/// The mock, keeping every request it was sent.
struct Recording {
    inner: Mock,
    seen: Mutex<Vec<CompletionRequest>>,
}

impl Recording {
    fn new(script: serde_json::Value) -> Self {
        let script: Script = serde_json::from_value(script).unwrap();
        Self { inner: Mock::new(script), seen: Mutex::new(Vec::new()) }
    }
}

impl Provider for Recording {
    fn id(&self) -> &str {
        self.inner.id()
    }

    fn accepts_images(&self, model: &str) -> bool {
        self.inner.accepts_images(model)
    }

    fn complete(&self, req: &CompletionRequest) -> Result<Completion, ProviderError> {
        self.seen.lock().unwrap().push(req.clone());
        self.inner.complete(req)
    }
}

fn read(path: &str) -> serde_json::Value {
    json!({"tool_calls": [{"name": "read", "input": {"path": path}}]})
}

/// Run `task` on `session` with `read_images` set as given.
fn run(
    ws: &Ws,
    provider: &dyn Provider,
    read_images: bool,
    session: &mut Session,
    task: &str,
) -> (Status, String, Vec<Event>) {
    let toolkit = toolkit();
    let approver = Fixed(Answer::Yes);
    let mut config = AgentConfig::new("mock", ws.0.clone());
    config.read_images = read_images;
    let mut agent = Agent::new(&toolkit, provider, oxgraft_tools::builtin(), &approver, config);
    agent.sleep = |_| {};
    let mut events = Vec::new();
    let outcome = agent.run(session, task, &mut |e| events.push(e.clone()));
    (outcome.status, outcome.final_text, events)
}

fn results(events: &[Event]) -> Vec<(bool, String)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::ToolResult { ok, output, .. } => Some((*ok, output.clone())),
            _ => None,
        })
        .collect()
}

fn tool_images(session: &Session) -> usize {
    session
        .messages
        .iter()
        .flat_map(|m| &m.content)
        .map(|b| match b {
            Block::ToolResult { images, .. } => images.len(),
            _ => 0,
        })
        .sum()
}

// SPEC-0001 AC50, AC51, AC58, AC59 (GRAFT-0181): with `read_images` on, a read
// PNG reaches the model inside the tool result, is saved with the session,
// loads again, and is sent again with the next message of the session.
#[test]
fn read_images_reach_the_model_and_round_trip_with_the_session() {
    let ws = Ws::new("on");
    let provider = Recording::new(json!({"turns": [
        read("shot.png"),
        {"text": "saw {tool_images}"},
        {"text": "still {tool_images}"}
    ]}));
    let mut session = Session::new("mock", "test", &ws.0);
    let (status, text, events) = run(&ws, &provider, true, &mut session, "look at shot.png");
    assert_eq!(status, Status::Done, "{events:?}");
    assert_eq!(text, format!("saw image/png:{}", PNG.len()));
    let (ok, output) = &results(&events)[0];
    assert!(ok, "{output}");
    assert_eq!(output, "`shot.png` is an image (image/png, 24 bytes).\n[image attached: image/png, 24 bytes]");
    assert_eq!(tool_images(&session), 1);
    // The system prompt says `read` shows images only when it is on.
    let first = provider.seen.lock().unwrap()[0].system.clone();
    assert!(first.contains("IMAGES: `read` returns PNG"), "{first}");
    // Saved and loaded: the image is still there, then sent again.
    let mut loaded = Session::load(&ws.0, &session.id).unwrap();
    assert_eq!(loaded.messages, session.messages);
    let (status, text, _) = run(&ws, &provider, true, &mut loaded, "and now?");
    assert_eq!(status, Status::Done);
    assert_eq!(text, "still image/png:24", "images in history are resent each turn");
}

// SPEC-0001 AC50: off (the default), an image file is refused as binary as
// before, and the system prompt doesn't mention images.
#[test]
fn read_images_off_keeps_the_old_behaviour() {
    let ws = Ws::new("off");
    let provider = Recording::new(json!({"turns": [read("shot.png"), {"text": "saw {tool_images}"}]}));
    let mut session = Session::new("mock", "test", &ws.0);
    let (status, text, events) = run(&ws, &provider, false, &mut session, "look");
    assert_eq!(status, Status::Done);
    assert_eq!(text, "saw none");
    let (ok, output) = &results(&events)[0];
    assert!(!ok && output.contains("looks like a binary file"), "{output}");
    assert!(!provider.seen.lock().unwrap()[0].system.contains("IMAGES:"));
}

// SPEC-0001 AC53 (GRAFT-0181): a model without image support gets a text note
// naming the path, type and size, and the run goes on; the prompt doesn't
// promise images it can't see.
#[test]
fn a_text_only_model_gets_a_note_instead_of_failing() {
    let ws = Ws::new("text-only");
    let provider = Recording::new(json!({"images": false, "turns": [read("shot.png"), {"text": "saw {tool_images}"}]}));
    let mut session = Session::new("mock", "test", &ws.0);
    let (status, text, events) = run(&ws, &provider, true, &mut session, "look");
    assert_eq!(status, Status::Done, "{events:?}");
    assert_eq!(text, "saw none");
    let (ok, output) = &results(&events)[0];
    assert!(ok);
    assert_eq!(
        output,
        "`shot.png` is an image (image/png, 24 bytes).\n[image not attached (image/png, 24 bytes): mock/mock does not \
         accept image input]"
    );
    assert_eq!(tool_images(&session), 0);
    assert!(!provider.seen.lock().unwrap()[0].system.contains("IMAGES:"));
}

// SPEC-0001 AC54 (GRAFT-0181): read images share the 20 MiB per-request cap
// with every image in the history; one past it becomes a note, not a failure.
#[test]
fn read_images_past_the_total_cap_become_notes() {
    let ws = Ws::new("total");
    // The mock counts the base64 as input tokens, so the history is compacted
    // after the read: one turn writes the summary.
    let provider = Recording::new(json!({"turns": [read("shot.png"), {"text": "summary"}, {"text": "done"}]}));
    let mut session = Session::new("mock", "test", &ws.0);
    // Just under 20 MiB of images from an earlier message: 16 more bytes is over.
    let mut earlier = Message::user("look");
    let room = 20 * 1024 * 1024 - 12;
    earlier.content.push(Block::Image { media_type: "image/png".into(), data: "A".repeat(room / 3 * 4) });
    session.messages.push(earlier);
    session.messages.push(Message::assistant(vec![Block::text("ok")]));
    let (status, _, events) = run(&ws, &provider, true, &mut session, "and this one?");
    assert_eq!(status, Status::Done, "{events:?}");
    assert!(provider.seen.lock().unwrap()[1].messages.iter().all(|m| !m.has_tool_images()));
    let output = &results(&events)[0].1;
    assert!(
        output.contains("[image not attached (image/png, 24 bytes): at most") && output.contains("20 MiB"),
        "{output}"
    );
}

// SPEC-0001 AC55 (GRAFT-0181): at most 20 images in one tool-results message;
// the 21st read in a turn gets a note.
#[test]
fn read_images_past_twenty_in_one_message_become_notes() {
    let ws = Ws::new("count");
    // Different files, or the loop guard stops the repeats.
    let calls: Vec<_> = (0..21)
        .map(|i| {
            std::fs::write(ws.0.join(format!("s{i}.png")), PNG).unwrap();
            json!({"name": "read", "input": {"path": format!("s{i}.png")}})
        })
        .collect();
    let provider = Recording::new(json!({"turns": [{"tool_calls": calls}, {"text": "saw {tool_images}"}]}));
    let mut session = Session::new("mock", "test", &ws.0);
    let (status, text, events) = run(&ws, &provider, true, &mut session, "look 21 times");
    assert_eq!(status, Status::Done, "{events:?}");
    assert_eq!(text.matches("image/png:24").count(), 20, "{text}");
    let notes: Vec<_> = results(&events).into_iter().filter(|(_, o)| o.contains("not attached")).collect();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].1.contains("at most 20 images per message"));
}

// SPEC-0001 AC50 (GRAFT-0181): the `read` approval rules apply: a path they
// deny is never read, image or not.
#[test]
fn read_images_follow_the_read_approval_rules() {
    let ws = Ws::new("denied");
    std::fs::write(ws.0.join(".env"), PNG).unwrap();
    let provider = Recording::new(json!({"turns": [read(".env"), {"text": "saw {tool_images}"}]}));
    let mut session = Session::new("mock", "test", &ws.0);
    let (status, text, events) = run(&ws, &provider, true, &mut session, "look");
    assert_eq!(status, Status::Done);
    assert_eq!(text, "saw none");
    assert!(!results(&events)[0].0, "{events:?}");
}

// SPEC-0001 AC56 (GRAFT-0181): after a switch to a model that can't take
// images, read images in the history are named in text in the request (the
// session keeps them) and the run goes on, unlike images the user attached.
#[test]
fn read_images_in_history_are_named_for_a_text_only_model() {
    let ws = Ws::new("switch");
    let vision = Recording::new(json!({"turns": [read("shot.png"), {"text": "saw it"}]}));
    let mut session = Session::new("mock", "test", &ws.0);
    let (status, _, _) = run(&ws, &vision, true, &mut session, "look");
    assert_eq!(status, Status::Done);
    let text_only = Recording::new(json!({"images": false, "turns": [{"text": "now {tool_images}"}]}));
    let (status, text, events) = run(&ws, &text_only, true, &mut session, "and?");
    assert_eq!(status, Status::Done, "{events:?}");
    assert_eq!(text, "now none");
    let sent = text_only.seen.lock().unwrap()[0].messages.clone();
    let named = sent
        .iter()
        .flat_map(|m| &m.content)
        .any(|b| matches!(b, Block::ToolResult { content, .. } if content.contains("[The tool returned an image (image/png, 24 bytes); it is not shown here")));
    assert!(named, "{sent:?}");
    assert_eq!(tool_images(&session), 1, "the history keeps the image");
}

/// A PNG header of `w` x `h` pixels.
fn png(w: u32, h: u32) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    b.extend(w.to_be_bytes());
    b.extend(h.to_be_bytes());
    b
}

// Review fix C2 (iteration 337), SPEC-0001 AC83: screenshots read one per
// turn stop at 20 large ones in the request; the 21st becomes a note, so no
// request breaks the API's many-image limit.
#[test]
fn large_read_images_past_twenty_in_the_request_become_notes() {
    let ws = Ws::new("many-large");
    let mut turns: Vec<_> = (0..21)
        .map(|i| {
            std::fs::write(ws.0.join(format!("s{i}.png")), png(2560, 1600)).unwrap();
            read(&format!("s{i}.png"))
        })
        .collect();
    turns.push(json!({"text": "done"}));
    let provider = Recording::new(json!({ "turns": turns }));
    let mut session = Session::new("mock", "test", &ws.0);
    let mut requests = 0;
    let (status, _, events) = run(&ws, &provider, true, &mut session, "look 21 times");
    assert_eq!(status, Status::Done, "{events:?}");
    let notes: Vec<_> = results(&events).into_iter().filter(|(_, o)| o.contains("not attached")).collect();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].1.contains("2560x1600 px") && notes[0].1.contains("2000 px"), "{notes:?}");
    for req in provider.seen.lock().unwrap().iter() {
        let n: usize = req
            .messages
            .iter()
            .flat_map(|m| &m.content)
            .map(|b| match b {
                Block::ToolResult { images, .. } => images.len(),
                _ => 0,
            })
            .sum();
        assert!(n <= 20, "{n} images in one request");
        requests += 1;
    }
    assert_eq!(requests, 22);
}

// Review fix C2 (iteration 337), SPEC-0001 AC84: a session that already
// holds more large images than one request may carry (saved before the
// checks) sends the oldest as text with a warning; the session keeps them.
#[test]
fn a_history_over_the_image_limits_is_sent_with_old_images_named() {
    let ws = Ws::new("history-many");
    let provider = Recording::new(json!({"turns": [{"text": "saw {tool_images}"}]}));
    let mut session = Session::new("mock", "test", &ws.0);
    let shot = oxgraft_seams::ToolImage::from_bytes(&png(2560, 1600)).unwrap();
    for i in 0..21 {
        session.messages.push(Message::assistant(vec![Block::ToolUse {
            id: format!("t{i}"),
            name: "read".into(),
            input: json!({"path": format!("s{i}.png")}),
        }]));
        session.messages.push(Message {
            role: oxgraft_seams::Role::User,
            content: vec![Block::ToolResult {
                tool_use_id: format!("t{i}"),
                content: "an image".into(),
                is_error: false,
                images: vec![shot.clone()],
            }],
        });
    }
    let (status, text, events) = run(&ws, &provider, true, &mut session, "what did you see?");
    assert_eq!(status, Status::Done, "{events:?}");
    assert_eq!(text.matches("image/png").count(), 20, "{text}");
    assert!(
        events.iter().any(|e| matches!(e, Event::Warning { message } if message.contains("named in text"))),
        "{events:?}"
    );
    assert_eq!(tool_images(&session), 21, "the session keeps every image");
}

// Review fix C2 (iteration 337), SPEC-0001 AC83: a new attached image over
// 2000 px that would take the request past 20 images fails the run before
// anything is sent; a small one goes through.
#[test]
fn a_large_attached_image_past_twenty_in_the_request_fails_before_sending() {
    let ws = Ws::new("attach-many");
    let small = oxgraft_seams::ToolImage::from_bytes(&png(100, 100)).unwrap();
    let mut session = Session::new("mock", "test", &ws.0);
    for i in 0..20 {
        session.messages.push(Message::assistant(vec![Block::ToolUse {
            id: format!("t{i}"),
            name: "read".into(),
            input: json!({"path": format!("s{i}.png")}),
        }]));
        session.messages.push(Message {
            role: oxgraft_seams::Role::User,
            content: vec![Block::ToolResult {
                tool_use_id: format!("t{i}"),
                content: "an image".into(),
                is_error: false,
                images: vec![small.clone()],
            }],
        });
    }
    let provider = Recording::new(json!({"turns": [{"text": "ok"}]}));
    let toolkit = toolkit();
    let approver = Fixed(Answer::Yes);
    let agent =
        Agent::new(&toolkit, &provider, oxgraft_tools::builtin(), &approver, AgentConfig::new("mock", ws.0.clone()));
    let big = Block::Image { media_type: "image/png".into(), data: oxgraft_core::image::base64(&png(2560, 1600)) };
    let outcome = agent.run_with_images(&mut session.clone(), "look", vec![big], &mut |_| {});
    let Status::Failed(why) = &outcome.status else { panic!("{:?}", outcome.status) };
    assert!(why.contains("2560x1600 px") && why.contains("2000 px"), "{why}");
    assert!(provider.seen.lock().unwrap().is_empty(), "nothing sent");
    let fine = Block::Image { media_type: "image/png".into(), data: oxgraft_core::image::base64(&png(1600, 1000)) };
    let outcome = agent.run_with_images(&mut session, "look", vec![fine], &mut |_| {});
    assert_eq!(outcome.status, Status::Done);
}
