//! Compare imported TYPE bindings with reachability in an independent graph of module ordinals.
use super::*;
use crate::artifact_inventory::NativeArtifactDemand;
use crate::certified_products::{fixture_module_core, fixture_module_interface};
use proptest::prelude::*;

const PRODUCER: [u8; 32] = [2; 32];
const MODULES: [&str; 8] = [
    "Shared",
    "Independent",
    "Middle",
    "Input",
    "Fork",
    "Alpha",
    "Beta",
    "Gamma",
];

const SHARED: usize = 0;
const INDEPENDENT: usize = 1;
const MIDDLE: usize = 2;
const INPUT: usize = 3;
const FORK: usize = 4;

type Nodes = BTreeSet<usize>;
type Bindings = BTreeMap<usize, ArtifactBinding>;

struct Graph(Vec<Nodes>);

impl Graph {
    // Two leaves, plus Input -> Middle -> Shared. Extra edges can form
    // arbitrary cycles among the non-leaves.
    fn new(masks: &[u8]) -> Self {
        const LEAVES: usize = 2;
        let mut edges = vec![Nodes::new(); LEAVES + masks.len()];
        for (source, mask) in (LEAVES..).zip(masks) {
            edges[source] = (0..edges.len())
                .filter(|&target| source != target && mask & (1 << target) != 0)
                .collect();
        }
        edges[MIDDLE].insert(SHARED);
        edges[INPUT].insert(MIDDLE);
        Self(edges)
    }

    fn reachable(&self, roots: &[usize]) -> Nodes {
        let mut seen: Nodes = roots.iter().copied().collect();
        loop {
            let prior = seen.clone();
            for &node in &prior {
                seen.extend(&self.0[node]);
            }
            if prior == seen {
                return seen;
            }
        }
    }

    fn issue(&self, sibling: &str, changed_core: Option<usize>) -> ExactDeclarationContext {
        let leaf = |name: &str| fixture_module_interface(PRODUCER, "main", name, BTreeMap::new());
        let seals = MODULES[..self.0.len()]
            .iter()
            .map(|&name| leaf(name).interface_sha256())
            .collect::<Vec<_>>();
        let mut entries = vec![Arc::new(ArtifactEntry::canonical(leaf(sibling)))];
        for (node, children) in self.0.iter().enumerate() {
            let required = children
                .iter()
                .map(|&index| (("main".into(), MODULES[index].into()), seals[index]))
                .collect();
            let mut row = fixture_module_interface(PRODUCER, "main", MODULES[node], required);
            if Some(node) == changed_core {
                let replacement = fixture_module_core(&row, b"other core".to_vec());
                assert_eq!(row.interface_sha256(), replacement.interface_sha256());
                assert_ne!(row.certificate_bytes(), replacement.certificate_bytes());
                row = replacement;
            }
            entries.push(Arc::new(ArtifactEntry::canonical(row)));
        }
        let inventory = ArtifactInventory::default();
        let roles = CompilerInputProjection::from_issued_entries(&entries).unwrap();
        let view = inventory
            .admit_shared_with_demand(
                &inventory.empty_view(),
                entries,
                NativeArtifactDemand::ScopeInterfaces,
            )
            .unwrap();
        ExactDeclarationContext::from_authenticated_interfaces(PRODUCER, &view, roles).unwrap()
    }

    fn check(&self, context: &ExactDeclarationContext, nodes: &Nodes) -> Bindings {
        let support = context.compiler_source_support();
        let mut bindings = Bindings::new();
        for &node in nodes {
            let owner = identity("main", MODULES[node]);
            let row = support.compiler_primary_input(&owner).unwrap().unwrap();
            assert!(row.original().is_none());
            bindings.insert(node, row.interface());
        }
        assert_eq!(support.compiler_primary_inputs().count(), nodes.len());
        let view = context.artifact_view();
        let mut selected = view.capture_graph_selection();
        assert!(selected.native_groups.is_empty());
        let mut expected: Vec<_> = bindings.values().copied().collect();
        expected.sort();
        selected.namespace.sort();
        selected.bindings.sort();
        assert_eq!(selected.namespace, expected);
        assert_eq!(selected.bindings, expected);
        let mut edges = vec![];
        for &source in nodes {
            for child in &self.0[source] {
                edges.push((
                    ArtifactBindingNode::Artifact(bindings[&source]),
                    ArtifactBindingNode::Artifact(bindings[child]),
                    ArtifactDependency::Interface,
                ));
            }
        }
        edges.sort();
        let mut observed = view.binding_dependencies();
        observed.sort();
        assert_eq!(observed, edges);
        bindings
    }

