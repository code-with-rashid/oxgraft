//! The shared AWS config and credentials files (GRAFT-0186, SPEC-0001 AC87-AC92).
//!
//! Only static keys and the region are read. SSO, `credential_process`,
//! assumed roles and web identity are recognised so they can be refused by
//! name; nothing in these files is ever run.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One section's properties, keys lowercased.
pub(crate) type Section = BTreeMap<String, String>;

/// Parse an AWS shared file: `[section]` headers, `key = value` properties,
/// whole-line comments starting with `#` or `;`, and comments after
/// whitespace at the end of a line. Keys are lowercased (AWS treats property
/// names case-insensitively); section names keep their case. An indented line
/// continues the property above it (nested settings such as `s3 =`) and is
/// skipped. Anything else is an error naming the line number, never its text,
/// which may hold a secret. A later value for the same key wins.
pub(crate) fn parse(text: &str) -> Result<BTreeMap<String, Section>, String> {
    let mut sections: BTreeMap<String, Section> = BTreeMap::new();
    let mut current: Option<String> = None;
    let mut after_property = false;
    for (i, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let n = i + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if raw.starts_with([' ', '\t']) {
            if !after_property {
                return Err(format!("line {n}: an indented line with no property above it"));
            }
            continue;
        }
        let line = strip_comment(trimmed);
        if let Some(rest) = line.strip_prefix('[') {
            let name = rest.strip_suffix(']').ok_or_else(|| format!("line {n}: a section header without `]`"))?.trim();
            if name.is_empty() {
                return Err(format!("line {n}: an empty section name"));
            }
            sections.entry(name.to_string()).or_default();
            current = Some(name.to_string());
            after_property = false;
            continue;
        }
        let (key, value) = line.split_once('=').ok_or_else(|| format!("line {n}: expected `key = value`"))?;
        let key = key.trim();
        if key.is_empty() {
            return Err(format!("line {n}: a property with no name"));
        }
        let section = current.as_ref().ok_or_else(|| format!("line {n}: a property before any `[section]`"))?;
        sections.entry(section.clone()).or_default().insert(key.to_ascii_lowercase(), value.trim().to_string());
        after_property = true;
    }
    Ok(sections)
}

/// Drop a comment that starts after whitespace (`key = v # note`).
fn strip_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    for i in 1..bytes.len() {
        if matches!(bytes[i], b'#' | b';') && matches!(bytes[i - 1], b' ' | b'\t') {
            return line[..i].trim_end();
        }
    }
    line
}

/// The profile name a config-file section is for: `[default]` and
/// `[profile NAME]`; other sections (`[sso-session x]`, `[services x]`) are none.
fn config_profile(section: &str) -> Option<&str> {
    if section == "default" {
        return Some("default");
    }
    let rest = section.strip_prefix("profile")?;
    rest.starts_with([' ', '\t']).then(|| rest.trim()).filter(|name| !name.is_empty())
}

/// Read a file; a missing one is `None`, an unreadable or malformed one an error.
fn read(path: &Path) -> Result<Option<BTreeMap<String, Section>>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text).map(Some).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

/// A profile's static keys, all from one file.
#[derive(Debug)]
pub(crate) struct Keys<'a> {
    pub id: Option<&'a str>,
    pub secret: Option<&'a str>,
    pub token: Option<&'a str>,
    /// From the credentials file (else the config file).
    pub from_credentials_file: bool,
}

/// The selected profile's sections from both files.
#[derive(Debug, Default)]
pub(crate) struct Profile {
    pub name: String,
    /// Named by `AWS_PROFILE` or `AWS_DEFAULT_PROFILE` (not the implicit `default`).
    pub named: bool,
    /// The variable that names it (`AWS_PROFILE` when none does).
    pub variable: &'static str,
    pub credentials_path: Option<PathBuf>,
    pub config_path: Option<PathBuf>,
    credentials: Option<Section>,
    config: Option<Section>,
}

impl Profile {
    /// Find the files and the profile through `lookup` (the environment):
    /// `AWS_SHARED_CREDENTIALS_FILE` else `~/.aws/credentials`, `AWS_CONFIG_FILE`
    /// else `~/.aws/config`, profile `AWS_PROFILE`, else `AWS_DEFAULT_PROFILE`,
    /// else `default`. The credentials file is read only when
    /// `with_credentials` is set.
    pub fn load(lookup: &dyn Fn(&str) -> Option<String>, with_credentials: bool) -> Result<Self, String> {
        let home = if cfg!(windows) { lookup("USERPROFILE").or_else(|| lookup("HOME")) } else { lookup("HOME") };
        let file = |var: &str, default: &str| match lookup(var) {
            Some(p) => Some(expand_home(&p, home.as_deref())),
            None => home.as_ref().map(|h| Path::new(h).join(".aws").join(default)),
        };
        // AWS_PROFILE, else AWS_DEFAULT_PROFILE (review fix 353); the AWS tools
        // disagree on which wins when both are set, so differing ones are refused.
        let named = match (lookup("AWS_PROFILE"), lookup("AWS_DEFAULT_PROFILE")) {
            (Some(p), Some(d)) if p != d => {
                return Err(format!(
                    "AWS_PROFILE is `{p}` but AWS_DEFAULT_PROFILE is `{d}`: unset one, or set both to the same profile"
                ));
            }
            (Some(p), _) => Some((p, "AWS_PROFILE")),
            (None, Some(d)) => Some((d, "AWS_DEFAULT_PROFILE")),
            (None, None) => None,
        };
        let mut profile = Profile {
            name: named.as_ref().map_or_else(|| "default".into(), |(name, _)| name.clone()),
            named: named.is_some(),
            variable: named.map_or("AWS_PROFILE", |(_, var)| var),
            credentials_path: file("AWS_SHARED_CREDENTIALS_FILE", "credentials"),
            config_path: file("AWS_CONFIG_FILE", "config"),
            ..Profile::default()
        };
        if with_credentials && let Some(path) = &profile.credentials_path {
            profile.credentials = read(path)?.and_then(|mut s| s.remove(&profile.name));
        }
        if let Some(path) = &profile.config_path
            && let Some(sections) = read(path)?
        {
            // `[default]` and `[profile default]` both name the default profile.
            let mut merged: Option<Section> = None;
            for (section, values) in sections {
                if config_profile(&section) == Some(profile.name.as_str()) {
                    merged.get_or_insert_with(Section::new).extend(values);
                }
            }
            profile.config = merged;
        }
        Ok(profile)
    }

