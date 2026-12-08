//! The live "thinking" status line (GRAFT-0180, after Codex's "Working (12s • esc
//! to interrupt)" line; clean-room, behaviour only). While the model has not
//! produced visible text or a tool call (waiting for the first token, or
//! streaming reasoning), one line on stderr shows how long it has been and how
//! to interrupt; it is redrawn in place at most four times a second and erased
//! before anything else is printed.
//!
//! [`Status`] is a pure state machine (times are passed in) so it can be tested;
//! the functions below drive one process-wide instance and a ticker thread. The
//! line is only ever drawn when [`mode`] says so: both stdout and stderr are
//! terminals that understand the erase-line sequence, `--json`/`--quiet` are not
//! in use (the human renderer is the only caller), and `thinking_indicator` is on.
//! It is never drawn while an approval prompt is open ([`prompt`]).

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The shortest gap between two redraws (at most ~4 per second).
pub const TICK: Duration = Duration::from_millis(250);

/// Moves to the start of the line and erases it.
pub const ERASE: &str = "\r\x1b[2K";

const SPINNER: [char; 8] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧'];

/// How the line looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// Dim text with a spinner that moves on every tick.
    Animated,
    /// `NO_COLOR`: no colour and no spinner; the line changes once a second.
    Plain,
}

/// Whether to show the line at all, and how (SPEC-0004 AC42).
pub fn mode(
    enabled: bool,
    stdout_tty: bool,
    stderr_tty: bool,
    term: Option<&str>,
    no_color: bool,
    ansi: bool,
) -> Option<Style> {
    // A dumb terminal can't erase a line, so it would fill with copies: show nothing.
    if !enabled || !stdout_tty || !stderr_tty || !ansi || term == Some("dumb") {
        return None;
    }
    Some(if no_color { Style::Plain } else { Style::Animated })
}

/// [`mode`] for this process's terminals and environment.
pub fn detect(enabled: bool) -> Option<Style> {
    use std::io::IsTerminal;
    // Windows consoles other than Windows Terminal may not honour escape codes.
    let ansi = !cfg!(windows) || std::env::var_os("WT_SESSION").is_some();
    let term = std::env::var("TERM").ok();
    mode(
        enabled,
        std::io::stdout().is_terminal(),
        std::io::stderr().is_terminal(),
        term.as_deref(),
        std::env::var_os("NO_COLOR").is_some(),
        ansi,
    )
}

/// `12s`, `1m 05s`.
pub fn elapsed(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 { format!("{s}s") } else { format!("{}m {:02}s", s / 60, s % 60) }
}

/// The text of the line (without the erase sequence).
pub fn label(style: Style, waited: Duration) -> String {
    let text = format!("thinking… {} · Ctrl-C to interrupt", elapsed(waited));
    match style {
        Style::Plain => format!("  {text}"),
        Style::Animated => {
            let frame = SPINNER[(waited.as_millis() / TICK.as_millis()) as usize % SPINNER.len()];
            format!("\x1b[2m  {frame} {text}\x1b[0m")
        }
    }
}

/// The state of the line. Each method returns what to write to stderr, if anything.
#[derive(Debug)]
pub struct Status {
    style: Style,
    /// Waiting for the model since then; `None` when not waiting.
    since: Option<Instant>,
    /// The line now on screen.
    shown: Option<String>,
    last_draw: Option<Instant>,
    /// An approval prompt is on screen: draw nothing until it closes.
    prompt_open: bool,
}

impl Status {
    pub const fn new() -> Self {
        Status { style: Style::Plain, since: None, shown: None, last_draw: None, prompt_open: false }
    }

    /// A model request started (or restarted after a retry notice) at `since`.
    pub fn start(&mut self, style: Style, since: Instant, now: Instant) -> Option<String> {
        self.style = style;
        self.since = Some(since);
        self.last_draw = None;
        self.draw(now)
    }

    /// Time passed: the redrawn line, at most once per [`TICK`] and only if it changed.
    pub fn tick(&mut self, now: Instant) -> Option<String> {
        if self.last_draw.is_some_and(|t| now.saturating_duration_since(t) < TICK) {
            return None;
        }
        self.draw(now)
    }

