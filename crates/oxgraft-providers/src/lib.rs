//! Model providers (SPEC-0001). Pick one with a model string:
//! `anthropic/claude-opus-5-5`, `openai/<model>`, `ollama/<model>`,
//! `openrouter/<vendor>/<model>`, `bedrock/<bedrock model id>`, `vertex/<vertex model id>`,
//! `mock:<script.json>`, ...

pub mod anthropic;
mod awsfiles;
pub mod bedrock;
mod crypto;
pub mod eventstream;
pub mod fallback;
pub mod headers;
mod http;
pub mod mock;
pub mod openai;
pub mod sigv4;
pub mod vertex;

use oxgraft_seams::{ErrorKind, Provider, ProviderError};

/// A parsed model string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRef {
    pub provider: String,
    pub model: String,
}

/// Short names for current models (GRAFT-0065, as Claude Code and Aider accept
/// `opus`, `sonnet`, …). Update when new models ship.
pub const ALIASES: &[(&str, &str)] = &[
    ("opus", "anthropic/claude-opus-5-5"),
    ("sonnet", "anthropic/claude-sonnet-5-5"),
    ("haiku", "anthropic/claude-haiku-5-5"),
    ("fable", "anthropic/claude-fable-5-2"),
];

/// Parse `provider/model` (the model part may itself contain `/`), `mock:<path>`,
/// or a short alias from [`ALIASES`].
pub fn parse_model(spec: &str) -> Result<ModelRef, ProviderError> {
    let spec = spec.trim();
    if let Some(path) = spec.strip_prefix("mock:") {
        return Ok(ModelRef { provider: mock::ID.into(), model: path.into() });
    }
    // `bedrock:<id>` is accepted as well as `bedrock/<id>` (GRAFT-0182, GRAFT-0183).
    for platform in PLATFORMS {
        if let Some(model) = spec.strip_prefix(platform).and_then(|rest| rest.strip_prefix(':')) {
            return parse_model(&format!("{platform}/{model}"));
        }
    }
    if let Some((_, full)) = ALIASES.iter().find(|(alias, _)| alias.eq_ignore_ascii_case(spec)) {
        return parse_model(full);
    }
    let (provider, model) = spec.split_once('/').ok_or_else(|| {
        ProviderError::new(
            "oxgraft",
            ErrorKind::Config,
            format!(
                "model `{spec}` must look like provider/model, e.g. anthropic/{}, or be one of: {}",
                anthropic::DEFAULT_MODEL,
                ALIASES.iter().map(|(a, _)| *a).collect::<Vec<_>>().join(", ")
            ),
        )
    })?;
    if model.is_empty() {
        return Err(ProviderError::new("oxgraft", ErrorKind::Config, format!("model `{spec}` has no model name")));
    }
    if provider != anthropic::ID && !PLATFORMS.contains(&provider) && !openai::PRESETS.iter().any(|p| p.id == provider)
    {
        return Err(ProviderError::new(
            "oxgraft",
            ErrorKind::Config,
            format!("unknown provider `{provider}` (known: {})", known_providers().join(", ")),
        ));
    }
    Ok(ModelRef { provider: provider.into(), model: model.into() })
}

/// Cloud platforms serving Claude in the Anthropic Messages format.
const PLATFORMS: &[&str] = &[bedrock::ID, vertex::ID];

pub fn known_providers() -> Vec<&'static str> {
    let mut ids = vec![anthropic::ID];
    ids.extend(PLATFORMS);
    ids.extend(openai::PRESETS.iter().map(|p| p.id));
    ids.push("mock:<script.json>");
    ids
}

