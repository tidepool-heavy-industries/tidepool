//! Generation-addressed declaration ancestry and the GHC-selected names
//! visible through each lexical tip. Reservations have no visible surface.
//! Committed slots carry checked authored, joined or recovered evidence.

use std::collections::BTreeMap;
use std::sync::Arc;

use tidepool_repr::{Generation, SessionModule};

use super::SourceImports;

/// A name a declaration turn brings into scope, as classified by GHC.
///
/// `Value` is a function/value binder (`slug`). `Type` is a type/data
/// constructor head plus its data-constructor children (`Foo` with `[A, B]`),
/// so it can be rendered as `Foo(..)` for both export and `hiding`. `Class`
/// is a typeclass head with its method names, rendered as `Class(..)` so
/// that later `instance` declarations can see the methods.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportItem {
    /// A function/value binder.
    Value { name: String },
    /// A GHC pattern synonym in the constructor namespace.
    Pattern { name: String },
    /// A type/data constructor head plus its data-constructor children.
    Type { name: String, cons: Vec<String> },
    /// A typeclass head plus its method names.
    Class { name: String, methods: Vec<String> },
}

/// The namespace-level kind of one GHC-reported declaration export.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeclarationKind {
    Value,
    Type,
    Class,
}

impl DeclarationKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            DeclarationKind::Value => "value",
            DeclarationKind::Type => "type",
            DeclarationKind::Class => "class",
        }
    }
}

/// Operators require parentheses in explicit import and hiding lists.
fn op_wrap(name: &str) -> String {
    match name.chars().next() {
        Some(c) if c.is_alphanumeric() || c == '_' || c == '(' => name.to_string(),
        _ => format!("({name})"),
    }
}

impl TryFrom<&tidepool_toolchain::declaration_join::DeclarationExport> for ExportItem {
    type Error = crate::CompileError;

    fn try_from(
        export: &tidepool_toolchain::declaration_join::DeclarationExport,
    ) -> Result<Self, Self::Error> {
        use tidepool_toolchain::declaration_join::{DeclarationKind, ExportNamespace};
        if export.head.record_parent.is_some() {
            return Err(crate::CompileError::ExtractFailed(
                "certified field-parent declaration head is unsupported by the runtime export projection".into(),
            ));
        }
        let name = export.head.occurrence.clone();
        let children = || {
            export
                .children
                .iter()
                .map(|child| child.occurrence.clone())
                .collect()
        };
        Ok(match (export.kind, export.head.namespace) {
            (DeclarationKind::Value, ExportNamespace::Value) if export.children.is_empty() => {
                Self::Value { name }
            }
            (DeclarationKind::Value, ExportNamespace::Constructor)
                if export.children.is_empty() =>
            {
                Self::Pattern { name }
            }
            (DeclarationKind::Type, ExportNamespace::Type) => Self::Type {
                name,
                cons: children(),
            },
            (DeclarationKind::Class, ExportNamespace::Type) => Self::Class {
                name,
                methods: children(),
            },
            _ => {
                return Err(crate::CompileError::ExtractFailed(
                    "certified declaration export has an unsupported kind or namespace".into(),
                ))
            }
        })
    }
}

impl ExportItem {
    pub(crate) fn head_namespace(&self) -> tidepool_toolchain::declaration_join::ExportNamespace {
        use tidepool_toolchain::declaration_join::ExportNamespace;
        match self {
            Self::Value { .. } => ExportNamespace::Value,
            Self::Pattern { .. } => ExportNamespace::Constructor,
            Self::Type { .. } | Self::Class { .. } => ExportNamespace::Type,
        }
    }
    /// The closed declaration kind GHC assigned this export.
    #[must_use]
    pub fn kind(&self) -> DeclarationKind {
        match self {
            ExportItem::Value { .. } | ExportItem::Pattern { .. } => DeclarationKind::Value,
            ExportItem::Type { .. } => DeclarationKind::Type,
            ExportItem::Class { .. } => DeclarationKind::Class,
        }
    }

    /// The head identifier (the value name, the type/class name).
    #[must_use]
    pub fn head_name(&self) -> &str {
        match self {
            ExportItem::Value { name }
            | ExportItem::Pattern { name }
            | ExportItem::Type { name, .. }
            | ExportItem::Class { name, .. } => name,
        }
    }

    /// Value-namespace names this declaration replaces in the live binding plane.
    /// Type and class heads coexist with values of the same occurrence.
    pub(crate) fn value_names(&self) -> impl Iterator<Item = &str> {
        let head = match self {
            Self::Value { name } => Some(name.as_str()),
            _ => None,
        };
        let children: &[String] = match self {
            Self::Type { cons, .. } => cons,
            Self::Class { methods, .. } => methods,
            Self::Value { .. } | Self::Pattern { .. } => &[],
        };
        head.into_iter().chain(children.iter().map(String::as_str))
    }

    /// Every identifier this item introduces: the head plus constructors or methods.
    /// Used to decide whether a later turn redefines (shadows) this item.
    pub fn all_names(&self) -> impl Iterator<Item = &str> {
        let head = std::iter::once(self.head_name());
        let cons: Box<dyn Iterator<Item = &str>> = match self {
            ExportItem::Type { cons, .. } => Box::new(cons.iter().map(String::as_str)),
            ExportItem::Class { methods, .. } => Box::new(methods.iter().map(String::as_str)),
            ExportItem::Value { .. } | ExportItem::Pattern { .. } => Box::new(std::iter::empty()),
        };
        head.chain(cons)
    }