    /// Whether either file has a section for the profile.
    pub fn exists(&self) -> bool {
        self.credentials.is_some() || self.config.is_some()
    }

    /// A setting, the credentials file winning over the config file.
    pub fn get(&self, key: &str) -> Option<&str> {
        [&self.credentials, &self.config]
            .into_iter()
            .flatten()
            .find_map(|s| s.get(key))
            .map(|v| v.as_str())
            .filter(|v| !v.is_empty())
    }

    /// The static keys the AWS tools would sign with (review fix 352): the
    /// credentials file's `aws_access_key_id`, `aws_secret_access_key` and
    /// `aws_session_token` when its section has a key, else the config
    /// file's; the three never mix across files.
    pub fn keys(&self) -> Keys<'_> {
        fn value<'a>(s: &'a Option<Section>, key: &str) -> Option<&'a str> {
            s.as_ref().and_then(|s| s.get(key)).map(|v| v.as_str()).filter(|v| !v.is_empty())
        }
        let in_credentials = value(&self.credentials, "aws_access_key_id").is_some()
            || value(&self.credentials, "aws_secret_access_key").is_some();
        let file = if in_credentials { &self.credentials } else { &self.config };
        Keys {
            id: value(file, "aws_access_key_id"),
            secret: value(file, "aws_secret_access_key"),
            token: value(file, "aws_session_token"),
            from_credentials_file: in_credentials,
        }
    }

    /// The profile's `region`, from the config file only (as the AWS CLI reads it).
    pub fn region(&self) -> Option<&str> {
        self.config.as_ref()?.get("region").map(|v| v.as_str()).filter(|v| !v.is_empty())
    }

    /// Where the profile was looked for, for error messages.
    pub fn places(&self) -> String {
        let paths: Vec<String> = [&self.credentials_path, &self.config_path]
            .into_iter()
            .flatten()
            .map(|p| p.display().to_string())
            .collect();
        if paths.is_empty() { "the AWS shared files (no home directory)".into() } else { paths.join(" or ") }
    }
}

/// `~/x` (or `~\x`) → `<home>/x`, as the AWS tools expand these variables.
fn expand_home(path: &str, home: Option<&str>) -> PathBuf {
    match (path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")), home) {
        (Some(rest), Some(home)) => Path::new(home).join(rest),
        _ if path == "~" && home.is_some() => PathBuf::from(home.unwrap_or_default()),
        _ => PathBuf::from(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // GRAFT-0186, SPEC-0001 AC88: comments, whitespace, key case, nested
    // settings and errors that never echo the line.
    #[test]
    fn parses_the_aws_file_format() {
        let text = "\u{feff}# top comment\n; another\n\n[default]\r\nAWS_Access_Key_ID = AKID # inline note\n\
                    aws_secret_access_key=se#cret;x\n  [ profile  dev ]  ; trailing\nregion=eu-west-1\n\
                    s3 =\n  max_concurrent_requests = 10\n[default]\nregion = us-east-1\n";
        // An indented section header is a continuation line, not a header.
        let sections = parse(text).unwrap();
        let default = &sections["default"];
        assert_eq!(default["aws_access_key_id"], "AKID");
        assert_eq!(default["aws_secret_access_key"], "se#cret;x", "no whitespace before #: part of the value");
        assert_eq!(default["region"], "us-east-1", "a repeated section adds to the first");
        assert!(!sections.contains_key("profile  dev"));
        let sections = parse("[ profile  dev ]  ; c\nregion=eu-west-1\ns3 =\n  max = 10\n").unwrap();
        assert_eq!(sections["profile  dev"]["region"], "eu-west-1");
        assert!(!sections["profile  dev"].contains_key("max"));
        assert_eq!(config_profile("profile  dev"), Some("dev"));
        assert_eq!(config_profile("default"), Some("default"));
        assert_eq!(config_profile("profiledev"), None);
        assert_eq!(config_profile("sso-session corp"), None);
        assert_eq!(config_profile("dev"), None, "a config file names profiles `[profile NAME]`");
        for (bad, why) in [
            ("aws_secret_access_key = s3cr3tvalue\n", "line 1: a property before any `[section]`"),
            ("[default]\njust-a-secret-token\n", "line 2: expected `key = value`"),
            ("[default\n", "line 1: a section header without `]`"),
            ("[ ]\n", "line 1: an empty section name"),
            ("[default]\n= v\n", "line 2: a property with no name"),
            ("[default]\n  indented = x\n", "line 2: an indented line with no property above it"),
        ] {
            let e = parse(bad).unwrap_err();
            assert_eq!(e, why);
            assert!(!e.contains("s3cr3t") && !e.contains("just-a-secret"));
        }
    }

    #[test]
    fn home_is_expanded() {
        assert_eq!(expand_home("~/x/creds", Some("/h")), Path::new("/h").join("x/creds"));
        assert_eq!(expand_home("/abs", Some("/h")), PathBuf::from("/abs"));
        assert_eq!(expand_home("~/x", None), PathBuf::from("~/x"));
    }
}
