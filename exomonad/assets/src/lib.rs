//! Immutable inputs embedded in Exomonad. The host owns runtime selection
//! and verification against these build-owned bytes.

include!(concat!(env!("OUT_DIR"), "/embedded_exomonad_haskell.rs"));
include!(concat!(env!("OUT_DIR"), "/dev_source_identity.rs"));
include!(concat!(env!("OUT_DIR"), "/scaffold_package.rs"));

pub static BROWSER_SOURCE_IDENTITY: &[u8] = include_bytes!(concat!(
    env!("OUT_DIR"),
    "/harness-browser-source-identity.json"
));

pub static BASE_PROMPT: &str = concat!(
    include_str!("../../prompts/base.md"),
    "\n\n",
    include_str!("../../prompts/api-guide.md")
);
pub static BASE_INSTRUCTIONS: &str = include_str!("../../prompts/base.md");
pub static API_GUIDE: &str = include_str!("../../prompts/api-guide.md");
pub static AGENT_PROMPT: &str = include_str!("../../prompts/agent.md");

#[cfg(test)]
mod scaffold_gitlink;
