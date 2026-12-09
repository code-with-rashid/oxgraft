//! The definition enclosing a line, for `grep_symbols` (GRAFT-0189, clean-room
//! after jcode's `agentgrep`, which returns matches with "functions and their
//! locations"). A heuristic, not a parser: scanning upward from the hit, the
//! nearest line indented less than everything between it and the hit that looks
//! like a definition in the file's language. No tree-sitter (no new dependency);
//! a wrong guess is possible, so the tool text says "best effort".

use std::sync::OnceLock;

use regex::Regex;

/// Lines scanned upward from a hit before giving up.
const MAX_SCAN: usize = 1_000;
/// Longest label shown, in characters.
const MAX_LABEL: usize = 80;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lang {
    Rust,
    Python,
    Js,
    Go,
    CFamily,
    Ruby,
    Php,
}

fn lang(ext: &str) -> Option<Lang> {
    Some(match ext.to_ascii_lowercase().as_str() {
        "rs" => Lang::Rust,
        "py" | "pyi" => Lang::Python,
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts" => Lang::Js,
        "go" => Lang::Go,
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" | "java" | "kt" | "kts" | "cs" | "swift" | "scala"
        | "m" | "mm" | "dart" => Lang::CFamily,
        "rb" => Lang::Ruby,
        "php" => Lang::Php,
        _ => return None,
    })
}

/// Whether hits in files with this extension get an enclosing symbol.
pub(crate) fn supported(ext: &str) -> bool {
    lang(ext).is_some()
}

/// Definition patterns per language: groups `kind` (optional) and `name`; a
/// pattern without `kind` is a function or method shown as `name()`.
fn patterns(lang: Lang) -> &'static [Regex] {
    static TABLE: OnceLock<Vec<(Lang, Vec<Regex>)>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let re = |s: &str| Regex::new(s).expect("valid definition regex");
        // Methods in C-like languages: one or more type/modifier words, then
        // `name(`, and no `;` after it (a call or a declaration).
        let typed_method = r"^\s*(?:[\w\[\]<>,.?*&:~@]+\s+)+[*&]*(?P<name>[A-Za-z_~][\w:~]*)\s*\([^;]*$";
        vec![
            (
                Lang::Rust,
                vec![
                    re(r#"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:(?:async|const|unsafe|default|extern(?:\s+"[^"]*")?)\s+)*(?P<kind>fn|struct|enum|trait|mod|union)\s+(?P<name>[A-Za-z_]\w*)"#),
                    re(r"^\s*(?:unsafe\s+)?(?P<kind>impl)(?:<.*?>)?\s+(?P<name>[^{]*?)\s*(?:\{.*|\bwhere\b.*)?$"),
                    re(r"^\s*(?P<kind>macro_rules!)\s*(?P<name>[A-Za-z_]\w*)"),
                ],
            ),
            (Lang::Python, vec![re(r"^\s*(?:async\s+)?(?P<kind>def|class)\s+(?P<name>[A-Za-z_]\w*)")]),
            (
                Lang::Js,
                vec![
                    re(r"^\s*(?:export\s+)?(?:default\s+)?(?:declare\s+)?(?:abstract\s+)?(?:async\s+)?(?P<kind>function\*?|class|interface|enum|namespace)\s+(?P<name>[A-Za-z_$][\w$]*)"),
                    re(r"^\s*(?:export\s+)?(?P<kind>const|let|var)\s+(?P<name>[A-Za-z_$][\w$]*)\s*(?::[^=]*)?=\s*(?:async\s+)?(?:function\b|\([^)]*\)\s*(?::[^=]*)?=>|[A-Za-z_$][\w$]*\s*=>)"),
                    re(r"^\s+(?:(?:public|private|protected|static|async|override|readonly|get|set)\s+)*\*?(?P<name>[A-Za-z_$#][\w$]*)\s*(?:<[^>]*>)?\s*\([^;]*\)\s*(?::\s*[^{;]+)?\{\s*$"),
                ],
            ),
            (
                Lang::Go,
                vec![
                    re(r"^(?P<kind>func)\s+(?P<name>(?:\([^)]*\)\s*)?[A-Za-z_]\w*)"),
                    re(r"^(?P<kind>type)\s+(?P<name>[A-Za-z_]\w*)"),
                ],
            ),
            (
                Lang::CFamily,
                vec![
                    re(r"^\s*(?:(?:public|private|protected|internal|static|final|abstract|open|sealed|data|partial|export|inline|override|template\s*<[^>]*>)\s+)*(?P<kind>class|interface|enum|record|object|struct|trait|namespace|union|fun|func|extension|protocol)\s+(?P<name>[A-Za-z_]\w*)"),
                    re(typed_method),
                ],
            ),
            (Lang::Ruby, vec![re(r"^\s*(?P<kind>def|class|module)\s+(?P<name>(?:self\.)?[A-Za-z_][\w:]*[?!=]?)")]),
            (
                Lang::Php,
                vec![re(r"^\s*(?:(?:public|private|protected|static|abstract|final|readonly)\s+)*(?P<kind>function|class|interface|trait|enum)\s+(?P<name>[A-Za-z_]\w*)")],
            ),
        ]
    });
    table.iter().find(|(l, _)| *l == lang).map(|(_, p)| p.as_slice()).unwrap_or(&[])
}

