//! Which model an event may name.
//!
//! A model id is whatever the agent CLI was started with, and not every id is
//! public: opencode and pi list the providers the user configured themselves
//! (a local `ollama/…`, a company gateway), a fine-tune carries its owner's
//! name, and a workflow spec takes any string. So an event names a model only
//! when the id is recognisably a public one, and says `custom` otherwise.
//!
//! The test is an allowlist on three things, and an id must pass all of them:
//! its characters, the vendors it is namespaced under, and the family its name
//! starts with. It errs toward `custom`: a public model missing from the lists
//! is reported as `custom` until it is added, which costs a dashboard a label
//! and nobody anything else.
//!
//! What it cannot catch is a private deployment named exactly like a public
//! model under a public vendor's namespace (`openai/gpt-internal`). The label
//! is not a secret boundary; it keeps out what is unmistakably someone's own.

/// What stands in for a model id that is not a public one.
pub const CUSTOM: &str = "custom";

/// Namespaces a public model id may sit under (`anthropic/claude-…`,
/// `openrouter/openai/gpt-…`): hosted catalogues with fixed, published ids.
/// Deliberately absent: anything that serves the user's own models or
/// deployment names (ollama, lmstudio, azure, bedrock, vertex, a gateway).
const PUBLIC_VENDORS: &[&str] = &[
    "anthropic",
    "cerebras",
    "deepseek",
    "github-copilot",
    "google",
    "groq",
    "meta-llama",
    "mistral",
    "mistralai",
    "moonshotai",
    "openai",
    "opencode",
    "openrouter",
    "qwen",
    "x-ai",
    "xai",
    "zai",
];

/// How a public model's name begins. A match must end the name or be followed
/// by something other than a letter, so `opus` covers `opus-4.1` and `opus[1m]`
/// but not `opusculum`.
const PUBLIC_FAMILIES: &[&str] = &[
    "auto",
    "big-pickle",
    "claude",
    "codestral",
    "codex",
    "composer",
    "deepseek",
    "default",
    "devstral",
    "fable",
    "gemini",
    "gemma",
    "glm",
    "gpt",
    "grok",
    "haiku",
    "kimi",
    "llama",
    "minimax",
    "mistral",
    "mythos",
    "o1",
    "o3",
    "o4",
    "opus",
    "opusplan",
    "qwen",
    "sonnet",
];

/// The longest id worth sending; public ids are far shorter.
const MAX_LEN: usize = 64;

/// `model` as telemetry may name it: the id itself, lowercased, when it is a
/// public model, and [`CUSTOM`] when it is not.
pub fn model_label(model: &str) -> String {
    let id = model.trim().to_ascii_lowercase();
    if is_public(&id) {
        id
    } else {
        CUSTOM.to_string()
    }
}

fn is_public(id: &str) -> bool {
    if id.is_empty() || id.len() > MAX_LEN || !id.chars().all(is_id_char) {
        return false;
    }
    let mut segments: Vec<&str> = id.split('/').collect();
    let Some(name) = segments.pop() else {
        return false;
    };
    segments
        .iter()
        .all(|vendor| PUBLIC_VENDORS.contains(vendor))
        && in_public_family(name)
}

/// The characters public ids are made of: `claude-opus-4.1`, `opus[1m]`,
/// `anthropic/claude-sonnet-4.5:beta`.
fn is_id_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || "-._:/[]".contains(c)
}

fn in_public_family(name: &str) -> bool {
    PUBLIC_FAMILIES.iter().any(|family| {
        name.strip_prefix(family)
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_lowercase()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_public_model_is_named() {
        for id in [
            "opus",
            "opus[1m]",
            "opusplan",
            "sonnet-5",
            "claude-opus-4-8",
            "gpt-5.5",
            "gpt-5.3-codex",
            "codex-auto-review",
            "o3-mini",
            "auto",
            "composer-1",
            "opencode/big-pickle",
            "anthropic/claude-sonnet-4-5",
            "openrouter/anthropic/claude-sonnet-4.5:beta",
        ] {
            assert_eq!(model_label(id), id, "{id}");
        }
        assert_eq!(model_label("  Claude-Opus-5-5 "), "claude-opus-5-5");
    }

    #[test]
    fn anything_else_is_custom() {
        for id in [
            "",
            "mystery",
            // The user's own provider, whatever the model under it is called.
            "ollama/gemma4:12b",
            "acme-gateway/claude-sonnet-4-5",
            "openrouter/acme/gpt-5",
            // A fine-tune carries its owner's name.
            "ft:gpt-4o-mini:acme:billing-bot:9abc",
            "openai/ft:gpt-4o:acme::9abc",
            // A family name inside a longer word, or not at the start.
            "opusculum",
            "internal-claude-proxy",
            // Not an id at all.
            "My Model",
            "/Users/someone/models/llama.gguf",
            "gpt-5\nsecret",
        ] {
            assert_eq!(model_label(id), CUSTOM, "{id:?}");
        }
        assert_eq!(model_label(&format!("gpt-{}", "5".repeat(MAX_LEN))), CUSTOM);
    }
}