    fn replay(&self, batches: &[u8]) {
        let receiver = self.issue("Local", None);
        let sender = self.issue("Remote", None);
        let anchor = select(&receiver, &[SHARED]);
        assert!(!anchor.same_authenticated_interfaces(&select(&sender, &[SHARED])));
        let mut current = anchor.materialization_context();
        let mut held = Nodes::from([SHARED]);
        let mut kept = 0;
        let mut borrowed = 0;
        let mut reissued = 0;
        // Reach the same graph through partial imports, reordered Names and repeat requests.
        let request = (1 << INDEPENDENT) | (1 << MIDDLE) | (1 << INPUT);
        for (step, mask) in batches.iter().chain(&[request, request]).enumerate() {
            let source = if step % 2 == 0 { &sender } else { &receiver };
            let mut roots = (0..self.0.len())
                .filter(|node| mask & (1 << node) != 0)
                .collect::<Vec<_>>();
            let incoming = select(source, &roots);
            let demanded = self.reachable(&roots);
            let from = self.check(&incoming.materialization_context(), &demanded);
            let prior = self.check(&current, &held);
            let next = current.clone().extend_type_interfaces(&incoming).unwrap();
            let split = roots.iter().fold(current.clone(), |receiver, &root| {
                receiver
                    .extend_type_interfaces(&select(source, &[root]))
                    .unwrap()
            });
            roots.reverse();
            let reversed = current
                .clone()
                .extend_type_interfaces(&select(source, &roots))
                .unwrap();
            let union = &held | &demanded;
            let actual = self.check(&next, &union);
            assert_eq!(actual, self.check(&reversed, &union));
            assert_eq!(
                actual,
                self.check(&split, &union),
                "partitioning a single issuer's roots must preserve their derived bindings"
            );
            assert_eq!(prior, self.check(&current, &held));
            assert_eq!(
                from,
                self.check(&incoming.materialization_context(), &demanded)
            );
            for (&node, &binding) in &prior {
                assert_eq!(actual[&node], binding);
                kept += 1;
            }
            for &node in demanded.difference(&held) {
                let rewired = self
                    .reachable(&[node])
                    .intersection(&held)
                    .any(|child| prior[child] != from[child]);
                assert_eq!(actual[&node].artifact, from[&node].artifact);
                assert_eq!(
                    actual[&node] != from[&node],
                    rewired,
                    "module {}",
                    MODULES[node]
                );
                if rewired {
                    reissued += 1;
                } else {
                    borrowed += 1;
                }
            }
            assert!(anchor.same_authenticated_interfaces(&select(&next, &[SHARED])));
            current = next;
            held = union;
        }
        eprintln!("TYPE imports: kept={kept} borrowed={borrowed} reissued={reissued}");
    }
}

fn select(context: &ExactDeclarationContext, roots: &[usize]) -> SelectedTypeInterfaces {
    let signatures = roots
        .iter()
        .map(|&node| {
            let signature = Value::Array(vec![
                text("TPCHECKEDSIGNATURE2"),
                text("request-reply"),
                text("input type"),
                Value::Bytes(vec![1]),
                Value::Array(vec![Value::Array(vec![
                    text("main"),
                    text(MODULES[node]),
                    text("type"),
                    text("Input"),
                ])]),
            ]);
            let mut bytes = Vec::new();
            ciborium::into_writer(&signature, &mut bytes).unwrap();
            crate::checked_cell::fixture_checked_signature(&bytes).unwrap()
        })
        .collect::<Vec<_>>();
    context
        .select_original_type_interfaces(&[], &signatures.iter().collect::<Vec<_>>())
        .unwrap()
}