/// Words that start statements, never definitions (`else if (`, `return foo(`).
const NOT_A_DEFINITION: &[&str] = &[
    "if", "else", "for", "foreach", "while", "switch", "case", "catch", "return", "new", "throw", "delete", "await",
    "yield", "typeof", "do", "try", "using", "lock", "sizeof", "match", "goto", "elif", "with", "assert", "print",
    "echo", "function",
];

fn indent(line: &str) -> usize {
    line.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

/// Comment and preprocessor lines say nothing about the block structure.
fn ignorable(trimmed: &str) -> bool {
    trimmed.is_empty() || ["//", "/*", "*", "#", "--"].iter().any(|p| trimmed.starts_with(p))
}

fn definition(lang: Lang, line: &str) -> Option<String> {
    for re in patterns(lang) {
        let Some(c) = re.captures(line) else { continue };
        let name = c.name("name").map(|m| m.as_str().trim()).unwrap_or("");
        if name.is_empty() {
            continue;
        }
        let first = line.split(|c: char| !c.is_alphanumeric() && c != '_').find(|w| !w.is_empty()).unwrap_or("");
        let short = name.rsplit("::").next().unwrap_or(name);
        if NOT_A_DEFINITION.contains(&short) || (c.name("kind").is_none() && NOT_A_DEFINITION.contains(&first)) {
            continue;
        }
        let label = match c.name("kind") {
            Some(kind) => format!("{} {name}", kind.as_str()),
            None => format!("{name}()"),
        };
        let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
        return Some(if label.chars().count() > MAX_LABEL {
            format!("{}…", label.chars().take(MAX_LABEL).collect::<String>())
        } else {
            label
        });
    }
    None
}

/// The definition enclosing `lines[hit]` in a file with extension `ext`, as a
/// short label (`fn parse_header`, `impl Tool for Grep`, `class Foo`,
/// `handle()`), or `None` when the language is unsupported or nothing is found
/// within [`MAX_SCAN`] lines.
pub(crate) fn enclosing(ext: &str, lines: &[&str], hit: usize) -> Option<String> {
    let lang = lang(ext)?;
    let mut limit = lines.get(hit).map_or(0, |l| indent(l));
    for line in lines[..hit.min(lines.len())].iter().rev().take(MAX_SCAN) {
        if limit == 0 {
            return None;
        }
        let trimmed = line.trim_start();
        if ignorable(trimmed) {
            continue;
        }
        let depth = indent(line);
        if depth >= limit {
            continue;
        }
        if let Some(label) = definition(lang, line) {
            return Some(label);
        }
        // A line that opens with a bracket (`) -> u32 {`, `} else {`, a `{` on its
        // own line) belongs to a construct that starts above at the same depth,
        // so that depth stays open.
        limit = if trimmed.starts_with([')', ']', '}', '{']) { depth + 1 } else { depth };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ext: &str, text: &str, needle: &str) -> Option<String> {
        let lines: Vec<&str> = text.lines().collect();
        let hit = lines.iter().position(|l| l.contains(needle)).expect("needle in text");
        enclosing(ext, &lines, hit)
    }

    // GRAFT-0189: one case per supported language family.
    #[test]
    fn finds_the_enclosing_definition_per_language() {
        let rust = "pub struct A;\nimpl<T: Into<u8>> Tool for A {\n    fn run(\n        &self,\n    ) -> u32 {\n        if x {\n            HIT\n        } else {\n            ELSE\n        }\n    }\n}\nfn free() {\n    FREE\n}\nstatic TOP: u8 = 0;\n";
        assert_eq!(at("rs", rust, "HIT").as_deref(), Some("fn run"));
        assert_eq!(at("rs", rust, "ELSE").as_deref(), Some("fn run"));
        assert_eq!(at("rs", rust, "fn run").as_deref(), Some("impl Tool for A"));
        assert_eq!(at("rs", rust, "FREE").as_deref(), Some("fn free"));
        assert_eq!(at("rs", rust, "TOP"), None);

        let py = "class Parser:\n    def parse(self):\n        x = 1\n\n        return HIT\n\n    y = OTHER\nTOP = 1\n";
        assert_eq!(at("py", py, "HIT").as_deref(), Some("def parse"));
        assert_eq!(at("py", py, "OTHER").as_deref(), Some("class Parser"));
        assert_eq!(at("py", py, "TOP"), None);

        let ts = "export class Store {\n  async load(id: string): Promise<void> {\n    if (id) {\n      HIT;\n    }\n  }\n}\nexport const handler = async (req) => {\n  ARROW;\n};\n";
        assert_eq!(at("ts", ts, "HIT").as_deref(), Some("load()"));
        assert_eq!(at("ts", ts, "ARROW").as_deref(), Some("const handler"));

        let go = "type S struct {\n\tN int\n}\n\nfunc (s *S) Handle(w io.Writer) error {\n\treturn HIT\n}\n";
        assert_eq!(at("go", go, "HIT").as_deref(), Some("func (s *S) Handle"));
        assert_eq!(at("go", go, "N int").as_deref(), Some("type S"));

        let java = "public class Main {\n    public static void main(String[] args) {\n        else if (x) {\n        }\n        foo(\n            HIT);\n    }\n}\n";
        assert_eq!(at("java", java, "HIT").as_deref(), Some("main()"));
        let c = "#include <stdio.h>\nstatic int\nparse_header(const char *s)\n{\n    return HIT(s);\n}\n";
        assert_eq!(at("c", c, "HIT").as_deref(), None, "return type on its own line is not recognised");
        let c = "static int parse_header(const char *s)\n{\n    // a comment\n#if X\n    return HIT(s);\n#endif\n}\n";
        assert_eq!(at("c", c, "HIT").as_deref(), Some("parse_header()"));

        let cs = "class C\n{\n    public async Task<int> Run(int x)\n    {\n        return HIT;\n    }\n}\n";
        assert_eq!(at("cs", cs, "HIT").as_deref(), Some("Run()"));

        let rb = "module M\n  def self.call(x)\n    HIT\n  end\nend\n";
        assert_eq!(at("rb", rb, "HIT").as_deref(), Some("def self.call"));
        let php = "<?php\nclass C {\n    public function run() {\n        HIT;\n    }\n}\n";
        assert_eq!(at("php", php, "HIT").as_deref(), Some("function run"));
    }

    #[test]
    fn unsupported_languages_and_long_scans_give_none() {
        assert_eq!(at("txt", "fn a() {\n    HIT\n}\n", "HIT"), None);
        assert!(!supported("md") && supported("RS"));
        let mut far = String::from("fn far() {\n");
        far.push_str(&"    x;\n".repeat(MAX_SCAN));
        far.push_str("    HIT\n}\n");
        assert_eq!(at("rs", &far, "HIT"), None, "the scan is capped");
        assert_eq!(at("rs", &far.replacen("    x;\n", "", 1), "HIT").as_deref(), Some("fn far"));
    }

    #[test]
    fn labels_are_bounded() {
        let long = format!("impl Foo for {} {{\n    HIT\n}}\n", "A".repeat(200));
        let label = at("rs", &long, "HIT").unwrap();
        assert!(label.chars().count() <= MAX_LABEL + 1 && label.ends_with('…'), "{label}");
    }
}