/// Options that some providers honour.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Anthropic `output_config.effort` (low, medium, high, xhigh, max).
    pub effort: Option<String>,
    /// Don't request adaptive thinking from Anthropic models (GRAFT-0071).
    pub no_thinking: bool,
    /// The workspace: a helper program found inside it (Vertex's `gcloud`)
    /// is never run, since a sandboxed command could have planted it (review
    /// fix S1, iteration 335). The current directory is always excluded too.
    pub workspace: Option<std::path::PathBuf>,
    /// `[provider] headers_command` (GRAFT-0214): extra request headers for
    /// the providers it names; the others never see them.
    pub headers: Option<std::sync::Arc<headers::HeadersCommand>>,
}

/// Build the provider for a model reference.
pub fn build(model: &ModelRef, options: &Options) -> Result<Box<dyn Provider>, ProviderError> {
    if model.provider == mock::ID {
        return Ok(Box::new(mock::Mock::from_file(&model.model)?));
    }
    let helper = options.headers.clone().filter(|h| h.applies_to(&model.provider));
    if model.provider == anthropic::ID {
        return Ok(Box::new(
            anthropic::Anthropic::from_env_with(options.effort.clone(), helper)?.with_thinking(!options.no_thinking),
        ));
    }
    if model.provider == bedrock::ID {
        return Ok(Box::new(bedrock::Bedrock::from_env(options.effort.clone())?.with_thinking(!options.no_thinking)));
    }
    if model.provider == vertex::ID {
        return Ok(Box::new(
            vertex::Vertex::from_env_in(options.effort.clone(), options.workspace.as_slice())?
                .with_thinking(!options.no_thinking),
        ));
    }
    let preset = openai::PRESETS.iter().find(|p| p.id == model.provider).copied().ok_or_else(|| {
        ProviderError::new("oxgraft", ErrorKind::Config, format!("unknown provider {}", model.provider))
    })?;
    Ok(Box::new(openai::OpenAiCompatible::from_env_with(preset, helper)?))
}

impl ModelRef {
    /// The model as a model string, e.g. `anthropic/claude-opus-5-5`.
    pub fn label(&self) -> String {
        if self.provider == mock::ID {
            format!("mock:{}", self.model)
        } else {
            format!("{}/{}", self.provider, self.model)
        }
    }

    /// Which credentials the model uses: those of its provider (each mock
    /// script is its own).
    fn key(&self) -> String {
        if self.provider == mock::ID { self.label() } else { self.provider.clone() }
    }
}

/// Wrap `primary` (already built for `model`) in a fallback chain of the
/// models in `fallback` (GRAFT-0200, SPEC-0001 AC109). An entry that does not
/// parse is an error; one that can't be built (no key) or repeats an earlier
/// model is left out with a warning. With no usable fallback, `primary` is
/// returned unwrapped, so behaviour is unchanged.
pub fn with_fallback(
    model: &ModelRef,
    primary: Box<dyn Provider>,
    fallback: &[String],
    options: &Options,
    notify: std::sync::Arc<dyn Fn(&fallback::Notice) + Send + Sync>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    warnings: &mut Vec<String>,
) -> Result<Box<dyn Provider>, ProviderError> {
    let mut members = vec![fallback::Member {
        label: model.label(),
        model: model.model.clone(),
        key: model.key(),
        provider: primary,
    }];
    for spec in fallback {
        let next = parse_model(spec).map_err(|e| {
            ProviderError::new("oxgraft", ErrorKind::Config, format!("fallback `{spec}`: {}", e.message))
        })?;
        if members.iter().any(|m| m.label == next.label()) {
            warnings.push(format!("fallback `{spec}` is already in the chain; left out"));
            continue;
        }
        match build(&next, options) {
            Ok(provider) => members.push(fallback::Member {
                label: next.label(),
                model: next.model.clone(),
                key: next.key(),
                provider,
            }),
            Err(e) => warnings.push(format!("fallback `{spec}` left out: {}", e.message)),
        }
    }
    if members.len() == 1 {
        return Ok(members.pop().map(|m| m.provider).expect("the primary is always there"));
    }
    Ok(Box::new(fallback::Chain::new(members, notify).with_cancel(cancel)))
}

#[cfg(test)]
mod tests {
    use super::*;