    /// Render this item as an export-list / `hiding`-list entry. A value is its
    /// bare name; a type with constructors exports via `(..)` so the value shape
    /// stays usable; a type synonym (no constructors) renders as a bare head
    /// (GHC rejects `Synonym(..)` for synonyms); a class always renders as
    /// `Class(..)` so later instances can see its methods.
    #[must_use]
    pub fn render_entry(&self) -> String {
        let (name, children) = match self {
            Self::Value { name } => return op_wrap(name),
            Self::Pattern { name } => return format!("pattern {}", op_wrap(name)),
            Self::Type { name, cons } => (name, !cons.is_empty()),
            Self::Class { name, .. } => (name, true),
        };
        let head = op_wrap(name);
        // GHC accepts a constructor operator such as (:+:)(..) without
        // ExplicitNamespaces. A variable operator still needs a type prefix.
        let prefix = if head.starts_with('(') && !(children && head.starts_with("(:")) {
            "type "
        } else {
            ""
        };
        let suffix = if children { "(..)" } else { "" };
        format!("{prefix}{head}{suffix}")
    }
}

/// Replace complete export groups by namespace and head name. Constructor or method
/// collisions between different heads remain for GHC to diagnose.
pub(super) fn extend_exports_by_head(exports: &mut Vec<ExportItem>, introduced: &[ExportItem]) {
    for item in introduced {
        exports.retain(|prior| {
            prior.head_name() != item.head_name() || prior.head_namespace() != item.head_namespace()
        });
        exports.push(item.clone());
    }
}

/// Compose selected compiler identities, never identities reconstructed from source heads.
/// Replacements remove complete groups in the same namespace; hidden instance and
/// family evidence remains owned independently by the declaration certificates.
pub(super) fn extend_authored_exports(
    selected: &mut Vec<tidepool_toolchain::declaration_join::DeclarationExport>,
    introduced: &[tidepool_toolchain::declaration_join::DeclarationExport],
) {
    for export in introduced {
        selected.retain(|prior| {
            prior.head.namespace != export.head.namespace
                || prior.head.occurrence != export.head.occurrence
        });
        selected.push(export.clone());
    }
}

/// Lexical observations at an admitted generation. Authored turns extend their
/// parent. Joins and restored tips carry the compiler-selected surface in full.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclTurn {
    pub workbench_imports: SourceImports,
    /// The exportable binders this turn introduces (from GHC).
    pub items: Vec<ExportItem>,
    /// The previous declaration in this scope's lexical ancestry.
    pub parent: Option<Generation>,
}

/// The sparse generation-addressed declaration graph. A reserved identity
/// has no lexical meaning until a certified join commits it.
#[derive(Clone, Debug)]
pub struct DeclLog {
    /// Changes when committed declaration facts are installed or restored.
    /// Zero records exhaustion of the fact revision space.
    revision: u64,
    /// Highest consumed identity, including failed candidates and burned floors.
    /// Durable reservation tails belong to SessionLib, never this sparse log.
    high_water: Generation,
    /// Sparse generation-addressed nodes; abandoned reservations remain
    /// allocated without retaining empty vector slots up to high_water.
    turns: BTreeMap<Generation, DeclarationSlot>,
}

#[derive(Clone, Debug)]
enum DeclarationSlot {
    Reserved,
    CertifiedAuthored {
        turn: DeclTurn,
        prepared: Arc<super::lexical_projection::PreparedAuthoredDeclaration>,
    },
    Joined(JoinedDeclaration),
    Recovered(RecoveredDeclaration),
}

/// A compiler-certified merged declaration interface with a public lexical
/// parent and exact private module provenance. Its interface artifact is
/// retained by the toolchain cache; there is deliberately no source renderer.
#[derive(Clone, Debug)]
pub(crate) struct JoinedDeclaration {
    pub turn: DeclTurn,
    pub evidence: super::paired_publication::PublicationEvidence,
    pub surface: AdmittedDeclarationSurface,
}

/// A source-free public tip restored from the compiler's retained-artifact
/// readback. Its original module identity is never allocated again.
#[derive(Clone, Debug)]
pub(crate) struct RecoveredDeclaration {
    pub turn: DeclTurn,
    pub evidence: Arc<tidepool_toolchain::declaration_join::RecoveredDeclarationTip>,
    pub surface: AdmittedDeclarationSurface,
}

pub(crate) use tidepool_toolchain::declaration_join::AdmittedDeclarationSurface;

/// Prepared reserved slots contain only the newly admitted range. The existing
/// declaration graph stays in its sole owner until the range is confirmed.
pub(crate) struct PreparedDeclarationReservations {
    previous_high_water: Generation,
    previous_revision: u64,
    high_water: Generation,
    revision: u64,
    slots: BTreeMap<Generation, DeclarationSlot>,
    generations: Vec<Generation>,
}

/// A validated replacement for an existing reserved slot. Publication can move
/// this payload into the log after COMMIT without allocating or cloning facts.
pub(crate) struct PreparedDeclarationCommit {
    generation: Generation,
    slot: DeclarationSlot,
}

