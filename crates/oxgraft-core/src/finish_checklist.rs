//! Pre-finish checklist (GRAFT-0179, after SWE-agent's review on submit; clean
//! room, from its documented behaviour). When the model ends a turn with no
//! tool calls after a run that changed files, the loop sends one user message
//! asking it to check its work against a short list (tests run, nothing left
//! behind, the change matches the request) and lets it continue. It is sent at
//! most once per user turn, so the model's next answer is accepted as it is.
//!
//! The list is either built in or read from a file the user chose (size-capped,
//! see [`MAX_BYTES`]). Trust for a workspace's file is decided by the CLI.

use std::path::Path;

/// Largest checklist file accepted, in bytes. The reminder is sent with the
/// conversation, so it must stay short.
pub const MAX_BYTES: u64 = 4096;

/// Turns that must remain after the finishing turn for the checklist to be
/// sent: one to act on it (look at the diff, run the tests) and one to answer
/// again. With fewer, the finish is accepted as it is, so the checklist never
/// turns a finished run into "reached max turns" (SPEC-0003 AC90, review fix
/// C3 of iteration 331).
pub const MIN_TURNS_LEFT: u32 = 2;

/// What the reminder asks the model to check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checklist {
    /// The short built-in list.
    BuiltIn,
    /// Items from a checklist file, as written (trimmed).
    Custom(String),
}

impl Checklist {
    /// Read a checklist file: at most [`MAX_BYTES`], valid UTF-8, not blank.
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let shown = path.display();
        let len = std::fs::metadata(path).map_err(|e| format!("finish checklist {shown}: {e}"))?.len();
        if len > MAX_BYTES {
            return Err(format!(
                "finish checklist {shown} is {len} bytes; at most {MAX_BYTES} are allowed (keep it to a few lines)"
            ));
        }
        let bytes = std::fs::read(path).map_err(|e| format!("finish checklist {shown}: {e}"))?;
        // The file may have grown between the two calls; the cap still holds.
        if bytes.len() as u64 > MAX_BYTES {
            return Err(format!("finish checklist {shown} is over {MAX_BYTES} bytes"));
        }
        let text = String::from_utf8(bytes).map_err(|_| format!("finish checklist {shown} is not UTF-8 text"))?;
        let text = text.trim();
        if text.is_empty() {
            return Err(format!("finish checklist {shown} is empty"));
        }
        Ok(Checklist::Custom(text.to_string()))
    }

    /// `built_in` or `file`, for the `finish_checklist` event.
    pub fn source(&self) -> &'static str {
        match self {
            Checklist::BuiltIn => "built_in",
            Checklist::Custom(_) => "file",
        }
    }

    /// The reminder sent to the model. `checks` are the commands Oxgraft runs
    /// itself (`verify_command`, `--until`): with one, the built-in list leaves
    /// out "run the tests", so the model is not asked twice for what an
    /// automatic check already does (SPEC-0003 AC85).
    pub fn message(&self, checks: &[&str]) -> String {
        let items = match self {
            Checklist::Custom(text) => text.clone(),
            Checklist::BuiltIn => {
                let tests = if checks.is_empty() {
                    "- Tests: after your last change, did you run the tests or build that cover it? If not, run \
                     them now and fix what fails."
                        .to_string()
                } else {
                    let names: Vec<String> = checks.iter().map(|c| format!("`{c}`")).collect();
                    let verb = if names.len() == 1 { "runs" } else { "run" };
                    format!("- Tests: {} {verb} automatically; you don't need to run it yourself.", names.join(" and "))
                };
                format!(
                    "{tests}\n- Leftovers: remove debug output, temporary files or scripts, commented-out code and \
                     TODOs you added.\n- Scope: look over your changes (e.g. `git diff`). Do they do what was asked, \
                     and only that? Undo anything unrelated."
                )
            }
        };
        format!(
            "[Before you finish, check your work once against this list:\n{items}\nFix anything that is not right, \
             then give your final answer. If everything is already fine, say so briefly and finish.]"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("oxgraft-checklist-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    // SPEC-0003 AC80, AC85 (GRAFT-0179): the built-in list asks for tests only
    // when no automatic check runs them.
    #[test]
    fn built_in_list_leaves_tests_to_an_automatic_check() {
        let plain = Checklist::BuiltIn.message(&[]);
        assert!(plain.contains("did you run the tests") && plain.contains("git diff"), "{plain}");
        assert!(plain.contains("TODOs"), "{plain}");
        let checked = Checklist::BuiltIn.message(&["cargo test"]);
        assert!(checked.contains("`cargo test` runs automatically"), "{checked}");
        assert!(!checked.contains("did you run the tests"), "{checked}");
        assert_eq!(Checklist::BuiltIn.source(), "built_in");
    }

    // SPEC-0003 AC86, AC87 (GRAFT-0179): a custom file is used as written,
    // within the size cap; blank, oversized and missing files are errors.
    #[test]
    fn checklist_files_are_capped_and_must_have_text() {
        let dir = tmp("file");
        let file = dir.join("checklist.md");
        std::fs::write(&file, "\n- changelog entry added\n- no new dependency\n\n").unwrap();
        let list = Checklist::from_file(&file).unwrap();
        assert_eq!(list, Checklist::Custom("- changelog entry added\n- no new dependency".into()));
        assert_eq!(list.source(), "file");
        let msg = list.message(&["cargo test"]);
        assert!(msg.contains("- changelog entry added\n- no new dependency"), "{msg}");
        assert!(!msg.contains("automatically"), "a custom list is sent as written: {msg}");

        std::fs::write(&file, "x".repeat(MAX_BYTES as usize)).unwrap();
        assert!(Checklist::from_file(&file).is_ok(), "exactly the cap is fine");
        std::fs::write(&file, "x".repeat(MAX_BYTES as usize + 1)).unwrap();
        let err = Checklist::from_file(&file).unwrap_err();
        assert!(err.contains("at most 4096"), "{err}");
        std::fs::write(&file, "  \n\n").unwrap();
        assert!(Checklist::from_file(&file).unwrap_err().contains("empty"));
        std::fs::write(&file, [0xff, 0xfe]).unwrap();
        assert!(Checklist::from_file(&file).unwrap_err().contains("UTF-8"));
        assert!(Checklist::from_file(&dir.join("missing.md")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