    fn draw(&mut self, now: Instant) -> Option<String> {
        let since = self.since?;
        if self.prompt_open {
            return None;
        }
        let line = label(self.style, now.saturating_duration_since(since));
        if self.shown.as_deref() == Some(line.as_str()) {
            return None;
        }
        self.last_draw = Some(now);
        self.shown = Some(line.clone());
        Some(format!("{ERASE}{line}"))
    }

    /// Something else is about to be printed: stop waiting and erase the line if
    /// it is on screen.
    pub fn clear(&mut self) -> Option<&'static str> {
        self.since = None;
        self.shown.take().map(|_| ERASE)
    }

    /// An approval prompt is about to be shown: erase the line and draw nothing
    /// until [`Status::close_prompt`].
    pub fn open_prompt(&mut self) -> Option<&'static str> {
        self.prompt_open = true;
        self.clear()
    }

    pub fn close_prompt(&mut self) {
        self.prompt_open = false;
    }

    #[cfg(test)]
    fn is_shown(&self) -> bool {
        self.shown.is_some()
    }
}

impl Default for Status {
    fn default() -> Self {
        Status::new()
    }
}

static STATUS: Mutex<Status> = Mutex::new(Status::new());
static TICKER: OnceLock<()> = OnceLock::new();

/// Runs `f` on the shared line and writes what it returns while still holding
/// the lock, so the ticker can't draw between an erase and the next output.
fn with(f: impl FnOnce(&mut Status, Instant) -> Option<String>) {
    let mut status = STATUS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(out) = f(&mut status, Instant::now()) {
        // Tests read what would be written instead of drawing on their terminal.
        #[cfg(test)]
        testing::OUTPUT.lock().unwrap_or_else(|e| e.into_inner()).push_str(&out);
        #[cfg(not(test))]
        {
            use std::io::Write;
            let mut err = std::io::stderr().lock();
            let _ = err.write_all(out.as_bytes());
            let _ = err.flush();
        }
    }
}

/// Test access to the process-wide line, for the renderer's and the
/// approver's tests (SPEC-0004 AC43, AC44).
#[cfg(test)]
pub mod testing {
    use std::sync::{Mutex, MutexGuard};

    /// What would have been written to stderr.
    pub(super) static OUTPUT: Mutex<String> = Mutex::new(String::new());
    static SERIAL: Mutex<()> = Mutex::new(());

