//! Stdout for a run's output (GRAFT-0216, SPEC-0004 AC86-AC89).
//!
//! `print!`/`println!` panic on any write error. A run's stdout can be a pipe
//! the parent made nonblocking (the flag lives on the shared open file
//! description, so the child inherits it) or a reader that went away
//! (`oxgraft run --json … | head -1`); either way the panic cut a line in
//! half, exited 101 and unwound before the session was saved.
//!
//! Here every write resumes at the first unwritten byte: `WouldBlock` waits
//! briefly and tries again (the inherited flag is left as it is), so a whole
//! line always arrives, exactly once, as on a blocking pipe. Any other error
//! (`BrokenPipe`, a full disk) stops all later output: the run goes on to its
//! end and is saved, and [`failure`] tells the caller what happened so it can
//! exit with the documented code. Writes from several threads never mix: one
//! lock covers a whole write.

use std::io::{ErrorKind, IsTerminal, Write};
use std::sync::Mutex;
use std::time::Duration;

/// First and longest pause while the pipe is full.
const PAUSE_MIN: Duration = Duration::from_millis(1);
const PAUSE_MAX: Duration = Duration::from_millis(20);

enum Sink {
    /// A duplicate of the stdout descriptor, written to without buffering.
    Raw(std::fs::File),
    /// A terminal (Windows consoles need std's conversion), or no duplicate.
    Std,
}

struct State {
    sink: Option<Sink>,
    /// The first error that stopped output.
    failed: Option<std::io::Error>,
    /// [`take_failure`] has handed the error out (it is reported once).
    reported: bool,
}

static STATE: Mutex<State> = Mutex::new(State { sink: None, failed: None, reported: false });

fn open() -> Sink {
    let out = std::io::stdout();
    if out.is_terminal() {
        return Sink::Std;
    }
    #[cfg(unix)]
    let dup = {
        use std::os::fd::AsFd;
        out.as_fd().try_clone_to_owned().map(std::fs::File::from)
    };
    #[cfg(windows)]
    let dup = {
        use std::os::windows::io::AsHandle;
        out.as_handle().try_clone_to_owned().map(std::fs::File::from)
    };
    #[cfg(not(any(unix, windows)))]
    let dup: std::io::Result<std::fs::File> = Err(ErrorKind::Unsupported.into());
    // Anything std printed before goes first.
    let _ = out.lock().flush();
    dup.map_or(Sink::Std, Sink::Raw)
}

/// Write all of `buf`, resuming after partial writes; `WouldBlock` and
/// `Interrupted` are retried, with a short growing pause for the former.
pub fn write_all_retrying(w: &mut impl Write, mut buf: &[u8]) -> std::io::Result<()> {
    let mut pause = PAUSE_MIN;
    while !buf.is_empty() {
        match w.write(buf) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(n) => {
                buf = &buf[n..];
                pause = PAUSE_MIN;
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(pause);
                pause = (pause * 2).min(PAUSE_MAX);
            }
            Err(e) => return Err(e),
        }
    }
    loop {
        match w.flush() {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(pause);
                pause = (pause * 2).min(PAUSE_MAX);
            }
            Err(e) => return Err(e),
        }
    }
}

/// Write `text` as it is. Does nothing once output has failed.
pub fn print(text: &str) {
    if text.is_empty() {
        return;
    }
    let mut state = STATE.lock().unwrap_or_else(|p| p.into_inner());
    if state.failed.is_some() {
        return;
    }
    let result = match state.sink.get_or_insert_with(open) {
        Sink::Raw(file) => write_all_retrying(file, text.as_bytes()),
        Sink::Std => write_all_retrying(&mut std::io::stdout().lock(), text.as_bytes()),
    };
    if let Err(e) = result {
        state.failed = Some(e);
    }
}

/// Write `text` and a newline in one write, so the line is never split
/// between writers.
pub fn line(text: &str) {
    let mut s = String::with_capacity(text.len() + 1);
    s.push_str(text);
    s.push('\n');
    print(&s);
}

/// Why output stopped, if it did: `(broken_pipe, message)`. Handed out once
/// (SPEC-0004 AC90): later calls return `None`, so whichever path ends the
/// command (`run`, `chat` or an error) reports it on stderr exactly once.
pub fn take_failure() -> Option<(bool, String)> {
    let mut state = STATE.lock().unwrap_or_else(|p| p.into_inner());
    take(&mut state)
}

fn take(state: &mut State) -> Option<(bool, String)> {
    if state.reported {
        return None;
    }
    let failure = state.failed.as_ref().map(|e| (e.kind() == ErrorKind::BrokenPipe, e.to_string()))?;
    state.reported = true;
    Some(failure)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Accepts at most `chunk` bytes per call and says `WouldBlock` every other call.
    struct Choppy {
        got: Vec<u8>,
        chunk: usize,
        block: bool,
        fail: Option<ErrorKind>,
    }

    impl Write for Choppy {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if let Some(kind) = self.fail {
                return Err(kind.into());
            }
            self.block = !self.block;
            if self.block {
                return Err(ErrorKind::WouldBlock.into());
            }
            let n = buf.len().min(self.chunk);
            self.got.extend_from_slice(&buf[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    // SPEC-0004 AC86
    #[test]
    fn partial_and_would_block_writes_resume_at_the_unwritten_byte() {
        let mut w = Choppy { got: Vec::new(), chunk: 7, block: false, fail: None };
        let text: String = (0..500).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
        write_all_retrying(&mut w, text.as_bytes()).unwrap();
        assert_eq!(w.got, text.as_bytes(), "every byte exactly once, in order");
    }

    // SPEC-0004 AC87
    #[test]
    fn other_errors_are_returned_not_retried() {
        let mut w = Choppy { got: Vec::new(), chunk: 7, block: false, fail: Some(ErrorKind::BrokenPipe) };
        let e = write_all_retrying(&mut w, b"x\n").unwrap_err();
        assert_eq!(e.kind(), ErrorKind::BrokenPipe);
    }

    // SPEC-0004 AC90
    #[test]
    fn a_failure_is_handed_out_once() {
        let mut state = State { sink: None, failed: None, reported: false };
        assert_eq!(take(&mut state), None, "nothing failed");
        state.failed = Some(ErrorKind::BrokenPipe.into());
        assert!(matches!(take(&mut state), Some((true, _))));
        assert_eq!(take(&mut state), None, "reported once");
    }
}