static_assertions::assert_not_impl_any!(PreparedDeclarationCommit: Clone, Copy);

impl DeclLog {
    pub(crate) fn prepare_reservations(
        &self,
        count: usize,
    ) -> Option<PreparedDeclarationReservations> {
        let count_u64 = u64::try_from(count).ok()?;
        let high_water = Generation(self.high_water.0.checked_add(count_u64)?);
        let revision = self.revision;
        let mut generations = Vec::new();
        generations.try_reserve_exact(count).ok()?;
        let mut slots = BTreeMap::new();
        for offset in 0..count_u64 {
            let generation = Generation(self.high_water.0 + offset + 1);
            generations.push(generation);
            slots.insert(generation, DeclarationSlot::Reserved);
        }
        Some(PreparedDeclarationReservations {
            previous_high_water: self.high_water,
            previous_revision: self.revision,
            high_water,
            revision,
            slots,
            generations,
        })
    }

    pub(crate) fn commit_reservations(
        &mut self,
        reservations: PreparedDeclarationReservations,
    ) -> Vec<Generation> {
        assert_eq!(self.high_water, reservations.previous_high_water);
        assert_eq!(self.revision, reservations.previous_revision);
        for (generation, slot) in reservations.slots {
            assert!(self.turns.insert(generation, slot).is_none());
        }
        self.high_water = reservations.high_water;
        self.revision = reservations.revision;
        reservations.generations
    }
    /// An empty log (`Generation(0)`, no turns).
    #[must_use]
    pub fn new() -> DeclLog {
        DeclLog {
            revision: 1,
            high_water: Generation(0),
            turns: BTreeMap::new(),
        }
    }

    pub(crate) fn publication_revision(&self) -> Option<u64> {
        (self.revision != 0).then_some(self.revision)
    }

    fn advance_revision(&mut self) {
        self.revision = if self.revision == 0 {
            0
        } else {
            self.revision.checked_add(1).unwrap_or(0)
        };
    }

    /// Highest allocated generation. This includes invisible reservations and
    /// is not a public visibility version.
    #[must_use]
    pub fn generation(&self) -> Generation {
        self.high_water
    }

    /// Carry burned identities into a new incarnation before any declaration
    /// is admitted. Recovery must not create a different module at an old G<n>.
    pub(crate) fn restore_high_water(&mut self, high_water: Generation) -> bool {
        if !self.turns.is_empty() || self.high_water != Generation(0) {
            return false;
        }
        self.high_water = high_water;
        true
    }

    /// Burn a known durable allocation floor without creating reserved slots.
    /// Already exposed identities remain burned; only the unissued tail moves.
    pub(crate) fn burn_to(&mut self, floor: Generation) {
        assert!(floor >= self.high_water);
        if floor != self.high_water {
            self.high_water = floor;
        }
    }

    pub(crate) fn restore_recovered(
        &mut self,
        generation: Generation,
        kind: super::recovery::RecoveryNodeKind,
        recovered: RecoveredDeclaration,
    ) -> bool {
        let original_matches = match kind {
            super::recovery::RecoveryNodeKind::Authored => {
                recovered.evidence.authored_generation() == Some(generation.0)
            }
            super::recovery::RecoveryNodeKind::Join => {
                // A join's protected nominal root can be a reused Surface.H
                // interface; the durable graph owns its logical generation.
                recovered.evidence.authored_generation().is_none()
            }
        };
        if generation.0 == 0
            || generation > self.high_water
            || self.turns.contains_key(&generation)
            || recovered.turn.parent.is_some()
            || !original_matches
        {
            return false;
        }
        self.turns
            .insert(generation, DeclarationSlot::Recovered(recovered));
        self.advance_revision();
        true
    }

    /// Allocate an immutable module identity before an off-checkout join
    /// validation. A failed candidate leaves this slot reserved forever.
    pub(crate) fn reserve(&mut self) -> Generation {
        let generation = self.next_generation();
        self.turns.insert(generation, DeclarationSlot::Reserved);
        generation
    }

    pub(crate) fn is_reserved(&self, generation: Generation) -> bool {
        matches!(self.turns.get(&generation), Some(DeclarationSlot::Reserved))
    }

    fn prepare_reserved_commit(
        &self,
        generation: Generation,
        slot: DeclarationSlot,
    ) -> Result<PreparedDeclarationCommit, super::SessionError> {
        let turn = match &slot {
            DeclarationSlot::CertifiedAuthored { turn, .. } => turn,
            DeclarationSlot::Joined(joined) => &joined.turn,
            _ => return Err(super::SessionTransitionReason::WrongPhase.into()),
        };
        if generation.0 == 0 || !self.is_reserved(generation) {
            return Err(super::SessionTransitionReason::WrongPhase.into());
        }
        if let Some(parent) = turn.parent {
            if parent.0 >= generation.0 || self.turn(parent).is_none() {
                return Err(
                    super::DeclarationFactsFailure::InvalidParent { generation, parent }.into(),
                );
            }
        }
        Ok(PreparedDeclarationCommit { generation, slot })
    }