    /// Tests that use the shared line hold this, so they don't run at once.
    /// The line starts erased and not waiting, and the output empty.
    pub fn serial() -> MutexGuard<'static, ()> {
        let guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        super::clear();
        take();
        guard
    }

    /// The output so far, emptied.
    pub fn take() -> String {
        std::mem::take(&mut *OUTPUT.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Whether the line is waiting for the model (drawn, or held by a prompt).
    pub fn waiting() -> bool {
        super::STATUS.lock().unwrap_or_else(|e| e.into_inner()).since.is_some()
    }

    /// Whether an approval prompt is holding the line off screen.
    pub fn prompt_open() -> bool {
        super::STATUS.lock().unwrap_or_else(|e| e.into_inner()).prompt_open
    }
}

/// Show the line, counting from `since`. Callers check [`detect`] first.
pub fn start(style: Style, since: Instant) {
    with(|s, now| s.start(style, since, now));
    TICKER.get_or_init(|| {
        let _ = std::thread::Builder::new().name("oxgraft-indicator".into()).spawn(|| {
            loop {
                std::thread::sleep(TICK);
                with(|s, now| s.tick(now));
            }
        });
    });
}

/// Erase the line (if shown) and stop updating it.
pub fn clear() {
    with(|s, _| s.clear().map(str::to_string));
}

/// Keeps the line off screen while an approval prompt is open.
pub struct Prompt(());

/// Call before printing an approval prompt; hold the result until it is answered.
pub fn prompt() -> Prompt {
    with(|s, _| s.open_prompt().map(str::to_string));
    Prompt(())
}

impl Drop for Prompt {
    fn drop(&mut self) {
        let mut status = STATUS.lock().unwrap_or_else(|e| e.into_inner());
        status.close_prompt();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    // GRAFT-0180, SPEC-0004 AC42: only on two terminals, never when disabled or dumb.
    #[test]
    fn shown_only_on_capable_terminals_when_enabled() {
        assert_eq!(mode(true, true, true, Some("xterm-256color"), false, true), Some(Style::Animated));
        assert_eq!(mode(true, true, true, None, true, true), Some(Style::Plain));
        assert_eq!(mode(false, true, true, None, false, true), None, "thinking_indicator = false");
        assert_eq!(mode(true, false, true, None, false, true), None, "stdout redirected");
        assert_eq!(mode(true, true, false, None, false, true), None, "stderr redirected");
        assert_eq!(mode(true, true, true, Some("dumb"), false, true), None);
        assert_eq!(mode(true, true, true, None, false, false), None, "no escape codes");
    }

    // GRAFT-0180, SPEC-0004 AC42: start draws at once; ticks redraw at most every
    // 250 ms and only when the text changes; elapsed time counts from the start.
    #[test]
    fn start_and_ticks_redraw_in_place_at_most_four_times_a_second() {
        let t0 = Instant::now();
        let mut s = Status::new();
        let first = s.start(Style::Plain, t0, t0).expect("drawn at once");
        assert!(first.starts_with(ERASE));
        assert!(first.contains("thinking… 0s · Ctrl-C to interrupt"), "{first}");
        assert_eq!(s.tick(at(t0, 100)), None, "too soon");
        assert_eq!(s.tick(at(t0, 500)), None, "plain: same text until a second passes");
        let later = s.tick(at(t0, 1_200)).expect("a second passed");
        assert!(later.contains("thinking… 1s"), "{later}");
        assert_eq!(s.tick(at(t0, 1_300)), None);
        let minute = s.tick(at(t0, 65_000)).unwrap();
        assert!(minute.contains("1m 05s"), "{minute}");

        let mut a = Status::new();
        a.start(Style::Animated, t0, t0).unwrap();
        let mut draws = 1;
        for ms in (10..=2_000).step_by(10) {
            if a.tick(at(t0, ms)).is_some() {
                draws += 1;
            }
        }
        assert!((8..=9).contains(&draws), "animated: ~4 redraws a second over 2 s, got {draws}");
    }

    // GRAFT-0180, SPEC-0004 AC42: anything else printed first erases the line,
    // and nothing is drawn again until the next start.
    #[test]
    fn clear_erases_before_other_output_and_stops_ticks() {
        let t0 = Instant::now();
        let mut s = Status::new();
        assert_eq!(s.clear(), None, "nothing on screen: nothing to erase");
        s.start(Style::Plain, t0, t0).unwrap();
        assert_eq!(s.clear(), Some(ERASE));
        assert!(!s.is_shown());
        assert_eq!(s.clear(), None, "erased once");
        assert_eq!(s.tick(at(t0, 5_000)), None, "not waiting any more");
        // A retry restarts the line with the turn's original start time.
        let again = s.start(Style::Plain, t0, at(t0, 7_000)).unwrap();
        assert!(again.contains("7s"), "{again}");
    }

    // GRAFT-0180, SPEC-0004 AC43: never drawn while an approval prompt is open.
    #[test]
    fn never_drawn_during_an_approval_prompt() {
        let t0 = Instant::now();
        let mut s = Status::new();
        s.start(Style::Animated, t0, t0).unwrap();
        assert_eq!(s.open_prompt(), Some(ERASE), "the prompt erases the line first");
        assert_eq!(s.tick(at(t0, 1_000)), None);
        assert_eq!(s.start(Style::Animated, t0, at(t0, 2_000)), None, "even a new start waits");
        for ms in (2_000..10_000).step_by(250) {
            assert_eq!(s.tick(at(t0, ms)), None);
        }
        s.close_prompt();
        assert!(s.tick(at(t0, 10_000)).is_some(), "a start during the prompt shows once it closes");
        s.clear();
        assert_eq!(s.tick(at(t0, 11_000)), None);
    }
}