#[test]
fn compatible_import_rebinds_the_cyclic_diamond_and_borrows_disjoint_rows() {
    // Input -> {Middle, Fork} -> Shared, and Middle <-> Fork.
    Graph::new(&[1 << FORK, 1 << FORK, (1 << SHARED) | (1 << MIDDLE)]).replay(&[]);
}

fn reopen(primary: WorldPrimaryInputs) -> WorldPrimaryInputs {
    use crate::exact_context::{hydrate_context, Materializer};
    use fvm_ipld_blockstore::{Blockstore, MemoryBlockstore};

    let directory = tempfile::tempdir().unwrap();
    let context = primary.context();
    let payloads = context
        .materialize_module_interfaces(directory.path())
        .unwrap();
    let descriptors = context.artifact_view().descriptors();
    let store = MemoryBlockstore::new();
    let mut writer = Materializer::new(&store);
    let root = writer
        .materialize_context(None, &context.snapshot())
        .unwrap()
        .root()
        .to_owned();
    for (cid, bytes) in writer.finish().unwrap().into_blocks() {
        store.put_keyed(&cid, &bytes).unwrap();
    }
    drop(primary);

    let decoded = hydrate_context(&store, &root).unwrap();
    let snapshot = decoded.snapshot();
    let inventory = RecoveredArtifactAcquisition::new(directory.path())
        .capture_bound(
            &[],
            &payloads,
            &[],
            &[],
            &descriptors,
            &snapshot.graph_selection().unwrap().bindings,
            &snapshot.binding_dependencies().unwrap(),
        )
        .unwrap();
    let mut restored = inventory
        .context_for_expected_snapshot(&root, &decoded)
        .unwrap();
    restored.bind_snapshot_baseline(&decoded).unwrap();
    restored.capture_world_primary_inputs(PRODUCER).unwrap()
}

#[test]
fn independent_issuers_share_a_fresh_projection_in_either_order() {
    let graph = Graph::new(&[0, 0, 1 << SHARED]);
    let mut imports = [
        Arc::new(select(&graph.issue("Left", None), &[INDEPENDENT, INPUT])),
        Arc::new(select(&graph.issue("Right", None), &[FORK])),
    ];
    let left = graph.check(
        &imports[0].materialization_context(),
        &graph.reachable(&[INDEPENDENT, INPUT]),
    );
    let right = graph.check(
        &imports[1].materialization_context(),
        &graph.reachable(&[FORK]),
    );
    assert_eq!(left[&SHARED].artifact, right[&SHARED].artifact);
    assert_ne!(left[&SHARED], right[&SHARED]);
    let primary = ExactDeclarationContext::empty()
        .admit_producer(PRODUCER)
        .unwrap()
        .capture_world_primary_inputs(PRODUCER)
        .unwrap();
    // A sealed value can replay its exact bindings, but two sealed histories
    // cannot be joined by choosing either issuer for their shared child.
    let issued = primary.retain_exact_type_interfaces(&imports[..1]).unwrap();
    let exact = reopen(issued.primary);
    assert_eq!(
        left,
        graph.check(exact.context(), &graph.reachable(&[INDEPENDENT, INPUT]))
    );
    let conflict = exact.retain_exact_type_interfaces(&imports[1..]);
    assert!(
        matches!(conflict, Err(CompileError::ArtifactInventory(cause))
        if matches!(cause.failure, ArtifactInventoryFailure::BindingAmbiguity { artifact }
            if artifact == left[&SHARED].artifact))
    );

    let nodes = graph.reachable(&[INDEPENDENT, INPUT, FORK]);
    // Once the receiver has fixed the left projection, only the right donor's
    // new parent can move. A joint fresh import has no such anchor.
    let anchored = exact.import_type_interfaces(&imports[1..]).unwrap();
    let anchored_rows = graph.check(anchored.primary.context(), &nodes);
    for (&node, &binding) in &left {
        assert_eq!(anchored_rows[&node], binding);
    }
    assert_eq!(anchored_rows[&FORK].artifact, right[&FORK].artifact);
    assert_ne!(anchored_rows[&FORK], right[&FORK]);

    let imported = primary.import_type_interfaces(&imports).unwrap();
    let actual = graph.check(imported.primary.context(), &nodes);
    assert_eq!(actual[&INDEPENDENT], left[&INDEPENDENT]);
    for (&node, &binding) in left
        .iter()
        .chain(&right)
        .filter(|(n, _)| **n != INDEPENDENT)
    {
        assert_eq!(actual[&node].artifact, binding.artifact);
        assert_ne!(actual[&node], binding);
    }
    imports.reverse();
    let reversed = primary.import_type_interfaces(&imports).unwrap();
    assert_eq!(actual, graph.check(reversed.primary.context(), &nodes));
    drop(reversed);
    let restored = reopen(imported.primary);
    assert_eq!(actual, graph.check(restored.context(), &nodes));
    let repeated = restored.import_type_interfaces(&imports).unwrap();
    assert!(repeated.changed_owners.is_empty());
    assert_eq!(actual, graph.check(repeated.primary.context(), &nodes));
}