    pub(crate) fn prepare_certified_authored_commit(
        &self,
        generation: Generation,
        turn: DeclTurn,
        prepared: Arc<super::lexical_projection::PreparedAuthoredDeclaration>,
    ) -> Result<PreparedDeclarationCommit, super::SessionError> {
        if prepared.generation != generation {
            return Err(super::DeclarationFactsFailure::AuthoredGeneration {
                expected: generation,
                actual: prepared.generation,
            }
            .into());
        }
        let expected_parent = turn.parent.unwrap_or(Generation(0));
        if prepared.parent != expected_parent {
            return Err(super::DeclarationFactsFailure::AuthoredParent {
                generation,
                expected: expected_parent,
                actual: prepared.parent,
            }
            .into());
        }
        let owner = prepared.evidence.product().owner();
        if owner.module != SessionModule::lib(generation).module_name() {
            return Err(super::DeclarationFactsFailure::AuthoredOwner {
                generation,
                actual: tidepool_toolchain::declaration_join::ExactModuleIdentity {
                    unit: owner.unit.clone(),
                    module: owner.module.clone(),
                },
            }
            .into());
        }
        self.prepare_reserved_commit(
            generation,
            DeclarationSlot::CertifiedAuthored { turn, prepared },
        )
    }

    pub(crate) fn prepare_joined_commit(
        &self,
        generation: Generation,
        joined: JoinedDeclaration,
    ) -> Result<PreparedDeclarationCommit, super::SessionError> {
        if !joined.evidence.matches_generation(generation) {
            return Err(super::DeclarationFactsFailure::JoinedGeneration { generation }.into());
        }
        self.prepare_reserved_commit(generation, DeclarationSlot::Joined(joined))
    }

    pub(crate) fn activate_prepared_commit(&mut self, prepared: PreparedDeclarationCommit) {
        let slot = self
            .turns
            .get_mut(&prepared.generation)
            .expect("preprepared declaration slot exists");
        assert!(matches!(slot, DeclarationSlot::Reserved));
        *slot = prepared.slot;
        self.advance_revision();
    }

    pub(crate) fn projection_at(
        &self,
        generation: Generation,
    ) -> Option<&Arc<super::CertifiedDeclarationProjection>> {
        match self.turns.get(&generation)? {
            DeclarationSlot::CertifiedAuthored { prepared, .. } => Some(&prepared.projection),
            DeclarationSlot::Joined(joined) => joined.evidence.projection(),
            _ => None,
        }
    }

    pub(crate) fn joined_evidence_at(
        &self,
        generation: Generation,
    ) -> Option<Arc<tidepool_toolchain::declaration_join::AcceptedJoin>> {
        match self.turns.get(&generation)? {
            DeclarationSlot::Joined(joined) => Some(joined.evidence.composition().join().clone()),
            DeclarationSlot::Reserved
            | DeclarationSlot::CertifiedAuthored { .. }
            | DeclarationSlot::Recovered(_) => None,
        }
    }

    pub(crate) fn certified_authored_at(
        &self,
        generation: Generation,
    ) -> Option<&tidepool_toolchain::declaration_join::CertifiedAuthoredDeclaration> {
        match self.turns.get(&generation)? {
            DeclarationSlot::CertifiedAuthored { prepared, .. } => Some(&prepared.evidence),
            _ => None,
        }
    }

    pub(crate) fn certified_authored_arc_at(
        &self,
        generation: Generation,
    ) -> Option<Arc<tidepool_toolchain::declaration_join::CertifiedAuthoredDeclaration>> {
        match self.turns.get(&generation)? {
            DeclarationSlot::CertifiedAuthored { prepared, .. } => Some(prepared.evidence.clone()),
            _ => None,
        }
    }

    pub(crate) fn joined_context_at(
        &self,
        generation: Generation,
    ) -> Option<Arc<tidepool_toolchain::declaration_join::ExactDeclarationContext>> {
        match self.turns.get(&generation)? {
            DeclarationSlot::Joined(joined) => {
                Some(joined.evidence.composition().context().clone())
            }
            DeclarationSlot::CertifiedAuthored { prepared, .. } => {
                Some(prepared.projection.context().clone())
            }
            DeclarationSlot::Recovered(recovered) => Some(recovered.evidence.context().clone()),
            _ => None,
        }
    }

    pub(crate) fn retained_value_generation_high_water(&self) -> Generation {
        self.turns
            .keys()
            .filter_map(|generation| self.joined_context_at(*generation))
            .flat_map(|context| context.value_interfaces())
            .filter(|interface| interface.interface().unit() == "main")
            .filter_map(|interface| {
                interface
                    .interface()
                    .module()
                    .strip_prefix("Tidepool.Session.Val.G")?
                    .parse::<u64>()
                    .ok()
            })
            .max()
            .map(Generation)
            .unwrap_or(Generation(0))
    }

    /// Original selected export identities certified at this exact lexical tip.
    /// A joined wrapper's generation does not identify the definitions it exports.
    #[cfg(test)]
    pub(crate) fn certified_exports_at(
        &self,
        generation: Generation,
    ) -> Option<&[tidepool_toolchain::declaration_join::DeclarationExport]> {
        match self.turns.get(&generation)? {
            DeclarationSlot::CertifiedAuthored { prepared, .. } => {
                Some(prepared.projection.receipt().exports())
            }
            DeclarationSlot::Joined(joined) => Some(joined.evidence.composition().join().exports()),
            DeclarationSlot::Recovered(recovered) => Some(recovered.evidence.exports()),
            DeclarationSlot::Reserved => None,
        }
    }

