//! Immutable union storage. Leaves retain their owner's meaning; this module
//! neither compares leaf contents nor issues authority or a serialized format.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

/// A reachable-only immutable DAG. Cloning retains its root without traversing
/// descendants. Distinct leaves remain distinct even when their contents agree.
pub struct SharedUnion<L> {
    root: Option<Arc<Node<L>>>,
}

enum Node<L> {
    Leaf(L),
    Union(Vec<Arc<Node<L>>>),
}

/// Structural work performed by one traversal, independent of leaf contents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SharedUnionStats {
    pub nodes: usize,
    pub edges: usize,
    pub leaves: usize,
}

/// One traversal whose roots may be discovered incrementally. All supplied
/// roots stay borrowed for its lifetime, so visited node addresses cannot be
/// reused while they remain in the operation's identity set.
pub struct SharedUnionVisitor<'a, L> {
    pending: Vec<&'a Node<L>>,
    seen: HashSet<*const Node<L>>,
    stats: SharedUnionStats,
}

impl<'a, L> SharedUnionVisitor<'a, L> {
    pub fn new() -> Self {
        Self {
            pending: Vec::new(),
            seen: HashSet::new(),
            stats: SharedUnionStats::default(),
        }
    }

    pub fn visit_many(
        &mut self,
        roots: impl IntoIterator<Item = &'a SharedUnion<L>>,
        mut visit: impl FnMut(&'a L),
    ) {
        self.pending
            .extend(roots.into_iter().filter_map(|root| root.root.as_deref()));
        while let Some(node) = self.pending.pop() {
            if !self.seen.insert(std::ptr::from_ref(node)) {
                continue;
            }
            self.stats.nodes += 1;
            match node {
                Node::Leaf(leaf) => {
                    self.stats.leaves += 1;
                    visit(leaf);
                }
                Node::Union(children) => {
                    self.stats.edges += children.len();
                    self.pending.extend(children.iter().map(Arc::as_ref));
                }
            }
        }
    }

    pub fn stats(&self) -> SharedUnionStats {
        self.stats
    }
}

impl<L> Default for SharedUnionVisitor<'_, L> {
    fn default() -> Self {
        Self::new()
    }
}

impl<L> SharedUnion<L> {
    pub fn empty() -> Self {
        Self { root: None }
    }

    /// A leaf is nonempty storage even if its payload represents an empty set.
    pub fn from_leaf(leaf: L) -> Self {
        Self {
            root: Some(Arc::new(Node::Leaf(leaf))),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    /// Retain distinct nonempty immediate roots. This does not flatten nested
    /// unions or compare payloads; empty and singleton unions add no node.
    pub fn union_many<'a>(roots: impl IntoIterator<Item = &'a Self>) -> Self
    where
        L: 'a,
    {
        let mut roots = roots.into_iter().filter_map(|root| root.root.as_ref());
        let Some(first) = roots.next() else {
            return Self::empty();
        };
        let Some(second) = roots.find(|node| !Arc::ptr_eq(first, node)) else {
            return Self {
                root: Some(Arc::clone(first)),
            };
        };
        let mut children = vec![Arc::clone(first), Arc::clone(second)];
        let mut seen = HashSet::from([Arc::as_ptr(first), Arc::as_ptr(second)]);
        for node in roots {
            if seen.insert(Arc::as_ptr(node)) {
                children.push(Arc::clone(node));
            }
        }
        Self {
            root: Some(Arc::new(Node::Union(children))),
        }
    }

    /// Visit each reachable leaf once across all roots. Order is unspecified.
    /// The work stack and visited identities live only for this operation.
    pub fn visit_leaves_many<'a>(
        roots: impl IntoIterator<Item = &'a Self>,
        visit: impl FnMut(&'a L),
    ) -> SharedUnionStats
    where
        L: 'a,
    {
        let mut visitor = SharedUnionVisitor::new();
        visitor.visit_many(roots, visit);
        visitor.stats()
    }

    /// Transform each distinct leaf once, preserving sharing across the whole
    /// root list and returning roots in input order, including duplicates.
    /// Failure releases all partially mapped storage without changing inputs.
    pub fn try_map_roots<'a, M, E>(
        roots: impl IntoIterator<Item = &'a Self>,
        mut map_leaf: impl FnMut(&L) -> Result<M, E>,
    ) -> Result<Vec<SharedUnion<M>>, E>
    where
        L: 'a,
    {
        let mut mapped = HashMap::<*const Node<L>, SharedUnion<M>>::new();
        let mut result = Vec::new();
        let mut pending = Vec::new();
        for root in roots {
            let Some(root) = root.root.as_deref() else {
                result.push(SharedUnion::empty());
                continue;
            };
            pending.push((root, false));
            while let Some((node, expanded)) = pending.pop() {
                let key = std::ptr::from_ref(node);
                if mapped.contains_key(&key) {
                    continue;
                }
                let value = match node {
                    Node::Leaf(leaf) => SharedUnion::from_leaf(map_leaf(leaf)?),
                    Node::Union(children) if !expanded => {
                        pending.push((node, true));
                        pending.extend(children.iter().rev().map(|child| (child.as_ref(), false)));
                        continue;
                    }
                    Node::Union(children) => SharedUnion::union_many(
                        children.iter().map(|child| &mapped[&Arc::as_ptr(child)]),
                    ),
                };
                mapped.insert(key, value);
            }
            result.push(mapped[&std::ptr::from_ref(root)].clone());
        }
        Ok(result)
    }
}