fn reject_changed_dependency(graph: &Graph, changed: usize) {
    let receiver = select(&graph.issue("Local", None), &[INPUT]).materialization_context();
    let sender = graph.issue("Remote", Some(changed));
    let incoming = select(&sender, &[INPUT]);
    let nodes = graph.reachable(&[INPUT]);
    let before = graph.check(&receiver, &nodes);
    let other = graph.check(&incoming.materialization_context(), &nodes);
    for &node in &nodes {
        assert_eq!(
            before[&node].artifact != other[&node].artifact,
            node == changed
        );
    }
    let unrelated = select(&sender, &[INDEPENDENT]);
    let joined = receiver.clone().extend_type_interfaces(&unrelated).unwrap();
    let error = joined
        .clone()
        .extend_type_interfaces(&incoming)
        .unwrap_err();
    assert!(
        matches!(&error, CompileError::ArtifactInventory(cause)
        if matches!(&cause.failure, ArtifactInventoryFailure::OwnerConflict { owner }
            if owner == &identity("main", MODULES[changed]))),
        "{error:?}"
    );
    let again = joined.extend_type_interfaces(&unrelated).unwrap();
    assert_eq!(graph.check(&receiver, &nodes), before);
    assert_eq!(
        graph.check(&incoming.materialization_context(), &nodes),
        other
    );
    assert!(select(&again, &[INPUT]).same_authenticated_interfaces(&select(&receiver, &[INPUT])));
    eprintln!("TYPE refusal at {}", MODULES[changed]);
}

#[test]
fn changed_transitive_certificate_refuses_only_the_affected_import() {
    reject_changed_dependency(&Graph::new(&[0, 0]), SHARED);
}

proptest! {
    #![proptest_config(proptest::test_runner::Config::with_cases(48))]
    #[test]
    fn imports_follow_the_exact_reachable_graph(
        edges in prop::collection::vec(any::<u8>(), 2..=6),
        batches in prop::collection::vec(any::<u8>(), 0..6),
    ) {
        Graph::new(&edges).replay(&batches);
    }

    #[test]
    fn unchanged_root_cannot_hide_a_changed_dependency(
        edges in prop::collection::vec(any::<u8>(), 2..=6),
        child in any::<prop::sample::Index>(),
    ) {
        let graph = Graph::new(&edges);
        let mut candidates = graph.reachable(&[INPUT]);
        candidates.remove(&INPUT);
        candidates.remove(&INDEPENDENT);
        let changed = *candidates.iter().nth(child.index(candidates.len())).unwrap();
        reject_changed_dependency(&graph, changed);
    }
}