    pub(crate) fn admitted_surface_at(
        &self,
        generation: Generation,
    ) -> Option<&AdmittedDeclarationSurface> {
        match self.turns.get(&generation)? {
            DeclarationSlot::Joined(joined) => Some(&joined.surface),
            DeclarationSlot::CertifiedAuthored { prepared, .. } => Some(&prepared.surface),
            DeclarationSlot::Recovered(recovered) => Some(&recovered.surface),
            _ => None,
        }
    }

    pub(crate) fn joined_at(&self, generation: Generation) -> Option<&JoinedDeclaration> {
        match self.turns.get(&generation)? {
            DeclarationSlot::Joined(joined) => Some(joined),
            _ => None,
        }
    }

    pub(crate) fn recovered_at(&self, generation: Generation) -> Option<&RecoveredDeclaration> {
        match self.turns.get(&generation)? {
            DeclarationSlot::Recovered(recovered) => Some(recovered),
            _ => None,
        }
    }

    fn next_generation(&mut self) -> Generation {
        self.high_water = Generation(
            self.high_water
                .0
                .checked_add(1)
                .expect("declaration generation exhausted"),
        );
        self.high_water
    }

    pub fn turn(&self, generation: Generation) -> Option<&DeclTurn> {
        match self.turns.get(&generation)? {
            DeclarationSlot::CertifiedAuthored { turn, .. } => Some(turn),
            DeclarationSlot::Joined(joined) => Some(&joined.turn),
            DeclarationSlot::Recovered(recovered) => Some(&recovered.turn),
            DeclarationSlot::Reserved => None,
        }
    }

    /// Follow lexical parents to the root and return the chain oldest first.
    pub(crate) fn chain_from_root(&self, tip: Generation) -> Vec<Generation> {
        self.suffix_after(Generation(0), tip)
            .expect("scope tip must reference a committed declaration chain")
            .expect("the root is an ancestor of every declaration")
    }

    /// Oldest-first changes after `base` through `tip`. Two committed tips on
    /// different branches have no such suffix. An uncommitted turn is an error.
    pub(super) fn suffix_after(
        &self,
        base: Generation,
        mut tip: Generation,
    ) -> Result<Option<Vec<Generation>>, super::SessionError> {
        if base.0 != 0 && self.turn(base).is_none() {
            return Err(super::SessionError::StaleStagedDeclaration);
        }
        let mut suffix = Vec::new();
        while tip != base {
            if tip == Generation(0) {
                return Ok(None);
            }
            let turn = self
                .turn(tip)
                .ok_or(super::SessionError::StaleStagedDeclaration)?;
            if let Some(parent) = turn.parent {
                if parent.0 == 0 || parent.0 >= tip.0 {
                    return Err(super::DeclarationFactsFailure::InvalidParent {
                        generation: tip,
                        parent,
                    }
                    .into());
                }
            }
            suffix.push(tip);
            tip = turn.parent.unwrap_or(Generation(0));
        }
        suffix.reverse();
        Ok(Some(suffix))
    }

    /// The currently in-scope declaration heads (value/type/class names) paired
    /// with the generation of their LATEST defining turn (latest-wins across
    /// turns, mirroring the eval-time module scoping), as seen from `tip` —
    /// walks `tip`'s parent chain rather than assuming the log is one flat
    /// history. Lets a caller with several tips in flight (one per scope)
    /// query each independently. Backs the persistent declaration environment half of the
    /// `tidepool://session/bindings` live-state snapshot.
    #[must_use]
    pub fn current_heads_at(&self, tip: Generation) -> Vec<(String, u64)> {
        self.current_items_at(tip)
            .into_iter()
            .map(|(item, generation)| (item.head_name().to_string(), generation))
            .collect()
    }

    /// The exact current export items paired with their defining generation.
    /// This is the metadata-preserving form of [`Self::current_heads_at`].
    #[must_use]
    pub fn current_items_at(&self, tip: Generation) -> Vec<(ExportItem, u64)> {
        let mut map = BTreeMap::new();
        for g in self.chain_from_root(tip) {
            let turn = self
                .turn(g)
                .expect("scope chain contains only committed nodes");
            for item in &turn.items {
                map.insert(
                    (item.head_namespace(), item.head_name().to_owned()),
                    (item.clone(), g.0),
                );
            }
        }
        map.into_values().collect()
    }

    /// Visible export groups in introduction order, with the latest definition
    /// of each head in its own namespace.
    pub(crate) fn exports_at(&self, tip: Generation) -> Vec<ExportItem> {
        let mut exports = Vec::new();
        for g in self.chain_from_root(tip) {
            let turn = self
                .turn(g)
                .expect("scope chain contains only committed nodes");
            extend_exports_by_head(&mut exports, &turn.items);
        }
        exports
    }
}

impl Default for DeclLog {
    fn default() -> Self {
        Self::new()
    }
}