impl<L> Clone for SharedUnion<L> {
    fn clone(&self) -> Self {
        Self {
            root: self.root.clone(),
        }
    }
}

impl<L> Default for SharedUnion<L> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<L> fmt::Debug for SharedUnion<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SharedUnion")
            .field("empty", &self.is_empty())
            .finish_non_exhaustive()
    }
}

impl<L> Drop for SharedUnion<L> {
    fn drop(&mut self) {
        let Some(root) = self.root.take() else {
            return;
        };
        let Some(Node::Union(mut pending)) = Arc::into_inner(root) else {
            return;
        };
        while let Some(node) = pending.pop() {
            // Every owning edge is consumed here. Concurrent final owners use
            // into_inner too, so exactly one receives and drains the children.
            if let Some(Node::Union(children)) = Arc::into_inner(node) {
                pending.extend(children);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn empty_singleton_and_diamond_share_exact_nodes() {
        let empty = SharedUnion::<usize>::empty();
        let a = SharedUnion::from_leaf(1);
        let b = SharedUnion::from_leaf(2);
        let c = SharedUnion::from_leaf(3);
        let singleton = SharedUnion::union_many([&empty, &a, &a]);
        let left = SharedUnion::union_many([&a, &b]);
        let right = SharedUnion::union_many([&a, &c]);
        let diamond = SharedUnion::union_many([&left, &right]);
        assert!(SharedUnion::<usize>::union_many([]).is_empty());
        assert!(Arc::ptr_eq(
            a.root.as_ref().unwrap(),
            singleton.root.as_ref().unwrap()
        ));
        let mut observed = Vec::new();
        let stats = SharedUnion::visit_leaves_many([&diamond, &left, &diamond], |leaf| {
            observed.push(*leaf)
        });
        observed.sort_unstable();
        assert_eq!(observed, [1, 2, 3]);
        assert_eq!(
            stats,
            SharedUnionStats {
                nodes: 6,
                edges: 6,
                leaves: 3
            }
        );
    }

    #[test]
    fn mapping_preserves_multi_root_order_duplicates_and_sharing() {
        let a = SharedUnion::from_leaf(1);
        let b = SharedUnion::from_leaf(2);
        let union = SharedUnion::union_many([&a, &b]);
        let empty = SharedUnion::empty();
        let mut calls = Vec::new();
        let mapped = SharedUnion::try_map_roots([&union, &a, &empty, &union], |leaf| {
            calls.push(*leaf);
            Ok::<_, ()>(leaf + 10)
        })
        .unwrap();
        calls.sort_unstable();
        assert_eq!(calls, [1, 2]);
        assert!(mapped[2].is_empty());
        assert!(Arc::ptr_eq(
            mapped[0].root.as_ref().unwrap(),
            mapped[3].root.as_ref().unwrap()
        ));
        let mut all = Vec::new();
        let stats = SharedUnion::visit_leaves_many(&mapped, |leaf| all.push(*leaf));
        all.sort_unstable();
        assert_eq!(all, [11, 12]);
        assert_eq!(
            stats,
            SharedUnionStats {
                nodes: 3,
                edges: 2,
                leaves: 2
            }
        );
        let mut second = Vec::new();
        SharedUnion::visit_leaves_many([&mapped[1]], |leaf| second.push(*leaf));
        assert_eq!(second, [11]);
    }

    #[test]
    fn incremental_visit_deduplicates_previously_reached_nodes() {
        let a = SharedUnion::from_leaf(1);
        let b = SharedUnion::from_leaf(2);
        let c = SharedUnion::from_leaf(3);
        let left = SharedUnion::union_many([&a, &b]);
        let right = SharedUnion::union_many([&a, &c]);
        let mut visitor = SharedUnionVisitor::new();
        let mut observed = Vec::new();
        visitor.visit_many([&left], |leaf| observed.push(*leaf));
        visitor.visit_many([&right, &left, &a], |leaf| observed.push(*leaf));
        observed.sort_unstable();
        assert_eq!(observed, [1, 2, 3]);
        assert_eq!(
            visitor.stats(),
            SharedUnionStats {
                nodes: 5,
                edges: 4,
                leaves: 3
            }
        );
    }

    struct CountDrop(Arc<AtomicUsize>);

    impl Drop for CountDrop {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn failed_mapping_releases_partial_leaves_and_preserves_inputs() {
        let inputs = (0..8).map(SharedUnion::from_leaf).collect::<Vec<_>>();
        let union = SharedUnion::union_many(&inputs);
        let drops = Arc::new(AtomicUsize::new(0));
        let mut made = 0;
        let result = SharedUnion::try_map_roots([&inputs[0], &union], |_| {
            if made == 4 {
                return Err("refused");
            }
            made += 1;
            Ok(CountDrop(drops.clone()))
        });
        assert_eq!(result.unwrap_err(), "refused");
        assert_eq!(drops.load(Ordering::Relaxed), made);
        let mut seen = BTreeSet::new();
        SharedUnion::visit_leaves_many([&union], |leaf| {
            seen.insert(*leaf);
        });
        assert_eq!(seen, (0..8).collect());
    }

    #[test]
    fn deep_chain_traversal_mapping_and_release_are_iterative() {
        std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(|| {
                let count = 30_000;
                let drops = Arc::new(AtomicUsize::new(0));
                let mut root = SharedUnion::empty();
                for _ in 0..count {
                    let leaf = SharedUnion::from_leaf(CountDrop(drops.clone()));
                    root = SharedUnion::union_many([&root, &leaf]);
                }
                let stats = SharedUnion::visit_leaves_many([&root], |_| {});
                assert_eq!(stats.nodes, 2 * count - 1);
                assert_eq!(stats.edges, 2 * (count - 1));
                assert_eq!(stats.leaves, count);
                let mapped = SharedUnion::try_map_roots([&root], |_| Ok::<_, ()>(())).unwrap();
                drop(mapped);
                drop(root);
                assert_eq!(drops.load(Ordering::Relaxed), count);
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn roots_retain_only_reachable_leaves() {
        let keep_drops = Arc::new(AtomicUsize::new(0));
        let release_drops = Arc::new(AtomicUsize::new(0));
        let keep = SharedUnion::from_leaf(CountDrop(keep_drops.clone()));
        let release = SharedUnion::from_leaf(CountDrop(release_drops.clone()));
        let union = SharedUnion::union_many([&keep, &release]);
        drop(release);
        drop(union);
        assert_eq!(release_drops.load(Ordering::Relaxed), 1);
        assert_eq!(keep_drops.load(Ordering::Relaxed), 0);
        drop(keep);
        assert_eq!(keep_drops.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn deep_shared_diamonds_visit_map_and_release_each_leaf_once() {
        std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(|| {
                let depth = 5_000;
                let drops = Arc::new(AtomicUsize::new(0));
                let mut root = SharedUnion::from_leaf(CountDrop(drops.clone()));
                for _ in 0..depth {
                    let a = SharedUnion::from_leaf(CountDrop(drops.clone()));
                    let b = SharedUnion::from_leaf(CountDrop(drops.clone()));
                    let left = SharedUnion::union_many([&root, &a]);
                    let right = SharedUnion::union_many([&root, &b]);
                    root = SharedUnion::union_many([&left, &right]);
                }
                let stats = SharedUnion::visit_leaves_many([&root], |_| {});
                assert_eq!(
                    stats,
                    SharedUnionStats {
                        nodes: 1 + 5 * depth,
                        edges: 6 * depth,
                        leaves: 1 + 2 * depth,
                    }
                );
                let mut mapped_count = 0;
                let mapped = SharedUnion::try_map_roots([&root, &root], |_| {
                    mapped_count += 1;
                    Ok::<_, ()>(())
                })
                .unwrap();
                assert_eq!(mapped_count, stats.leaves);
                assert_eq!(SharedUnion::visit_leaves_many(&mapped, |_| {}), stats);
                drop(mapped);
                drop(root);
                assert_eq!(drops.load(Ordering::Relaxed), stats.leaves);
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn concurrent_final_roots_release_every_shared_leaf_once() {
        let drops = Arc::new(AtomicUsize::new(0));
        let mut root = SharedUnion::empty();
        for _ in 0..1_000 {
            let leaf = SharedUnion::from_leaf(CountDrop(drops.clone()));
            root = SharedUnion::union_many([&root, &leaf]);
        }
        let other = root.clone();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let other_barrier = barrier.clone();
        let thread = std::thread::spawn(move || {
            other_barrier.wait();
            drop(other);
        });
        barrier.wait();
        drop(root);
        thread.join().unwrap();
        assert_eq!(drops.load(Ordering::Relaxed), 1_000);
    }

    proptest! {
        #[test]
        fn generated_dags_match_independent_flat_reachability(
            choices in proptest::collection::vec((any::<u8>(), any::<u8>()), 0..64),
        ) {
            let mut roots = vec![SharedUnion::empty()];
            let mut expected = vec![BTreeSet::new()];
            for (index, (left, right)) in choices.into_iter().enumerate() {
                let left = usize::from(left) % roots.len();
                let right = usize::from(right) % roots.len();
                let leaf = SharedUnion::from_leaf(index);
                roots.push(SharedUnion::union_many([&roots[left], &roots[right], &leaf]));
                let mut facts = expected[left].clone();
                facts.extend(&expected[right]);
                facts.insert(index);
                expected.push(facts);
            }
            let mut mapped_count = 0;
            let mapped = SharedUnion::try_map_roots(&roots, |leaf| {
                mapped_count += 1;
                Ok::<_, ()>(*leaf + 100)
            }).unwrap();
            prop_assert_eq!(mapped_count, roots.len() - 1);
            for ((root, mapped), expected) in roots.iter().zip(&mapped).zip(expected) {
                let mut actual = BTreeSet::new();
                SharedUnion::visit_leaves_many([root], |leaf| { actual.insert(*leaf); });
                prop_assert_eq!(&actual, &expected);
                let mut transformed = BTreeSet::new();
                SharedUnion::visit_leaves_many([mapped], |leaf| { transformed.insert(*leaf); });
                prop_assert_eq!(transformed, expected.into_iter().map(|value| value + 100).collect());
            }
        }
    }
}
