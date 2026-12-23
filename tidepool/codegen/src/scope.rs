//! Scope identities are issued and retired by [`crate::binding_table::BindingTable`].

/// A never-reused identity within a resident session.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ScopeId(pub u64);

impl ScopeId {
    /// The permanent flat session.
    pub const ROOT: ScopeId = ScopeId(0);

    #[must_use]
    pub fn is_root(self) -> bool {
        self == ScopeId::ROOT
    }
}
