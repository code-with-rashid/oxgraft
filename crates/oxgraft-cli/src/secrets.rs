//! Which secret values the CLI knows, for masking tool output (GRAFT-0145).
//!
//! Values are collected each time core masks something, not once at start-up,
//! so a key changed in the environment mid-session is still hidden (OpenHands
//! issue #7002). Core drops anything shorter than its length floor.

use std::collections::BTreeMap;

use oxgraft_core::Secrets;
use oxgraft_tools::mcp::ServerConfig;

/// Environment variable names whose values are credentials.
fn secret_name(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    ["_API_KEY", "_TOKEN", "_SECRET", "_PASSWORD", "_ACCESS_KEY", "_SECRET_KEY"].iter().any(|s| n.ends_with(s))
        || n == "API_KEY"
        // Cloud credentials whose names don't end in a secret suffix (GRAFT-0182).
        || CLOUD_SECRETS.contains(&n.as_str())
}

/// AWS's secret parts (the access key id is an identifier, not a secret) and
/// the Bedrock API key, whose name ends in `_BEDROCK`.
const CLOUD_SECRETS: &[&str] = &["AWS_SECRET_ACCESS_KEY", "AWS_SESSION_TOKEN", "AWS_BEARER_TOKEN_BEDROCK"];

/// Secret values from `vars` (the process environment) and the MCP servers'
/// configured environment and HTTP headers.
pub fn values(vars: impl Iterator<Item = (String, String)>, servers: &BTreeMap<String, ServerConfig>) -> Vec<String> {
    let mut out: Vec<String> = vars.filter(|(k, _)| secret_name(k)).map(|(_, v)| v).collect();
    for server in servers.values() {
        out.extend(server.env.iter().filter(|(k, _)| secret_name(k)).map(|(_, v)| v.clone()));
        for value in server.headers.values() {
            // `Bearer abc…` → `abc…`; the scheme word itself is not secret.
            let value = oxgraft_tools::mcp::expand_env(value);
            if let Some(token) = value.split_whitespace().last() {
                out.push(token.to_string());
            }
        }
    }
    out
}

/// A source core calls whenever it masks output.
pub fn source(servers: &BTreeMap<String, ServerConfig>) -> Secrets {
    let servers = servers.clone();
    Secrets::new(move || {
        let mut found = values(std::env::vars(), &servers);
        // Access tokens fetched at run time (gcloud, GRAFT-0183; application-default
        // credentials, GRAFT-0187) and that credentials file's refresh token and client secret.
        found.extend(oxgraft_providers::vertex::fetched_tokens());
        // AWS keys read from the shared credentials and config files (GRAFT-0186).
        found.extend(oxgraft_providers::bedrock::file_secrets());
        // Credential header values a `[provider] headers_command` printed
        // (not ordinary headers such as `X-Org`), with their words and
        // encoded forms (GRAFT-0214, SPEC-0001 AC155, AC157).
        found.extend(oxgraft_providers::headers::secret_forms());
        found
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn vars(pairs: &[(&str, &str)]) -> impl Iterator<Item = (String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>().into_iter()
    }

    // GRAFT-0145: provider keys and tokens are collected; ordinary variables are not.
    #[test]
    fn provider_keys_and_tokens_are_secrets() {
        let found = values(
            vars(&[
                ("ANTHROPIC_API_KEY", "sk-ant-1"),
                ("ANTHROPIC_AUTH_TOKEN", "tok-2"),
                ("OPENROUTER_API_KEY", "or-3"),
                ("GITHUB_TOKEN", "ghp-4"),
                ("PATH", "/usr/bin:/bin"),
                ("HOME", "/home/someone"),
                ("TOKENIZERS_PARALLELISM", "false"),
            ]),
            &BTreeMap::new(),
        );
        assert_eq!(found, ["sk-ant-1", "tok-2", "or-3", "ghp-4"]);
    }

    // GRAFT-0145: an MCP server's tokens are secrets; its other settings are not.
    #[test]
    fn mcp_env_tokens_and_headers_are_secrets() {
        let server = ServerConfig {
            env: HashMap::from([
                ("GITHUB_PERSONAL_ACCESS_TOKEN".to_string(), "ghp-from-config".to_string()),
                ("NODE_ENV".to_string(), "production".to_string()),
            ]),
            headers: HashMap::from([("Authorization".to_string(), "Bearer abcdefgh12345678".to_string())]),
            ..ServerConfig::default()
        };
        let found = values(vars(&[]), &BTreeMap::from([("gh".to_string(), server)]));
        assert!(found.contains(&"ghp-from-config".to_string()), "{found:?}");
        assert!(found.contains(&"abcdefgh12345678".to_string()), "{found:?}");
        assert!(!found.contains(&"production".to_string()), "{found:?}");
        assert!(!found.contains(&"Bearer".to_string()), "{found:?}");
    }

    // GRAFT-0182, SPEC-0001 AC67: the AWS secret key, session token and
    // Bedrock API key are masked; the access key id and region are not secrets.
    #[test]
    fn aws_credentials_are_secrets() {
        let found = values(
            vars(&[
                ("AWS_ACCESS_KEY_ID", "AKIDEXAMPLE"),
                ("AWS_SECRET_ACCESS_KEY", "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY"),
                ("AWS_SESSION_TOKEN", "FwoGZXIvYXdzEXAMPLE"),
                ("AWS_BEARER_TOKEN_BEDROCK", "ABSKbedrockkey"),
                ("AWS_REGION", "us-east-1"),
            ]),
            &BTreeMap::new(),
        );
        assert_eq!(found, ["wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY", "FwoGZXIvYXdzEXAMPLE", "ABSKbedrockkey"]);
    }
}