/// Declaration preamble data for source generation and dialect checks.
/// Resident notebooks supply the live preamble with each checked cell.
#[derive(Clone, Debug)]
pub struct ModuleEnv {
    /// The `{-# LANGUAGE … #-}` pragma block (one line, no trailing newline).
    pub pragmas: String,
    /// Complete Haskell import lines in declaration order.
    pub imports: Vec<String>,
}

impl ModuleEnv {
    /// Minimal declaration vocabulary using the implicit Prelude, qualified
    /// Tidepool text helpers and Data.Map.Strict.
    #[must_use]
    pub fn standalone_default() -> ModuleEnv {
        ModuleEnv {
            pragmas: super::standalone_declaration_pragmas(),
            imports: vec![
                "import qualified Tidepool.Data.Text as T".to_string(),
                "import qualified Data.Map.Strict as Map".to_string(),
            ],
        }
    }
}

/// Rewrite one import line so no name in `all_session_heads` reaches
/// scope through it. Three shapes, because GHC allows at most one of an
/// explicit import list and a `hiding` clause per import:
/// - `import M hiding (…)` — merge the heads into the existing clause.
/// - `import M (a, b)` — SUBTRACT colliding entries from the list (appending
///   `hiding` here would be a parse error); an emptied list stays as
///   `import M ()`, which is valid and imports nothing but instances.
/// - `import M` — append a `hiding (…)` clause.
///   A `import qualified …` line is returned unchanged — qualified names can
///   never collide with an unqualified session decl. Empty `all_session_heads`
///   also returns the line unchanged (no session decls yet to guard against).
pub(super) fn hide_session_heads(imp: &str, all_session_heads: &[&ExportItem]) -> String {
    if all_session_heads.is_empty() || import_is_qualified(imp) {
        return imp.to_string();
    }
    let mut hides: Vec<String> = all_session_heads.iter().map(|p| p.render_entry()).collect();
    let base = if let Some(hiding_at) = imp.find(" hiding (") {
        let prefix = &imp[..hiding_at];
        let list_start = hiding_at + " hiding (".len();
        if let Some(list_end) = imp.rfind(')') {
            let existing = &imp[list_start..list_end];
            hides.extend(
                split_top_level_commas(existing)
                    .into_iter()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from),
            );
        }
        prefix.to_string()
    } else {
        if let Some(rewritten) = filter_import_list_entries(imp, |entry| {
            !all_session_heads
                .iter()
                .any(|item| item_matches_import_entry(item, entry))
        }) {
            return rewritten;
        }
        imp.to_string()
    };
    hides.sort();
    hides.dedup();
    format!("{base} hiding ({})", hides.join(", "))
}

fn import_is_qualified(line: &str) -> bool {
    line.split('(')
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .any(|token| token == "qualified")
}

/// Subtract `names` from an unqualified `import M (a, b)` explicit-list line.
/// GHC forbids combining an explicit list with a `hiding` clause, so shadowing
/// a listed name means REMOVING its entry; an emptied list stays `import M ()`
/// (valid — imports only instances). An entry collides when its head
/// identifier (the text before any `(..)`/constructor suffix; the whole
/// `(op)` for an operator entry) matches a name, bare or parenthesized.
///
/// Returns `None` when the line is not an explicit-list import (qualified,
/// carries a `hiding` clause, or has no list) — callers fall back to their
/// `hiding`-clause handling. Shared by the session decl-module renderer
/// ([`hide_session_heads`]) and `tidepool-repl`'s per-turn eval-preamble
/// patching, so the two shadowing stores can't drift on this shape again.
#[must_use]
pub fn subtract_import_list_names(line: &str, names: &[&str]) -> Option<String> {
    filter_import_list_entries(line, |entry| {
        let head = import_entry_head(entry);
        !names
            .iter()
            .any(|name| *name == head || op_wrap(name) == head)
    })
}

// Explicit namespace syntax must remain distinct: hiding a pattern P cannot
// remove a same-spelled type P. Bare names retain the existing value/type
// rendering rules; the pattern branch requires its explicit syntax.
fn item_matches_import_entry(item: &ExportItem, entry: &str) -> bool {
    let entry = entry.trim();
    let (namespace, body) = if let Some(body) = entry.strip_prefix("pattern ") {
        (
            Some(tidepool_toolchain::declaration_join::ExportNamespace::Constructor),
            body.trim(),
        )
    } else if let Some(body) = entry.strip_prefix("type ") {
        (
            Some(tidepool_toolchain::declaration_join::ExportNamespace::Type),
            body.trim(),
        )
    } else {
        (None, entry)
    };
    if let Some(namespace) = namespace {
        if namespace != item.head_namespace() {
            return false;
        }
    } else if matches!(item, ExportItem::Pattern { .. })
        || (body.starts_with('(')
            && !body.starts_with("(:")
            && !matches!(item, ExportItem::Value { .. }))
    {
        return false;
    }
    let head = import_entry_head(body);
    head == item.head_name() || head == op_wrap(item.head_name())
}

fn import_entry_head(entry: &str) -> &str {
    if entry.starts_with('(') {
        // An operator's parentheses end before its optional subordinate list.
        entry.find(')').map_or(entry, |end| &entry[..=end])
    } else {
        entry.split('(').next().unwrap_or(entry).trim()
    }
}