    // SPEC-0001 AC1
    #[test]
    fn parses_model_strings() {
        assert_eq!(
            parse_model("anthropic/claude-opus-5-5").unwrap(),
            ModelRef { provider: "anthropic".into(), model: "claude-opus-5-5".into() }
        );
        assert_eq!(parse_model("openrouter/vendor/model").unwrap().model, "vendor/model");
        assert_eq!(parse_model("mock:tests/a.json").unwrap().provider, "mock");
        let err = parse_model("nope/x").unwrap_err();
        assert!(err.message.contains("anthropic"), "{err}");
        assert!(parse_model("noslash").unwrap_err().message.contains("opus, sonnet"));
        // GRAFT-0065: aliases
        assert_eq!(
            parse_model("sonnet").unwrap(),
            ModelRef { provider: "anthropic".into(), model: "claude-sonnet-5-5".into() }
        );
        assert_eq!(parse_model(" Opus ").unwrap().model, "claude-opus-5-5");
        assert!(parse_model("openai/").is_err());
    }

    // GRAFT-0200, SPEC-0001 AC109, AC116: with no usable fallback the provider
    // is returned as it was; bad entries are errors, unbuildable ones warnings.
    #[test]
    fn fallback_chains_are_built_only_when_needed() {
        let dir = std::env::temp_dir().join(format!("oxgraft-fallback-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("a.json");
        std::fs::write(&script, r#"{"turns":[{"text":"hi"}]}"#).unwrap();
        let spec = format!("mock:{}", script.display());
        let model = parse_model(&spec).unwrap();
        let build_with = |fallback: &[String], warnings: &mut Vec<String>| {
            let primary = build(&model, &Options::default()).unwrap();
            with_fallback(
                &model,
                primary,
                fallback,
                &Options::default(),
                std::sync::Arc::new(|_| {}),
                Default::default(),
                warnings,
            )
        };
        let mut warnings = Vec::new();
        let p = build_with(&[spec.clone(), "mock:/no/such/script.json".into()], &mut warnings).unwrap();
        assert_eq!(p.id(), "mock");
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("already in the chain"));
        assert!(warnings[1].contains("left out"));
        let Err(e) = build_with(&["nope/x".into()], &mut warnings) else { panic!("a bad entry is an error") };
        assert!(e.message.contains("fallback `nope/x`"), "{e}");
        assert_eq!(model.label(), spec);
        assert_eq!(parse_model("sonnet").unwrap().label(), "anthropic/claude-sonnet-5-5");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // GRAFT-0182, SPEC-0001 AC60: Bedrock model strings, `/` or `:` form; the
    // model id keeps its own `:` and `/` (inference profile ARNs).
    #[test]
    fn parses_bedrock_model_strings() {
        let id = "us.anthropic.claude-sonnet-4-5-20250929-v1:0";
        for spec in [format!("bedrock/{id}"), format!("bedrock:{id}")] {
            assert_eq!(parse_model(&spec).unwrap(), ModelRef { provider: "bedrock".into(), model: id.into() });
        }
        let arn = "arn:aws:bedrock:us-east-1:1:inference-profile/us.anthropic.claude-opus-4-6-v1";
        assert_eq!(parse_model(&format!("bedrock/{arn}")).unwrap().model, arn);
        assert!(parse_model("bedrock:").is_err());
        assert!(known_providers().contains(&"bedrock"));
    }

    // GRAFT-0183, SPEC-0001 AC70: Vertex model strings, `/` or `:` form.
    #[test]
    fn parses_vertex_model_strings() {
        let id = "claude-sonnet-4-5@20250929";
        for spec in [format!("vertex/{id}"), format!("vertex:{id}")] {
            assert_eq!(parse_model(&spec).unwrap(), ModelRef { provider: "vertex".into(), model: id.into() });
        }
        assert!(parse_model("vertex/").is_err());
        assert!(known_providers().contains(&"vertex"));
    }
}
