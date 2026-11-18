const HOSTED_DESCRIPTION_LIMIT: usize = 1024;
const HASKELL_TOOL_INSTRUCTIONS: &str = include_str!("../../prompts/haskell-tool-instructions.md");

const fn utf8_char_count(value: &str) -> usize {
    let bytes = value.as_bytes();
    let mut index = 0;
    let mut count = 0;
    while index < bytes.len() {
        if bytes[index] & 0b1100_0000 != 0b1000_0000 {
            count += 1;
        }
        index += 1;
    }
    count
}

const _: () = assert!(
    utf8_char_count(HASKELL_TOOL_INSTRUCTIONS) <= HOSTED_DESCRIPTION_LIMIT,
    "hosted Haskell tool instructions exceed the provider limit"
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PromptId {
    HaskellToolInstructions,
}

impl PromptId {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 1] = [Self::HaskellToolInstructions];

    pub(crate) fn artifact(self) -> PromptArtifact {
        match self {
            Self::HaskellToolInstructions => PromptArtifact {
                id: self,
                role: PromptRole::HostedToolInstructions,
                body: HASKELL_TOOL_INSTRUCTIONS,
            },
        }
    }

    pub(crate) fn body(self) -> &'static str {
        self.artifact().body
    }
}

/// Fingerprint of the shared hosted Haskell usage instructions. Per-tool
/// descriptions belong to the typed declarations supplied by the AgentSpec
/// and the actor-local builtins; this digest does not cover those declarations.
/// The composition root combines this with its base and agent prompt digest.
pub fn hosted_prompt_fingerprint() -> String {
    let mut hasher = blake3::Hasher::new();
    let body = PromptId::HaskellToolInstructions.body();
    hasher.update(&(body.len() as u64).to_le_bytes());
    hasher.update(body.as_bytes());
    hasher.finalize().to_hex().to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PromptRole {
    HostedToolInstructions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PromptArtifact {
    pub(crate) id: PromptId,
    pub(crate) role: PromptRole,
    pub(crate) body: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_complete_nonempty_and_layer_typed() {
        let artifacts = PromptId::ALL.map(PromptId::artifact);
        assert_eq!(artifacts.map(|artifact| artifact.id), PromptId::ALL);
        assert!(artifacts
            .iter()
            .all(|artifact| !artifact.body.trim().is_empty()));
        assert_eq!(
            artifacts.map(|artifact| artifact.role),
            [PromptRole::HostedToolInstructions]
        );
        assert!(artifacts
            .iter()
            .all(|artifact| artifact.body.chars().count() <= HOSTED_DESCRIPTION_LIMIT));
        assert_eq!(hosted_prompt_fingerprint().len(), 64);
    }
}