fn filter_import_list_entries(line: &str, keep: impl Fn(&str) -> bool) -> Option<String> {
    let t = line.trim_start();
    if !t.starts_with("import ") || import_is_qualified(t) || line.contains(" hiding (") {
        return None;
    }
    let (open, close) = (line.find('(')?, line.rfind(')')?);
    if open >= close {
        return None;
    }
    let kept: Vec<&str> = split_top_level_commas(&line[open + 1..close])
        .into_iter()
        .map(str::trim)
        .filter(|entry| !entry.is_empty() && keep(entry))
        .collect();
    Some(format!(
        "{}({}){}",
        &line[..open],
        kept.join(", "),
        &line[close + 1..]
    ))
}

/// Split an import/export list on commas at paren depth 0, so entries like
/// `Foo(A, B)` survive intact.
fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exhausted_local_revision_does_not_shorten_generation_range() {
        for revision in [u64::MAX - 1, u64::MAX, 0] {
            let mut log = DeclLog {
                revision,
                high_water: Generation(u64::MAX - 2),
                turns: BTreeMap::new(),
            };
            let prepared = log.prepare_reservations(2).unwrap();
            assert_eq!(log.generation(), Generation(u64::MAX - 2));
            assert!(log.turns.is_empty());
            assert_eq!(
                log.commit_reservations(prepared),
                vec![Generation(u64::MAX - 1), Generation(u64::MAX)]
            );
            assert_eq!(
                log.publication_revision(),
                (revision != 0).then_some(revision)
            );
            assert!(log.is_reserved(Generation(u64::MAX)));
            assert!(log.prepare_reservations(1).is_none());
        }
    }

    fn val(name: &str) -> ExportItem {
        ExportItem::Value { name: name.into() }
    }
    fn ty(name: &str, cons: &[&str]) -> ExportItem {
        ExportItem::Type {
            name: name.into(),
            cons: cons.iter().map(|s| (*s).into()).collect(),
        }
    }
    #[test]
    fn admitted_export_selection_preserves_original_groups_and_exact_namespace_replacements() {
        use tidepool_toolchain::declaration_join::{
            DeclarationExport, DeclarationKind, ExportIdentity, ExportNamespace,
        };
        let export = |generation, namespace, occurrence: &str| DeclarationExport {
            kind: if namespace == ExportNamespace::Type {
                DeclarationKind::Class
            } else {
                DeclarationKind::Value
            },
            head: ExportIdentity {
                unit: "main".into(),
                module: SessionModule::lib(Generation(generation)).module_name(),
                namespace,
                occurrence: occurrence.into(),
                record_parent: None,
            },
            children: vec![],
        };
        let mut original_type = export(1, ExportNamespace::Type, "Same");
        original_type
            .children
            .push(export(1, ExportNamespace::Value, "method").head);
        original_type
            .children
            .push(export(1, ExportNamespace::Type, "Family").head);
        let original_value = export(1, ExportNamespace::Value, "Same");
        let inherited = vec![original_type.clone(), original_value.clone()];
        let unrelated = export(3, ExportNamespace::Type, "M2JoinA");
        let mut selection = inherited.clone();
        extend_authored_exports(&mut selection, std::slice::from_ref(&unrelated));
        assert_eq!(
            selection,
            vec![original_type.clone(), original_value.clone(), unrelated]
        );
        let shadow = export(4, ExportNamespace::Type, "Same");
        extend_authored_exports(&mut selection, std::slice::from_ref(&shadow));
        assert!(!selection.contains(&original_type));
        assert!(selection.contains(&original_value));
        assert!(selection.contains(&shadow));
        let replacement = export(5, ExportNamespace::Value, "Same");
        extend_authored_exports(&mut selection, std::slice::from_ref(&replacement));
        assert!(!selection.contains(&original_value));
        assert!(selection.contains(&shadow));
        assert!(selection.contains(&replacement));
        assert_eq!(inherited, vec![original_type, original_value]);
    }

    #[test]
    fn shadowing_preserves_qualified_names_and_nested_hiding_entries() {
        let after = val("after");
        for import in ["import qualified M as Q", "import M qualified as Q (after)"] {
            assert_eq!(hide_session_heads(import, &[&after]), import);
        }
        assert_eq!(
            hide_session_heads("import M hiding (Choice(Left, Right), old)", &[&after]),
            "import M hiding (Choice(Left, Right), after, old)"
        );
    }

    #[test]
    fn explicit_import_list_subtracts_colliding_head() {
        // `import M (a, b) hiding (x)` is a GHC parse error — a colliding name
        // must be SUBTRACTED from an explicit list, never `hiding`-appended.
        // The live case: the eval preamble's `import Tidepool.Shell (sh)` vs a
        // session decl named `sh`.
        let sh = val("sh");
        let heads = [&sh];
        assert_eq!(
            hide_session_heads("import Tidepool.Shell (sh)", &heads),
            "import Tidepool.Shell ()"
        );
        let who = val("who");
        let heads = [&who];
        assert_eq!(
            hide_session_heads("import Tidepool.Shell (sh)", &heads),
            "import Tidepool.Shell (sh)"
        );
    }

    #[test]
    fn subtract_returns_none_for_non_list_shapes() {
        // hiding-clause, qualified, and clause-less imports are the callers'
        // hiding-path business, not a list to subtract from.
        let names = ["sh"];
        assert_eq!(
            subtract_import_list_names("import Tidepool.Prelude hiding (error)", &names),
            None
        );
        assert_eq!(
            subtract_import_list_names("import qualified Tidepool.Shell as Shell", &names),
            None
        );
        assert_eq!(
            subtract_import_list_names("import Tidepool.Effects", &names),
            None
        );
        assert_eq!(
            subtract_import_list_names("default (Int, Text)", &names),
            None
        );
    }

    #[test]
    fn explicit_import_list_keeps_noncolliding_entries_and_nested_commas() {
        let empty = val("empty");
        let heads = [&empty];
        assert_eq!(
            hide_session_heads("import Data.Map (Map(Bin, Tip), empty, lookup)", &heads),
            "import Data.Map (Map(Bin, Tip), lookup)"
        );
        // Operator entries match through op_wrap.
        let op = val("<+>");
        let heads = [&op];
        assert_eq!(
            hide_session_heads("import M ((<+>), pure)", &heads),
            "import M (pure)"
        );
    }

    #[test]
    fn pattern_exports_preserve_namespace_and_symbolic_syntax() {
        use tidepool_toolchain::declaration_join::{
            DeclarationExport, DeclarationKind, ExportIdentity, ExportNamespace,
        };
        let pattern = ExportItem::Pattern {
            name: "PublishedPattern".into(),
        };
        let operator = ExportItem::Pattern { name: ":~:".into() };
        assert_eq!(pattern.render_entry(), "pattern PublishedPattern");
        assert_eq!(operator.render_entry(), "pattern (:~:)");
        assert_eq!(pattern.head_namespace(), ExportNamespace::Constructor);
        assert!(pattern.value_names().next().is_none());
        let mut exports = vec![ty("PublishedPattern", &["Constructor"])];
        extend_exports_by_head(&mut exports, std::slice::from_ref(&pattern));
        assert_eq!(exports.len(), 2);
        let mut certified = DeclarationExport {
            kind: DeclarationKind::Value,
            head: ExportIdentity {
                unit: "main".into(),
                module: "PatternOriginal".into(),
                namespace: ExportNamespace::Constructor,
                occurrence: "PublishedPattern".into(),
                record_parent: None,
            },
            children: Vec::new(),
        };
        assert_eq!(ExportItem::try_from(&certified).unwrap(), pattern);
        certified.head.record_parent = Some("AnotherPattern".into());
        assert!(ExportItem::try_from(&certified).is_err());
        certified.head.record_parent = None;
        certified.head.namespace = ExportNamespace::Type;
        assert!(ExportItem::try_from(&certified).is_err());
        certified.head.namespace = ExportNamespace::Field;
        certified.head.occurrence = "publishedField".into();
        certified.head.record_parent = Some("PublishedPattern".into());
        assert!(ExportItem::try_from(&certified).is_err());
    }

    #[test]
    fn pattern_hiding_preserves_same_spelled_type_imports() {
        let pattern = ExportItem::Pattern {
            name: "PublishedPattern".into(),
        };
        assert_eq!(
            hide_session_heads(
                "import Original (type PublishedPattern, pattern PublishedPattern, ordinary)",
                &[&pattern]
            ),
            "import Original (type PublishedPattern, ordinary)"
        );
        assert_eq!(
            hide_session_heads(
                "import Original (PublishedPattern, pattern PublishedPattern)",
                &[&pattern]
            ),
            "import Original (PublishedPattern)"
        );
        let operator = ExportItem::Pattern { name: ":~:".into() };
        assert_eq!(
            hide_session_heads("import Original (type (:~:), pattern (:~:))", &[&operator]),
            "import Original (type (:~:))"
        );
        assert_eq!(
            hide_session_heads("import Original", &[&pattern]),
            "import Original hiding (pattern PublishedPattern)"
        );
    }

    #[test]
    fn symbolic_type_exports_with_children_select_the_type_namespace() {
        assert_eq!(ty("%%", &["Pair"]).render_entry(), "type (%%)(..)");
        let class = ExportItem::Class {
            name: "%%".into(),
            methods: vec!["combine".into()],
        };
        assert_eq!(class.render_entry(), "type (%%)(..)");
        assert_eq!(val("%%").render_entry(), "(%%)");
        assert_eq!(ty(":+:", &[":+:"]).render_entry(), "(:+:)(..)");
        let imports = "import M (type (%%)(..), (%%), (:+:)(..))";
        assert_eq!(
            hide_session_heads(imports, &[&class]),
            "import M ((%%), (:+:)(..))"
        );
        assert_eq!(
            hide_session_heads(imports, &[&val("%%"), &ty(":+:", &[":+:"])]),
            "import M (type (%%)(..))"
        );
    }

    #[test]
    fn type_synonym_and_symbolic_value_hiding_keep_export_syntax() {
        let synonym = ty("Name", &[]);
        assert_eq!(synonym.render_entry(), "Name");
        let operator = val(".+");
        assert_eq!(operator.render_entry(), "(.+)");
        assert_eq!(
            hide_session_heads("import Previous", &[&operator]),
            "import Previous hiding ((.+))"
        );
        assert_eq!(
            hide_session_heads("import Previous", &[&synonym]),
            "import Previous hiding (Name)"
        );
    }
}
