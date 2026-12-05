use crate::{
    components::{GlobalTransform, Transform, TransformTreeChanged},
    helper::TransformHelper,
};

use bevy_ecs::{prelude::*, query::QueryFilter};

/// Generic system that propagates transforms,
/// using [`TransformHelper`] for any entity matching the filter `F`.
/// Useful for moving and rendering in the same frame.
pub fn propagate_transforms_for<F: QueryFilter + 'static>(
    tf_helper: TransformHelper,
    mut query: Query<(Entity, &mut GlobalTransform), F>,
) {
    for (entity, mut gtf) in query.iter_mut() {
        let result = tf_helper
            .compute_global_transform(entity)
            .inspect_err(|_err| {
                #[cfg(feature = "trace")]
                bevy_utils::once!(tracing::warn!(
                    "Failed to compute GlobalTransform for entity {:?}: {:?}",
                    entity,
                    _err
                ));
            });

        if let Ok(computed) = result {
            *gtf = computed;
        }
    }
}

#[cfg(feature = "multi_threaded")]
pub use parallel::propagate_parent_transforms;
#[cfg(not(feature = "multi_threaded"))]
pub use serial::propagate_parent_transforms;

/// Update [`GlobalTransform`] component of entities that aren't in the hierarchy
///
/// Third party plugins should ensure that this is used in concert with
/// [`propagate_parent_transforms`] and [`mark_dirty_trees`].
pub fn sync_simple_transforms(
    mut query: ParamSet<(
        Query<
            (&Transform, &mut GlobalTransform),
            (
                Or<(Changed<Transform>, Added<GlobalTransform>)>,
                Without<ChildOf>,
                Without<Children>,
            ),
        >,
        Query<(Ref<Transform>, &mut GlobalTransform), (Without<ChildOf>, Without<Children>)>,
    )>,
    mut orphaned: RemovedComponents<ChildOf>,
) {
    // Update changed entities.
    #[cfg(feature = "multi_threaded")]
    query
        .p0()
        .par_iter_mut()
        .for_each(|(transform, mut global_transform)| {
            *global_transform = GlobalTransform::from(*transform);
        });
    #[cfg(not(feature = "multi_threaded"))]
    query
        .p0()
        .iter_mut()
        .for_each(|(transform, mut global_transform)| {
            *global_transform = GlobalTransform::from(*transform);
        });
    // Update orphaned entities.
    let mut query = query.p1();
    let mut iter = query.iter_many_mut(orphaned.read()).matched();
    while let Some((transform, mut global_transform)) = iter.fetch_next() {
        if !transform.is_changed() && !global_transform.is_added() {
            *global_transform = GlobalTransform::from(*transform);
        }
    }
}

/// Configure the behavior of static scene optimizations for [`Transform`] propagation.
///
/// For scenes with many static entities, it is much faster to track trees of unchanged
/// [`Transform`]s and skip these during the expensive transform propagation step. If your scene is
/// very dynamic, the cost of tracking these trees can exceed the performance benefits. By default,
/// static scene optimization is enabled.
#[derive(Resource, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "bevy_reflect", derive(bevy_reflect::Reflect))]
pub enum StaticTransformOptimizations {
    /// Enable static scene optimizations.
    #[default]
    Enabled,
    /// Disable static scene optimizations.
    Disabled,
}

impl StaticTransformOptimizations {
    /// Returns `true` if static scene optimizations are enabled.
    #[inline]
    pub fn is_enabled(&self) -> bool {
        *self == StaticTransformOptimizations::Enabled
    }
}

/// Side-table populated by inline [`mark_dirty_trees`] runs mapping each parent
/// entity to the direct children whose subtrees became dirty this frame.
///
/// Allows [`propagate_parent_transforms`] to visit `O(dirty_children)` instead of
/// scanning thousands of static children under an unmoved container entity.
#[derive(Resource, Default)]
pub struct DirtyTransformChildren {
    /// `(mark_last_run, mark_this_run)` of the last inline `mark_dirty_trees` run,
    /// or `None` when invalidated (e.g. parallel burst above `INLINE_LIMIT`).
    stamped_ticks: Option<(
        bevy_ecs::change_detection::Tick,
        bevy_ecs::change_detection::Tick,
    )>,
    touched_parents: alloc::vec::Vec<Entity>,
    by_parent: bevy_ecs::entity::EntityHashMap<alloc::vec::Vec<Entity>>,
    visited_words: alloc::vec::Vec<usize>,
    visited_bitset: alloc::vec::Vec<u64>,
}

impl DirtyTransformChildren {
    #[inline]
    fn begin_inline(&mut self, ticks: bevy_ecs::system::SystemChangeTick) {
        for parent in self.touched_parents.drain(..) {
            if let Some(children) = self.by_parent.get_mut(&parent) {
                children.clear();
            }
        }
        for word in self.visited_words.drain(..) {
            self.visited_bitset[word] = 0;
        }
        self.stamped_ticks = Some((ticks.last_run(), ticks.this_run()));
    }

    #[inline]
    fn invalidate(&mut self) {
        for parent in self.touched_parents.drain(..) {
            if let Some(children) = self.by_parent.get_mut(&parent) {
                children.clear();
            }
        }
        for word in self.visited_words.drain(..) {
            self.visited_bitset[word] = 0;
        }
        self.stamped_ticks = None;
    }

    #[inline]
    fn mark_visited(&mut self, entity: Entity) -> bool {
        let idx = entity.index().index() as usize;
        let word = idx >> 6;
        let bit = 1u64 << (idx & 63);
        if word >= self.visited_bitset.len() {
            self.visited_bitset.resize(word + 1, 0);
        }
        let slot = &mut self.visited_bitset[word];
        if (*slot & bit) != 0 {
            return false;
        }
        if *slot == 0 {
            self.visited_words.push(word);
        }
        *slot |= bit;
        true
    }

    #[inline]
    fn push(&mut self, parent: Entity, child: Entity) {
        let entry = self.by_parent.entry(parent).or_default();
        if entry.is_empty() {
            self.touched_parents.push(parent);
        }
        entry.push(child);
    }

    #[cfg(feature = "multi_threaded")]
    #[inline]
    fn is_valid_for(&self, propagate_ticks: bevy_ecs::system::SystemChangeTick) -> bool {
        let Some((mark_last, mark_this)) = self.stamped_ticks else {
            return false;
        };
        let prop_last = propagate_ticks.last_run();
        let prop_this = propagate_ticks.this_run();
        mark_this.is_newer_than(prop_last, prop_this)
            && !mark_last.is_newer_than(prop_last, prop_this)
    }

    #[cfg(feature = "multi_threaded")]
    #[inline]
    fn children_of(&self, parent: Entity) -> &[Entity] {
        self.by_parent
            .get(&parent)
            .map_or(&[], alloc::vec::Vec::as_slice)
    }
}

/// Optimization for static scenes.
///
/// Propagates a "dirty bit" up the hierarchy towards ancestors. Transform propagation can ignore
/// entire subtrees of the hierarchy if it encounters an entity without the dirty bit.
///
/// Configure behavior with [`StaticTransformOptimizations`].
pub fn mark_dirty_trees(
    changed: Query<Entity, Or<(Changed<Transform>, Changed<ChildOf>, Added<GlobalTransform>)>>,
    mut orphaned: RemovedComponents<ChildOf>,
    mut transforms: Query<&mut TransformTreeChanged>,
    parents: Query<&ChildOf>,
    static_optimizations: Res<StaticTransformOptimizations>,
    mut dirty_children: Option<ResMut<DirtyTransformChildren>>,
    ticks: bevy_ecs::system::SystemChangeTick,
    #[cfg(feature = "multi_threaded")] mut inline_entities: Local<alloc::vec::Vec<Entity>>,
    #[cfg(feature = "multi_threaded")] mut previous_dirty: Local<usize>,
    #[cfg(feature = "multi_threaded")] mut dirty_counts: Local<bevy_utils::Parallel<usize>>,
    // Cached allocations for multi-threaded parallel implementation
    #[cfg(feature = "multi_threaded")] mut shared_bitset: Local<
        alloc::vec::Vec<core::sync::atomic::AtomicU64>,
    >,
    #[cfg(feature = "multi_threaded")] mut local_bitset: Local<
        bevy_utils::Parallel<alloc::vec::Vec<u64>>,
    >,
    #[cfg(feature = "multi_threaded")] mut consumer_channels: Local<
        bevy_utils::BufferedChannel<Entity>,
    >,
    #[cfg(feature = "multi_threaded")] mut traversal_channels: Local<
        bevy_utils::BufferedChannel<Entity>,
    >,
) {
    if !static_optimizations.is_enabled() {
        if let Some(dc) = dirty_children.as_deref_mut() {
            dc.invalidate();
        }
        return;
    }

    // Simple serial implementation that iterates changed entities and traverses the tree.
    #[cfg(not(feature = "multi_threaded"))]
    {
        if let Some(dc) = dirty_children.as_deref_mut() {
            dc.begin_inline(ticks);
        }
        for entity in changed.iter().chain(orphaned.read()) {
            mark_ancestors(entity, &mut transforms, &parents, dirty_children.as_deref_mut());
        }
    }

    // Concurrent and parallel implementation with three sets of asynchronous workers:
    //
    // - producer: (single) finds all changed or orphaned entities and sends a message in a channel
    // - traversal: (many) read incoming messages from producer, traverse hierarchy using atomics to
    //      cooperatively early exit across threads, send newly changed entities to consumer.
    // - consumer: (single) read incoming messages from traversal
    //
    // These workers are all running both parallelly and concurrently. They are spawned at the start
    // of the scope and asynchronously await incoming batches of work. This allows the entire
    // pipeline to start working as soon as there is available work to process, instead of running
    // each stage serially with inner parallelism.
    #[cfg(feature = "multi_threaded")]
    {
        use bevy_tasks::ComputeTaskPool;
        use core::sync::atomic::Ordering;
        #[cfg(feature = "trace")]
        use tracing::{info_span, Instrument};

        // [design] Collect steady-state gameplay bursts once and walk ancestors inline
        // (avoids per-frame ComputeTaskPool channel wakeups up to 2048 dirty transforms).
        // Stop at one past the limit so large cell attaches still use the parallel scan.
        const INLINE_LIMIT: usize = 2048;
        if *previous_dirty <= INLINE_LIMIT && orphaned.is_empty() {
            inline_entities.clear();
            inline_entities.extend(changed.iter().take(INLINE_LIMIT + 1));
            if inline_entities.len() <= INLINE_LIMIT {
                *previous_dirty = inline_entities.len();
                if let Some(dc) = dirty_children.as_deref_mut() {
                    dc.begin_inline(ticks);
                }
                for &entity in inline_entities.iter() {
                    mark_ancestors(
                        entity,
                        &mut transforms,
                        &parents,
                        dirty_children.as_deref_mut(),
                    );
                }
                return;
            }
        }

        if let Some(dc) = dirty_children.as_deref_mut() {
            dc.invalidate();
        }

        let counts = &*dirty_counts;
        ComputeTaskPool::get().scope(|scope| {
            traversal_channels.chunk_size = 1024;
            consumer_channels.chunk_size = 1024;
            let (traversal_rx, traversal_tx) = traversal_channels.unbounded();
            let (consumer_rx, mut consumer_tx) = consumer_channels.unbounded();
            let shared_bitset: &[core::sync::atomic::AtomicU64] = &shared_bitset;
            let local_bitset = &*local_bitset;
            let parents_ref = &parents;

            // Consumer: drain the channel of moved entities and call set_changed() on the marker.
            scope.spawn({
                let fut = async move {
                    while let Ok(mut chunk) = consumer_rx.recv().await {
                        for entity in chunk.drain() {
                            if let Ok(mut tree) = transforms.get_mut(entity) {
                                tree.set_changed();
                            }
                        }
                    }
                };
                #[cfg(feature = "trace")]
                let fut = fut.instrument(info_span!("consumer_mark_dirty"));
                fut
            });

            // Traversal: each task loops until the producer channel is exhausted, walking each
            // entity's ancestor chain and forwarding newly marked entities to the consumer task.
            for _ in 0..(ComputeTaskPool::get().thread_num() - 1).max(1) {
                let traversal_rx = traversal_rx.clone();
                let mut consumer_tx = consumer_tx.clone();
                scope.spawn({
                    let fut = async move {
                        while let Ok(mut chunk) = traversal_rx.recv().await {
                            for mut entity in chunk.drain() {
                                let mut first_iteration = true;
                                'traverse_hierarchy: loop {
                                    let idx = entity.index().index() as usize;
                                    let word = idx / 64;
                                    let bit = 1u64 << (idx % 64);

                                    #[expect(
                                        clippy::redundant_else,
                                        reason = "Without the else, fails to compile due to async"
                                    )]
                                    if word < shared_bitset.len()
                                        && shared_bitset[word].fetch_or(bit, Ordering::Relaxed)
                                            & bit
                                            != 0
                                    {
                                        // Common path: atomic OR into the shared bitset.
                                        // If the entity was already visited, we can stop climbing.
                                        break 'traverse_hierarchy;
                                    } else {
                                        // Overflow: entity index exceeds shared bitset capacity.
                                        // Use a per-task local bitset for intra-task early exit.
                                        let overflow = &mut *local_bitset.borrow_local_mut();
                                        if word < overflow.len() && overflow[word] & bit != 0 {
                                            break 'traverse_hierarchy;
                                        }
                                        if word >= overflow.len() {
                                            overflow.resize(word + 1, 0u64);
                                        }
                                        overflow[word] |= bit;
                                    }

                                    // If we have not hit a break yet, it's the first time we've
                                    // seen this entity, so it should be sent to the consumer.
                                    if first_iteration {
                                        first_iteration = false;
                                    } else {
                                        // The first iteration (leaf) has already been sent to the
                                        // consumer by the producer; we don't need to send it again.
                                        consumer_tx.send(entity).await.ok();
                                    }

                                    match parents_ref.get(entity).ok().map(ChildOf::parent) {
                                        Some(parent) => entity = parent,
                                        None => break 'traverse_hierarchy,
                                    }
                                }
                            }
                        }
                    };
                    #[cfg(feature = "trace")]
                    let fut = fut.instrument(info_span!("par_traversal_mark_dirty"));
                    fut
                });
            }

            // Producer: Feed changed entities and orphans into producer tasks. The senders are
            // dropped at the end of this closure, closing the channel and allowing the other tasks
            // to exit.
            //
            // Note that we send changed entities directly to the consumer as well; we do this to
            // start feeding it work as soon as possible. The traversal worker should skip sending
            // these leaves to the consumer because they have already been sent here.
            let mut producer = move || {
                for entity in orphaned.read() {
                    let _ = consumer_tx.send_blocking(entity);
                }
                // Changed<> table scans are slow, so we parallelize them to improve performance.
                changed.par_iter().for_each_init(
                    || (traversal_tx.clone(), consumer_tx.clone(), counts.borrow_local_mut()),
                    |(traversal_tx, consumer_tx, count), entity| {
                        **count += 1;
                        let _ = traversal_tx.send_blocking(entity);
                        let _ = consumer_tx.send_blocking(entity);
                    },
                );
            };
            #[cfg(feature = "trace")]
            info_span!("producer_mark_dirty").in_scope(&mut producer);
            #[cfg(not(feature = "trace"))]
            producer();
        });

        // The previous width only selects the route. The same Bevy filter is
        // evaluated this frame, even on the first narrow frame after a burst.
        *previous_dirty = dirty_counts.iter_mut().map(core::mem::take).sum();

        // Merge thread-local bitsets into the shared bitset, growing it to accommodate the largest
        // entity index we have encountered so far. At steady-state, these local bitsets stay empty.
        for local_bitset in local_bitset.iter_mut() {
            if local_bitset.is_empty() {
                continue;
            }
            if local_bitset.len() > shared_bitset.len() {
                shared_bitset.resize_with(local_bitset.len(), Default::default);
            }
            local_bitset.clear();
        }

        // Reset the bitset for the next frame while preserving the `Vec` length. Using `clear()`
        // would shrink the length to 0 and force every entity through the overflow path next frame.
        for w in shared_bitset.iter() {
            w.store(0, Ordering::Relaxed);
        }
    }
}

fn mark_ancestors(
    mut next: Entity,
    transforms: &mut Query<&mut TransformTreeChanged>,
    parents: &Query<&ChildOf>,
    mut dirty_children: Option<&mut DirtyTransformChildren>,
) {
    while let Ok(mut tree) = transforms.get_mut(next) {
        if let Some(dc) = dirty_children.as_deref_mut() {
            if !dc.mark_visited(next) {
                // An earlier walk in this run already processed this ancestor chain.
                break;
            }
        } else if tree.is_changed() && !tree.is_added() {
            // An earlier walk already processed this part of the tree.
            break;
        }
        tree.set_changed();
        if let Ok(parent) = parents.get(next).map(ChildOf::parent) {
            if let Some(dc) = dirty_children.as_deref_mut() {
                dc.push(parent, next);
            }
            next = parent;
        } else {
            break;
        }
    }
}

// TODO: This serial implementation isn't actually serial, it parallelizes across the roots.
// Additionally, this couples "no_std" with "single_threaded" when these two features should be
// independent.
//
// What we want to do in a future refactor is take the current "single threaded" implementation, and
// actually make it single threaded. This will remove any overhead associated with working on a task
// pool when you only have a single thread, and will have the benefit of removing the need for any
// unsafe. We would then make the multithreaded implementation work across std and no_std, but this
// is blocked a no_std compatible Channel, which is why this TODO is not yet implemented.
//
// This complexity might also not be needed. If the multithreaded implementation on a single thread
// is as fast as the single threaded implementation, we could simply remove the entire serial
// module, and make the multithreaded module no_std compatible.
//
/// Serial hierarchy traversal. Useful in `no_std` or single threaded contexts.
#[cfg(not(feature = "multi_threaded"))]
mod serial {
    use crate::prelude::*;
    use alloc::vec::Vec;
    use bevy_ecs::prelude::*;

    /// Update [`GlobalTransform`] component of entities based on entity hierarchy and [`Transform`]
    /// component.
    ///
    /// Third party plugins should ensure that this is used in concert with
    /// [`sync_simple_transforms`](super::sync_simple_transforms) and
    /// [`mark_dirty_trees`](super::mark_dirty_trees).
    pub fn propagate_parent_transforms(
        mut root_query: Query<
            (Entity, &Children, Ref<Transform>, &mut GlobalTransform),
            Without<ChildOf>,
        >,
        mut orphaned: RemovedComponents<ChildOf>,
        transform_query: Query<
            (Ref<Transform>, &mut GlobalTransform, Option<&Children>),
            With<ChildOf>,
        >,
        child_query: Query<(Entity, Ref<ChildOf>), With<GlobalTransform>>,
        mut orphaned_entities: Local<Vec<Entity>>,
    ) {
        orphaned_entities.clear();
        orphaned_entities.extend(orphaned.read());
        orphaned_entities.sort_unstable();
        root_query.par_iter_mut().for_each(
        |(entity, children, transform, mut global_transform)| {
            let changed = transform.is_changed() || global_transform.is_added() || orphaned_entities.binary_search(&entity).is_ok();
            if changed {
                *global_transform = GlobalTransform::from(*transform);
            }

            for (child, child_of) in child_query.iter_many(children).matched() {
                assert_eq!(
                    child_of.parent(), entity,
                    "Malformed hierarchy. This probably means that your hierarchy has been improperly maintained, or contains a cycle"
                );
                // SAFETY:
                // - `child` must have consistent parentage, or the above assertion would panic.
                //   Since `child` is parented to a root entity, the entire hierarchy leading to it
                //   is consistent.
                // - We may operate as if all descendants are consistent, since
                //   `propagate_recursive` will panic before continuing to propagate if it
                //   encounters an entity with inconsistent parentage.
                // - Since each root entity is unique and the hierarchy is consistent and
                //   forest-like, other root entities' `propagate_recursive` calls will not conflict
                //   with this one.
                // - Since this is the only place where `transform_query` gets used, there will be
                //   no conflicting fetches elsewhere.
                #[expect(unsafe_code, reason = "`propagate_recursive()` is unsafe due to its use of `Query::get_unchecked()`.")]
                unsafe {
                    propagate_recursive(
                        &global_transform,
                        &transform_query,
                        &child_query,
                        child,
                        changed || child_of.is_changed(),
                    );
                }
            }
        },
    );
    }

    /// Recursively propagates the transforms for `entity` and all of its descendants.
    ///
    /// # Panics
    ///
    /// If `entity`'s descendants have a malformed hierarchy, this function will panic occur before
    /// propagating the transforms of any malformed entities and their descendants.
    ///
    /// # Safety
    ///
    /// - While this function is running, `transform_query` must not have any fetches for `entity`,
    ///   nor any of its descendants.
    /// - The caller must ensure that the hierarchy leading to `entity` is well-formed and must
    ///   remain as a tree or a forest. Each entity must have at most one parent.
    #[expect(
        unsafe_code,
        reason = "This function uses `Query::get_unchecked()`, which can result in multiple mutable references if the preconditions are not met."
    )]
    unsafe fn propagate_recursive(
        parent: &GlobalTransform,
        transform_query: &Query<
            (Ref<Transform>, &mut GlobalTransform, Option<&Children>),
            With<ChildOf>,
        >,
        child_query: &Query<(Entity, Ref<ChildOf>), With<GlobalTransform>>,
        entity: Entity,
        mut changed: bool,
    ) {
        let (global_matrix, children) = {
            let Ok((transform, mut global_transform, children)) =
            // SAFETY: This call cannot create aliased mutable references.
            //   - The top level iteration parallelizes on the roots of the hierarchy.
            //   - The caller ensures that each child has one and only one unique parent throughout
            //     the entire hierarchy.
            //
            // For example, consider the following malformed hierarchy:
            //
            //     A
            //   /   \
            //  B     C
            //   \   /
            //     D
            //
            // D has two parents, B and C. If the propagation passes through C, but the ChildOf
            // component on D points to B, the above check will panic as the origin parent does
            // match the recorded parent.
            //
            // Also consider the following case, where A and B are roots:
            //
            //  A       B
            //   \     /
            //    C   D
            //     \ /
            //      E
            //
            // Even if these A and B start two separate tasks running in parallel, one of them will
            // panic before attempting to mutably access E.
            (unsafe { transform_query.get_unchecked(entity) }) else {
                return;
            };

            changed |= transform.is_changed() || global_transform.is_added();
            if changed {
                *global_transform = parent.mul_transform(*transform);
            }
            (global_transform, children)
        };

        let Some(children) = children else { return };
        for (child, child_of) in child_query.iter_many(children).matched() {
            assert_eq!(
            child_of.parent(), entity,
            "Malformed hierarchy. This probably means that your hierarchy has been improperly maintained, or contains a cycle"
        );
            // SAFETY: The caller guarantees that `transform_query` will not be fetched for any
            // descendants of `entity`, so it is safe to call `propagate_recursive` for each child.
            //
            // The above assertion ensures that each child has one and only one unique parent
            // throughout the entire hierarchy.
            unsafe {
                propagate_recursive(
                    global_matrix.as_ref(),
                    transform_query,
                    child_query,
                    child,
                    changed || child_of.is_changed(),
                );
            }
        }
    }
}

// TODO: Relies on `std` until a `no_std` `mpsc` channel is available.
//
/// Parallel hierarchy traversal with a batched work sharing scheduler. Often 2-5 times faster than
/// the serial version.
#[cfg(feature = "multi_threaded")]
mod parallel {
    use crate::prelude::*;
    // TODO: this implementation could be used in no_std if there are equivalents of these.
    use crate::systems::{DirtyTransformChildren, StaticTransformOptimizations};
    use alloc::{sync::Arc, vec::Vec};
    use bevy_ecs::{
        entity::UniqueEntitySlice,
        prelude::*,
        system::{lifetimeless::Read, SystemChangeTick},
    };
    use bevy_tasks::{ComputeTaskPool, TaskPool};
    use bevy_utils::Parallel;
    use core::sync::atomic::{AtomicI32, Ordering};
    use std::sync::{
        mpsc::{Receiver, Sender},
        Mutex,
    };

    /// Update [`GlobalTransform`] component of entities based on entity hierarchy and [`Transform`]
    /// component.
    ///
    /// Third party plugins should ensure that this is used in concert with
    /// [`sync_simple_transforms`](super::sync_simple_transforms) and
    /// [`mark_dirty_trees`](super::mark_dirty_trees).
    pub fn propagate_parent_transforms(
        mut queue: Local<WorkQueue>,
        mut roots: Query<
            (
                Entity,
                Ref<Transform>,
                &mut GlobalTransform,
                &Children,
                Ref<TransformTreeChanged>,
            ),
            Without<ChildOf>,
        >,
        nodes: NodeQuery,
        tree_only: Query<Ref<TransformTreeChanged>>,
        static_optimizations: Res<StaticTransformOptimizations>,
        dirty_children: Option<Res<DirtyTransformChildren>>,
        ticks: SystemChangeTick,
    ) {
        let active_dirty = dirty_children
            .as_deref()
            .filter(|dc| dc.is_valid_for(ticks));

        // Process roots in parallel, seeding the work queue
        roots.par_iter_mut().for_each_init(
            || queue.local_queue.borrow_local_mut(),
            |outbox, (parent, transform, mut parent_transform, children, transform_tree)| {
                if static_optimizations.is_enabled() && !transform_tree.is_changed() {
                    // Early exit if the subtree is static and the optimization is enabled.
                    return;
                }

                parent_transform.set_if_neq(GlobalTransform::from(*transform));

                // SAFETY: the parent entities passed into this function are taken from iterating
                // over the root entity query. Queries iterate over disjoint entities, preventing
                // mutable aliasing, and making this call safe.
                #[expect(unsafe_code, reason = "Mutating disjoint entities in parallel")]
                unsafe {
                    propagate_descendants_unchecked(
                        parent,
                        parent_transform,
                        children,
                        &nodes,
                        &tree_only,
                        active_dirty,
                        outbox,
                        None,
                        &static_optimizations,
                        1,
                    );
                }
            },
        );
        // Narrow dirty trees can finish here without copying work into the channel.
        // Bound the extra depth and hand off forks that make the queue wide.
        let seeded: usize = queue.local_queue.iter_mut().map(|outbox| outbox.len()).sum();
        if seeded == 0 {
            return;
        }
        if seeded <= WorkQueue::INLINE_BRANCHES {
            let mut seeds = core::mem::take(&mut queue.inline_seeds);
            for outbox in queue.local_queue.iter_mut() {
                seeds.append(outbox);
            }
            {
                let mut outbox = queue.local_queue.borrow_local_mut();
                let mut seeds = seeds.drain(..);
                while let Some(parent) = seeds.next() {
                    // SAFETY: seeding is finished and each seed represents a disjoint subtree.
                    #[expect(unsafe_code, reason = "Mutating a disjoint subtree")]
                    unsafe {
                        propagate_branch(
                            parent,
                            &nodes,
                            &tree_only,
                            active_dirty,
                            &mut outbox,
                            None,
                            &static_optimizations,
                            WorkQueue::INLINE_DEPTH,
                        );
                    }
                    if outbox.len() + seeds.len() > WorkQueue::INLINE_BRANCHES {
                        outbox.extend(seeds);
                        break;
                    }
                }
            }
            queue.inline_seeds = seeds;
        }
        // Send all tasks in thread local outboxes *after* roots are processed to reduce the total
        // number of channel sends by avoiding sending partial batches.
        let sent = queue.send_batches();
        if sent == 0 {
            return; // The inline pass finished the remaining branches.
        }

        // NVForever (#4790) [design]: single batch runs inline without waking ComputeTaskPool workers.
        if sent == 1 {
            propagation_worker(&queue, &nodes, &tree_only, active_dirty, &static_optimizations);
            return;
        }

        // NVForever (#4790) [design]: spawn only as many workers as there are extra batches
        // (capped to avoid many idle threads spinning on the shared receiver mutex for deep skeletons).
        let task_pool = ComputeTaskPool::get_or_init(TaskPool::default);
        let extra_workers = (sent - 1).min(task_pool.thread_num().saturating_sub(1)).min(4);
        task_pool.scope(|s| {
            (0..extra_workers).for_each(|_| {
                s.spawn(async {
                    propagation_worker(&queue, &nodes, &tree_only, active_dirty, &static_optimizations)
                });
            });
            propagation_worker(&queue, &nodes, &tree_only, active_dirty, &static_optimizations);
        });
    }

    /// A parallel worker that will consume processed parent entities from the queue, and push
    /// children to the queue once it has propagated their [`GlobalTransform`].
    #[inline]
    fn propagation_worker(
        queue: &WorkQueue,
        nodes: &NodeQuery,
        tree_only: &Query<Ref<TransformTreeChanged>>,
        active_dirty: Option<&DirtyTransformChildren>,
        static_optimizations: &StaticTransformOptimizations,
    ) {
        #[cfg(feature = "trace")]
        let _span = tracing::info_span!("transform propagation worker").entered();

        let mut outbox = queue.local_queue.borrow_local_mut();
        let mut empty_spins = 0u32;
        loop {
            // Try to acquire a lock on the work queue in a tight loop. Profiling shows this is much
            // more efficient than relying on `.lock()`, which causes gaps to form between tasks.
            let Ok(rx) = queue.receiver.try_lock() else {
                core::hint::spin_loop();
                continue;
            };
            // If the queue is empty and no other threads are busy processing work, we can conclude
            // there is no more work to do, and end the task by exiting the loop.
            let Some(mut tasks) = rx.try_iter().next() else {
                if queue.busy_threads.load(Ordering::Relaxed) == 0 {
                    break; // All work is complete, kill the worker
                }
                drop(rx);
                // NVForever (#4790) [design]: yield after brief spinning so idle workers do not burn CPU.
                empty_spins += 1;
                if empty_spins < 32 {
                    core::hint::spin_loop();
                } else {
                    std::thread::yield_now();
                }
                continue; // No work to do now, but another thread is busy creating more work.
            };
            empty_spins = 0;
            if tasks.is_empty() {
                continue; // This shouldn't happen, but if it does, we might as well stop early.
            }

            // If the task queue is extremely short, it's worthwhile to gather a few more tasks to
            // reduce the amount of thread synchronization needed once this very short task is
            // complete.
            while tasks.len() < WorkQueue::CHUNK_SIZE / 2 {
                let Some(mut extra_task) = rx.try_iter().next() else {
                    break;
                };
                tasks.append(&mut extra_task);
            }

            // At this point, we know there is work to do, so we increment the busy thread counter,
            // and drop the mutex guard *after* we have incremented the counter. This ensures that
            // if another thread is able to acquire a lock, the busy thread counter will already be
            // incremented.
            queue.busy_threads.fetch_add(1, Ordering::Relaxed);
            drop(rx); // Important: drop after atomic and before work starts.

            for parent in tasks.drain(..) {
                // SAFETY: each task pushed to the worker queue represents an unprocessed subtree of
                // the hierarchy, guaranteeing unique access.
                #[expect(unsafe_code, reason = "Mutating disjoint entities in parallel")]
                unsafe {
                    // Only affects performance. Deeper trees will be split into tasks.
                    propagate_branch(
                        parent,
                        nodes,
                        tree_only,
                        active_dirty,
                        &mut outbox,
                        Some(queue),
                        static_optimizations,
                        10_000,
                    );
                }
            }
            WorkQueue::send_batches_with(&queue.sender, &mut outbox);
            queue.busy_threads.fetch_add(-1, Ordering::Relaxed);
        }
    }

    /// Resume a queued subtree whose parent transform was already propagated.
    ///
    /// # Safety
    ///
    /// The queued parent must have children and represent a disjoint subtree.
    #[expect(unsafe_code, reason = "Mutating disjoint subtrees")]
    unsafe fn propagate_branch(
        parent: Entity,
        nodes: &NodeQuery,
        tree_only: &Query<Ref<TransformTreeChanged>>,
        active_dirty: Option<&DirtyTransformChildren>,
        outbox: &mut Vec<Entity>,
        queue: Option<&WorkQueue>,
        static_optimizations: &StaticTransformOptimizations,
        max_depth: usize,
    ) {
        // SAFETY: the seeder and workers only queue disjoint branches with children.
        unsafe {
            let (_, (_, global, _), (children, _)) = nodes.get_unchecked(parent).unwrap();
            propagate_descendants_unchecked(
                parent,
                global,
                children.unwrap(),
                nodes,
                tree_only,
                active_dirty,
                outbox,
                queue,
                static_optimizations,
                max_depth,
            );
        }
    }

    /// Propagate transforms from `parent` to its `children`, pushing updated child entities to the
    /// `outbox`. This function will continue propagating transforms to descendants in a depth-first
    /// traversal, while simultaneously pushing unvisited branches to the outbox, for other threads
    /// to take when idle.
    ///
    /// # Safety
    ///
    /// Callers must ensure that concurrent calls to this function are given unique `parent`
    /// entities. Calling this function concurrently with the same `parent` is unsound. This
    /// function will validate that the entity hierarchy does not contain cycles to prevent mutable
    /// aliasing during propagation, but it is unable to verify that it isn't being used to mutably
    /// alias the same entity.
    ///
    /// ## Panics
    ///
    /// Panics if the parent of a child node is not the same as the supplied `parent`. This
    /// assertion ensures that the hierarchy is acyclic, which in turn ensures that if the caller is
    /// following the supplied safety rules, multi-threaded propagation is sound.
    #[inline]
    #[expect(unsafe_code, reason = "Mutating disjoint entities in parallel")]
    unsafe fn propagate_descendants_unchecked(
        parent: Entity,
        p_global_transform: Mut<GlobalTransform>,
        p_children: &Children,
        nodes: &NodeQuery,
        tree_only: &Query<Ref<TransformTreeChanged>>,
        active_dirty: Option<&DirtyTransformChildren>,
        outbox: &mut Vec<Entity>,
        queue: Option<&WorkQueue>,
        static_optimizations: &StaticTransformOptimizations,
        max_depth: usize,
    ) {
        // Create mutable copies of the input variables, used for iterative depth-first traversal.
        let (mut parent, mut p_global_transform, mut p_children) =
            (parent, p_global_transform, p_children);

        // See the optimization note at the end to understand why this loop is here.
        for depth in 1..=max_depth {
            let mut pending = None;

            if static_optimizations.is_enabled()
                && !p_global_transform.is_changed()
                && p_children.len() >= 16
            {
                if let Some(dirty_map) = active_dirty {
                    for &child in dirty_map.children_of(parent) {
                        // SAFETY: `dirty_map.children_of(parent)` contains unique direct children
                        // recorded by `mark_dirty_trees` for `parent` in this run.
                        #[expect(unsafe_code, reason = "Mutating disjoint entities in parallel")]
                        let Ok((child, (transform, mut global_transform, tree), (children, child_of))) =
                            (unsafe { nodes.get_unchecked(child) })
                        else {
                            continue;
                        };
                        if !tree.is_changed() || child_of.parent() != parent {
                            continue;
                        }

                        global_transform.set_if_neq(p_global_transform.mul_transform(*transform));

                        let Some(children) = children else { continue };
                        if let Some((previous, _, _)) =
                            pending.replace((child, global_transform, children))
                        {
                            outbox.push(previous);
                        }
                    }
                } else {
                    // Fallback when `DirtyTransformChildren` is absent or invalidated (parallel burst):
                    // pre-filter on lightweight 4-byte `TransformTreeChanged` ticks before fetching the
                    // full 6-component `NodeQuery`.
                    for child in p_children.iter() {
                        let Ok(tree) = tree_only.get(child) else {
                            continue;
                        };
                        if !tree.is_changed() {
                            continue;
                        }
                        #[expect(unsafe_code, reason = "Mutating disjoint entities in parallel")]
                        let Ok((child, (transform, mut global_transform, _), (children, child_of))) =
                            (unsafe { nodes.get_unchecked(child) })
                        else {
                            continue;
                        };
                        assert_eq!(child_of.parent(), parent);

                        global_transform.set_if_neq(p_global_transform.mul_transform(*transform));

                        let Some(children) = children else { continue };
                        if let Some((previous, _, _)) =
                            pending.replace((child, global_transform, children))
                        {
                            outbox.push(previous);
                        }
                    }
                }
            } else {
                // Safety: traversing the entity tree from the roots, we assert that the childof and
                // children pointers match in both directions (see assert below) to ensure the hierarchy
                // does not have any cycles. Because the hierarchy does not have cycles, we know we are
                // visiting disjoint entities in parallel, which is safe.
                #[expect(unsafe_code, reason = "Mutating disjoint entities in parallel")]
                let children_iter = unsafe {
                    nodes.iter_many_unique_unsafe(UniqueEntitySlice::from_slice_unchecked(p_children))
                }
                .matched();

                for (child, (transform, mut global_transform, tree), (children, child_of)) in
                    children_iter
                {
                    if static_optimizations.is_enabled()
                        && !tree.is_changed()
                        && !p_global_transform.is_changed()
                    {
                        // Static scene optimization.
                        continue;
                    }
                    assert_eq!(child_of.parent(), parent);

                    // Avoid dirtying descendants when the parent's global transform is unchanged.
                    global_transform.set_if_neq(p_global_transform.mul_transform(*transform));

                    let Some(children) = children else { continue };
                    if let Some((previous, _, _)) =
                        pending.replace((child, global_transform, children))
                    {
                        outbox.push(previous);
                    }
                }
            }

            let Some(last_child) = pending else { break };
            if depth >= max_depth || (queue.is_none() && outbox.len() >= WorkQueue::INLINE_BRANCHES) {
                outbox.push(last_child.0);
                break;
            }

            // Continue the last branch inline, sharing the same earlier branches as before.
            (parent, p_global_transform, p_children) = last_child;
            if let Some(queue) = queue {
                if outbox.len() >= WorkQueue::CHUNK_SIZE {
                    WorkQueue::send_batches_with(&queue.sender, outbox);
                }
            }
        }
    }

    /// Alias for a large, repeatedly used query. Queries for transform entities that have both a
    /// parent and possibly children, thus they are not roots.
    type NodeQuery<'w, 's> = Query<
        'w,
        's,
        (
            Entity,
            (
                Ref<'static, Transform>,
                Mut<'static, GlobalTransform>,
                Ref<'static, TransformTreeChanged>,
            ),
            (Option<Read<Children>>, Read<ChildOf>),
        ),
    >;

    /// A queue shared between threads for transform propagation.
    pub struct WorkQueue {
        /// A semaphore that tracks how many threads are busy doing work. Used to determine when
        /// there is no more work to do.
        busy_threads: AtomicI32,
        sender: Sender<Vec<Entity>>,
        receiver: Arc<Mutex<Receiver<Vec<Entity>>>>,
        local_queue: Parallel<Vec<Entity>>,
        inline_seeds: Vec<Entity>,
    }
    impl Default for WorkQueue {
        fn default() -> Self {
            let (tx, rx) = std::sync::mpsc::channel();
            Self {
                busy_threads: AtomicI32::default(),
                sender: tx,
                receiver: Arc::new(Mutex::new(rx)),
                local_queue: Default::default(),
                inline_seeds: Vec::new(),
            }
        }
    }
    impl WorkQueue {
        const CHUNK_SIZE: usize = 512;
        const INLINE_BRANCHES: usize = 8;
        const INLINE_DEPTH: usize = 8;

        #[inline]
        fn send_batches_with(sender: &Sender<Vec<Entity>>, outbox: &mut Vec<Entity>) -> usize {
            let mut sent = 0;
            for chunk in outbox
                .chunks(WorkQueue::CHUNK_SIZE)
                .filter(|c| !c.is_empty())
            {
                if sender.send(chunk.to_vec()).is_ok() {
                    sent += 1;
                }
            }
            outbox.clear();
            sent
        }

        #[inline]
        fn send_batches(&mut self) -> usize {
            let Self {
                sender,
                local_queue,
                ..
            } = self;
            // Iterate over the locals to send batched tasks, avoiding the need to drain the locals
            // into a larger allocation.
            let mut sent = 0;
            for outbox in local_queue.iter_mut() {
                sent += Self::send_batches_with(sender, outbox);
            }
            sent
        }
    }
}

#[cfg(test)]
mod test {
    use alloc::{vec, vec::Vec};
    use bevy_app::prelude::*;
    use bevy_ecs::world::CommandQueue;
    use bevy_math::{vec3, Vec3};
    use bevy_tasks::{ComputeTaskPool, TaskPool};

    use crate::systems::*;

    #[cfg(feature = "multi_threaded")]
    #[test]
    fn moderate_dirty_burst_matches_parallel_marking() {
        ComputeTaskPool::get_or_init(TaskPool::default);

        fn run(force_parallel: bool) -> Vec<(GlobalTransform, bool, bool)> {
            let mut world = World::default();
            world.insert_resource(StaticTransformOptimizations::default());
            let mut schedule = Schedule::default();
            schedule.add_systems(
                (mark_dirty_trees, sync_simple_transforms, propagate_parent_transforms).chain(),
            );
            let mut observe = Schedule::default();
            #[derive(Resource, Default)]
            struct Observations(Vec<(GlobalTransform, bool, bool)>);
            observe.add_systems(
                |query: Query<(Ref<GlobalTransform>, Ref<TransformTreeChanged>)>,
                 mut out: ResMut<Observations>| {
                    out.0.extend(query.iter().map(|(global, tree)| {
                        (*global, global.is_changed(), tree.is_changed())
                    }));
                },
            );
            world.init_resource::<Observations>();
            let root = world.spawn(Transform::from_xyz(2.0, 0.0, 0.0)).id();
            let joints: Vec<_> = (0..8)
                .map(|y| world.spawn((Transform::from_xyz(0.0, y as f32, 0.0), ChildOf(root))).id())
                .collect();
            let leaves: Vec<_> = (0..256)
                .map(|i| world.spawn((Transform::IDENTITY, ChildOf(joints[i % 8]))).id())
                .collect();
            // This entity has no Transform and cannot reach either transform query.
            // Its ChildOf removal forces the parallel marker for the same dirty trees.
            let unrelated_root = world.spawn_empty().id();
            let unrelated = world.spawn(ChildOf(unrelated_root)).id();
            schedule.run(&mut world);
            observe.run(&mut world);
            world.resource_mut::<Observations>().0.clear();
            for (i, leaf) in leaves.into_iter().enumerate() {
                // Half the leaves are marked changed without a different value.
                world.get_mut::<Transform>(leaf).unwrap().translation.z = (i % 2) as f32;
            }
            if force_parallel {
                world.entity_mut(unrelated).remove::<ChildOf>();
            }
            schedule.run(&mut world);
            observe.run(&mut world);
            schedule.run(&mut world);
            observe.run(&mut world);
            core::mem::take(&mut world.resource_mut::<Observations>().0)
        }

        assert_eq!(run(false), run(true));
    }

    #[test]
    fn correct_parent_removed() {
        ComputeTaskPool::get_or_init(TaskPool::default);
        let mut world = World::default();
        let offset_global_transform =
            |offset| GlobalTransform::from(Transform::from_xyz(offset, offset, offset));
        let offset_transform = |offset| Transform::from_xyz(offset, offset, offset);

        let mut schedule = Schedule::default();
        schedule.add_systems(
            (
                mark_dirty_trees,
                sync_simple_transforms,
                propagate_parent_transforms,
            )
                .chain(),
        );
        world.insert_resource(StaticTransformOptimizations::default());

        let mut command_queue = CommandQueue::default();
        let mut commands = Commands::new(&mut command_queue, &world);
        let root = commands.spawn(offset_transform(3.3)).id();
        let parent = commands.spawn(offset_transform(4.4)).id();
        let child = commands.spawn(offset_transform(5.5)).id();
        commands.entity(parent).insert(ChildOf(root));
        commands.entity(child).insert(ChildOf(parent));
        command_queue.apply(&mut world);
        schedule.run(&mut world);

        assert_eq!(
            world.get::<GlobalTransform>(parent).unwrap(),
            &offset_global_transform(4.4 + 3.3),
            "The transform systems didn't run, ie: `GlobalTransform` wasn't updated",
        );

        // Remove parent of `parent`
        let mut command_queue = CommandQueue::default();
        let mut commands = Commands::new(&mut command_queue, &world);
        commands.entity(parent).remove::<ChildOf>();
        command_queue.apply(&mut world);
        schedule.run(&mut world);

        assert_eq!(
            world.get::<GlobalTransform>(parent).unwrap(),
            &offset_global_transform(4.4),
            "The global transform of an orphaned entity wasn't updated properly",
        );

        // Remove parent of `child`
        let mut command_queue = CommandQueue::default();
        let mut commands = Commands::new(&mut command_queue, &world);
        commands.entity(child).remove::<ChildOf>();
        command_queue.apply(&mut world);
        schedule.run(&mut world);

        assert_eq!(
            world.get::<GlobalTransform>(child).unwrap(),
            &offset_global_transform(5.5),
            "The global transform of an orphaned entity wasn't updated properly",
        );
    }

    #[test]
    fn did_propagate() {
        ComputeTaskPool::get_or_init(TaskPool::default);
        let mut world = World::default();

        let mut schedule = Schedule::default();
        schedule.add_systems(
            (
                mark_dirty_trees,
                sync_simple_transforms,
                propagate_parent_transforms,
            )
                .chain(),
        );
        world.insert_resource(StaticTransformOptimizations::default());

        // Root entity
        world.spawn(Transform::from_xyz(1.0, 0.0, 0.0));

        let mut children = Vec::new();
        world
            .spawn(Transform::from_xyz(1.0, 0.0, 0.0))
            .with_children(|parent| {
                children.push(parent.spawn(Transform::from_xyz(0.0, 2.0, 0.)).id());
                children.push(parent.spawn(Transform::from_xyz(0.0, 0.0, 3.)).id());
            });
        schedule.run(&mut world);

        assert_eq!(
            *world.get::<GlobalTransform>(children[0]).unwrap(),
            GlobalTransform::from_xyz(1.0, 0.0, 0.0) * Transform::from_xyz(0.0, 2.0, 0.0)
        );

        assert_eq!(
            *world.get::<GlobalTransform>(children[1]).unwrap(),
            GlobalTransform::from_xyz(1.0, 0.0, 0.0) * Transform::from_xyz(0.0, 0.0, 3.0)
        );
    }

    #[test]
    fn propagates_wide_forks_and_their_inline_descendants() {
        ComputeTaskPool::get_or_init(TaskPool::default);
        let mut world = World::default();
        world.insert_resource(StaticTransformOptimizations::default());
        let mut schedule = Schedule::default();
        schedule.add_systems(
            (
                mark_dirty_trees,
                sync_simple_transforms,
                propagate_parent_transforms,
            )
                .chain(),
        );

        let root = world.spawn(Transform::from_xyz(1.0, 0.0, 0.0)).id();
        let fork = world
            .spawn((Transform::from_xyz(2.0, 0.0, 0.0), ChildOf(root)))
            .id();
        let mut leaves = Vec::new();
        for i in 0..520 {
            let branch = world
                .spawn((Transform::from_xyz(0.0, i as f32, 0.0), ChildOf(fork)))
                .id();
            let twig = world
                .spawn((Transform::from_xyz(0.0, 0.0, 4.0), ChildOf(branch)))
                .id();
            leaves.push(world.spawn((Transform::from_xyz(0.0, 0.0, 8.0), ChildOf(twig))).id());
        }
        for x in [1.0, 1.0, 6.0] {
            if world.get::<Transform>(root).unwrap().translation.x != x {
                world.get_mut::<Transform>(root).unwrap().translation.x = x;
            }
            schedule.run(&mut world);
            for (i, &entity) in leaves.iter().enumerate() {
                assert_eq!(
                    world.get::<GlobalTransform>(entity).unwrap().translation(),
                    vec3(x + 2.0, i as f32, 12.0),
                );
            }
        }
    }

    #[test]
    fn mixed_trees_match_parent_first_transforms_and_change_ticks() {
        use bevy_ecs::{change_detection::Tick, schedule::ExecutorKind};

        fn run(oracle: bool) -> Vec<Vec<Option<(GlobalTransform, Tick)>>> {
            ComputeTaskPool::get_or_init(TaskPool::default);
            let mut world = World::default();
            world.insert_resource(StaticTransformOptimizations::default());
            let root = world.spawn(Transform::IDENTITY).id();
            let skeleton = world.spawn((Transform::from_xyz(1.0, 2.0, 3.0), ChildOf(root))).id();
            let static_root = world.spawn((Transform::from_xyz(4.0, 0.0, 0.0), ChildOf(root))).id();
            let attachment = world.spawn((Transform::IDENTITY, ChildOf(root))).id();
            let late = world.spawn_empty().id();
            let mut rows = vec![(root, None), (skeleton, Some(root)), (static_root, Some(root)), (attachment, Some(root))];
            let mut parent = skeleton;
            let mut joint = skeleton;
            for i in 0..12 {
                let next = world.spawn((Transform::from_xyz(0.0, 1.0, i as f32), ChildOf(parent))).id();
                rows.push((next, Some(parent)));
                parent = next;
                if i == 2 {
                    joint = next;
                }
            }
            rows.push((world.spawn((Transform::from_xyz(0.0, 6.0, 0.0), ChildOf(static_root))).id(), Some(static_root)));
            for i in 0..520 {
                let branch = world.spawn((Transform::from_xyz(i as f32, 0.0, 0.0), ChildOf(attachment))).id();
                let leaf = world.spawn((Transform::from_xyz(0.0, 0.0, 5.0), ChildOf(branch))).id();
                rows.extend([(branch, Some(attachment)), (leaf, Some(branch))]);
            }

            rows.push((late, Some(skeleton)));
            let mut schedule = Schedule::default();
            schedule.set_executor_kind(ExecutorKind::SingleThreaded);
            if oracle {
                let traversal = rows.clone();
                let ordered = move |mut nodes: Query<(&Transform, &mut GlobalTransform, Option<&ChildOf>)>| {
                    for &(entity, _) in &traversal {
                        let Ok((local, _, parent)) = nodes.get(entity) else { continue };
                        let local = *local;
                        let expected = parent.map_or_else(
                            || GlobalTransform::from(local),
                            |parent| nodes.get(parent.parent()).unwrap().1.mul_transform(local),
                        );
                        nodes.get_mut(entity).unwrap().1.set_if_neq(expected);
                    }
                };
                schedule.add_systems((mark_dirty_trees, sync_simple_transforms, ordered).chain());
            } else {
                schedule.add_systems((mark_dirty_trees, sync_simple_transforms, propagate_parent_transforms).chain());
            }

            let mut result = Vec::new();
            for frame in 0..12 {
                match frame {
                    1 => world.get_mut::<Transform>(joint).unwrap().translation.x += 2.0,
                    3 => world.get_mut::<Transform>(attachment).unwrap().translation.y += 4.0,
                    4 => world.get_mut::<Transform>(root).unwrap().translation.z += 5.0,
                    6 | 7 | 9 => {
                        let width = if frame == 6 { 512 } else { 513 };
                        for &(entity, _) in rows.iter().take(width) {
                            world.get_mut::<Transform>(entity).unwrap().translation.y += 1.0;
                        }
                    }
                    8 => {
                        let child = rows[rows.len() - 2].0;
                        world.entity_mut(child).remove::<ChildOf>();
                        world.entity_mut(late).insert((Transform::from_xyz(2.0, 3.0, 4.0), ChildOf(skeleton)));
                    }
                    10 => {
                        let child = rows[rows.len() - 2].0;
                        world.entity_mut(child).insert(ChildOf(static_root));
                    }
                    _ => {}
                }
                schedule.run(&mut world);
                result.push(rows.iter().map(|&(entity, _)| {
                    world.entity(entity).get_ref::<GlobalTransform>().map(|value| (*value, value.last_changed()))
                }).collect());
            }
            result
        }

        let actual = run(false);
        assert_eq!(actual, run(true));
        assert_eq!(actual[1], actual[2]);
        assert_eq!(actual[4], actual[5]);
        assert_eq!(actual[0][2], actual[1][2]);
        assert_ne!(actual[0][8], actual[1][8]);
        let moved = actual[2].len() - 2;
        assert_ne!(actual[2][moved], actual[3][moved]);
        assert!(actual[7].last().unwrap().is_none());
        assert!(actual[8].last().unwrap().is_some());
        assert_eq!(actual[10], actual[11]);
    }

    #[test]
    fn dirty_routes_read_wrapped_change_ticks_from_bevy() {
        use bevy_ecs::{change_detection::Tick, system::{IntoSystem, System}};

        fn run(width: usize) -> usize {
            ComputeTaskPool::get_or_init(TaskPool::default);
            let mut world = World::new();
            world.insert_resource(StaticTransformOptimizations::default());
            let rows: Vec<_> = (0..514).map(|_| world.spawn(Transform::IDENTITY).id()).collect();
            let mut mark = IntoSystem::into_system(mark_dirty_trees);
            let _ = mark.initialize(&mut world);
            let old = Tick::new(u32::MAX - 6);
            let changed = Tick::new(u32::MAX - 1);
            let last_run = Tick::new(u32::MAX - 3);
            for (i, &entity) in rows.iter().enumerate() {
                world.get_mut::<GlobalTransform>(entity).unwrap().set_last_added(old);
                world.get_mut::<Transform>(entity).unwrap().set_last_changed(if i < width { changed } else { old });
                let mut tree = world.get_mut::<TransformTreeChanged>(entity).unwrap();
                tree.set_last_added(old);
                tree.set_last_changed(old);
            }
            mark.set_last_run(last_run);
            mark.run((), &mut world).unwrap();
            rows.into_iter().filter(|&entity| {
                world.entity(entity).get_ref::<TransformTreeChanged>().unwrap().last_changed() != old
            }).count()
        }

        assert_eq!(run(512), 512);
        assert_eq!(run(513), 513);
    }

    #[test]
    fn did_propagate_command_buffer() {
        let mut world = World::default();

        let mut schedule = Schedule::default();
        schedule.add_systems(
            (
                mark_dirty_trees,
                sync_simple_transforms,
                propagate_parent_transforms,
            )
                .chain(),
        );
        world.insert_resource(StaticTransformOptimizations::default());

        // Root entity
        let mut queue = CommandQueue::default();
        let mut commands = Commands::new(&mut queue, &world);
        let mut children = Vec::new();
        commands
            .spawn(Transform::from_xyz(1.0, 0.0, 0.0))
            .with_children(|parent| {
                children.push(parent.spawn(Transform::from_xyz(0.0, 2.0, 0.0)).id());
                children.push(parent.spawn(Transform::from_xyz(0.0, 0.0, 3.0)).id());
            });
        queue.apply(&mut world);
        schedule.run(&mut world);

        assert_eq!(
            *world.get::<GlobalTransform>(children[0]).unwrap(),
            GlobalTransform::from_xyz(1.0, 0.0, 0.0) * Transform::from_xyz(0.0, 2.0, 0.0)
        );

        assert_eq!(
            *world.get::<GlobalTransform>(children[1]).unwrap(),
            GlobalTransform::from_xyz(1.0, 0.0, 0.0) * Transform::from_xyz(0.0, 0.0, 3.0)
        );
    }

    #[test]
    fn correct_children() {
        ComputeTaskPool::get_or_init(TaskPool::default);
        let mut world = World::default();

        let mut schedule = Schedule::default();
        schedule.add_systems(
            (
                mark_dirty_trees,
                sync_simple_transforms,
                propagate_parent_transforms,
            )
                .chain(),
        );
        world.insert_resource(StaticTransformOptimizations::default());

        // Add parent entities
        let mut children = Vec::new();
        let parent = {
            let mut command_queue = CommandQueue::default();
            let mut commands = Commands::new(&mut command_queue, &world);
            let parent = commands.spawn(Transform::from_xyz(1.0, 0.0, 0.0)).id();
            commands.entity(parent).with_children(|parent| {
                children.push(parent.spawn(Transform::from_xyz(0.0, 2.0, 0.0)).id());
                children.push(parent.spawn(Transform::from_xyz(0.0, 3.0, 0.0)).id());
            });
            command_queue.apply(&mut world);
            schedule.run(&mut world);
            parent
        };

        assert_eq!(
            world
                .get::<Children>(parent)
                .unwrap()
                .iter()
                .collect::<Vec<_>>(),
            children,
        );

        // Parent `e1` to `e2`.
        {
            let mut command_queue = CommandQueue::default();
            let mut commands = Commands::new(&mut command_queue, &world);
            commands.entity(children[1]).add_child(children[0]);
            command_queue.apply(&mut world);
            schedule.run(&mut world);
        }

        assert_eq!(
            world
                .get::<Children>(parent)
                .unwrap()
                .iter()
                .collect::<Vec<_>>(),
            vec![children[1]]
        );

        assert_eq!(
            world
                .get::<Children>(children[1])
                .unwrap()
                .iter()
                .collect::<Vec<_>>(),
            vec![children[0]]
        );

        assert!(world.despawn(children[0]));

        schedule.run(&mut world);

        assert_eq!(
            world
                .get::<Children>(parent)
                .unwrap()
                .iter()
                .collect::<Vec<_>>(),
            vec![children[1]]
        );
    }

    #[test]
    fn correct_transforms_when_no_children() {
        let mut app = App::new();
        ComputeTaskPool::get_or_init(TaskPool::default);

        app.add_systems(
            Update,
            (
                mark_dirty_trees,
                sync_simple_transforms,
                propagate_parent_transforms,
            )
                .chain(),
        )
        .insert_resource(StaticTransformOptimizations::default());

        let translation = vec3(1.0, 0.0, 0.0);

        // These will be overwritten.
        let mut child = Entity::from_raw_u32(0).unwrap();
        let mut grandchild = Entity::from_raw_u32(1).unwrap();
        let parent = app
            .world_mut()
            .spawn(Transform::from_translation(translation))
            .with_children(|builder| {
                child = builder
                    .spawn(Transform::IDENTITY)
                    .with_children(|builder| {
                        grandchild = builder.spawn(Transform::IDENTITY).id();
                    })
                    .id();
            })
            .id();

        app.update();

        // check the `Children` structure is spawned
        assert_eq!(&**app.world().get::<Children>(parent).unwrap(), &[child]);
        assert_eq!(
            &**app.world().get::<Children>(child).unwrap(),
            &[grandchild]
        );
        // Note that at this point, the `GlobalTransform`s will not have updated yet, due to
        // `Commands` delay
        app.update();

        let mut state = app.world_mut().query::<&GlobalTransform>();
        for global in state.iter(app.world()) {
            assert_eq!(global, &GlobalTransform::from_translation(translation));
        }
    }

    #[test]
    #[should_panic]
    fn panic_when_hierarchy_cycle() {
        ComputeTaskPool::get_or_init(TaskPool::default);
        // We cannot directly edit ChildOf and Children, so we use a temp world to break the
        // hierarchy's invariants.
        let mut temp = World::new();
        let mut app = App::new();

        app.add_systems(
            Update,
            // It is unsound for this unsafe system to encounter a cycle without panicking. This
            // requirement only applies to systems with unsafe parallel traversal that result in
            // aliased mutability during a cycle.
            propagate_parent_transforms,
        );

        fn setup_world(world: &mut World) -> (Entity, Entity) {
            let mut grandchild = Entity::from_raw_u32(0).unwrap();
            let child = world
                .spawn(Transform::IDENTITY)
                .with_children(|builder| {
                    grandchild = builder.spawn(Transform::IDENTITY).id();
                })
                .id();
            (child, grandchild)
        }

        let (temp_child, temp_grandchild) = setup_world(&mut temp);
        let (child, grandchild) = setup_world(app.world_mut());

        assert_eq!(temp_child, child);
        assert_eq!(temp_grandchild, grandchild);

        app.world_mut()
            .spawn(Transform::IDENTITY)
            .add_children(&[child]);

        let mut child_entity = app.world_mut().entity_mut(child);

        let mut grandchild_entity = temp.entity_mut(grandchild);

        #[expect(
            unsafe_code,
            reason = "ChildOf is not mutable but this is for a test to produce a scenario that cannot happen"
        )]
        // SAFETY: ChildOf is not mutable but this is for a test to produce a scenario that
        // cannot happen
        let mut a = unsafe { child_entity.get_mut_assume_mutable::<ChildOf>().unwrap() };

        #[expect(
            unsafe_code,
            reason = "ChildOf is not mutable but this is for a test to produce a scenario that cannot happen"
        )]
        // SAFETY: ChildOf is not mutable but this is for a test to produce a scenario that
        // cannot happen
        let mut b = unsafe {
            grandchild_entity
                .get_mut_assume_mutable::<ChildOf>()
                .unwrap()
        };

        core::mem::swap(a.as_mut(), b.as_mut());

        app.update();
    }

    #[test]
    fn global_transform_should_not_be_overwritten_after_reparenting() {
        let translation = Vec3::ONE;
        let mut world = World::new();

        // Create transform propagation schedule
        let mut schedule = Schedule::default();
        schedule.add_systems(
            (
                mark_dirty_trees,
                propagate_parent_transforms,
                sync_simple_transforms,
            )
                .chain(),
        );
        world.insert_resource(StaticTransformOptimizations::default());

        // Spawn a `Transform` entity with a local translation of `Vec3::ONE`
        let mut spawn_transform_bundle =
            || world.spawn(Transform::from_translation(translation)).id();

        // Spawn parent and child with identical transform bundles
        let parent = spawn_transform_bundle();
        let child = spawn_transform_bundle();
        world.entity_mut(parent).add_child(child);

        // Run schedule to propagate transforms
        schedule.run(&mut world);

        // Child should be positioned relative to its parent
        let parent_global_transform = *world.entity(parent).get::<GlobalTransform>().unwrap();
        let child_global_transform = *world.entity(child).get::<GlobalTransform>().unwrap();
        assert!(parent_global_transform
            .translation()
            .abs_diff_eq(translation, 0.1));
        assert!(child_global_transform
            .translation()
            .abs_diff_eq(2. * translation, 0.1));

        // Reparent child
        world.entity_mut(child).remove::<ChildOf>();
        world.entity_mut(parent).add_child(child);

        // Run schedule to propagate transforms
        schedule.run(&mut world);

        // Translations should be unchanged after update
        assert_eq!(
            parent_global_transform,
            *world.entity(parent).get::<GlobalTransform>().unwrap()
        );
        assert_eq!(
            child_global_transform,
            *world.entity(child).get::<GlobalTransform>().unwrap()
        );
    }

    // Regression test for https://github.com/bevyengine/bevy/issues/25416
    #[test]
    fn did_propagate_after_entity_index_reuse() {
        // Enough same-frame removals to flush full chunks of stale entity IDs through
        // `mark_dirty_trees` before the live replacements are processed.
        const ROOT_COUNT: usize = 256;
        const CHILDREN_PER_ROOT: usize = 8;

        ComputeTaskPool::get_or_init(TaskPool::default);
        let mut world = World::default();

        let mut schedule = Schedule::default();
        schedule.add_systems(
            (
                mark_dirty_trees,
                sync_simple_transforms,
                propagate_parent_transforms,
            )
                .chain(),
        );
        world.insert_resource(StaticTransformOptimizations::default());

        let roots: Vec<Entity> = (0..ROOT_COUNT)
            .map(|i| {
                world
                    .spawn(Transform::from_xyz(10.0 + i as f32, 0.0, 0.0))
                    .id()
            })
            .collect();
        let spawn_children = |world: &mut World| {
            for &root in &roots {
                for slot in 0..CHILDREN_PER_ROOT {
                    world.spawn((
                        Transform::from_xyz(0.0, 1.0 + slot as f32, 0.0),
                        ChildOf(root),
                    ));
                }
            }
        };
        spawn_children(&mut world);
        schedule.run(&mut world);

        // Despawn every child and spawn replacements in the same frame, reusing the freed
        // entity indices.
        let stale: Vec<Entity> = roots
            .iter()
            .flat_map(|&root| world.get::<Children>(root).unwrap().iter())
            .collect();
        for child in stale {
            world.despawn(child);
        }
        spawn_children(&mut world);
        schedule.run(&mut world);

        let mut children = world.query::<(&Transform, &GlobalTransform, &ChildOf)>();
        for (transform, global_transform, child_of) in children.iter(&world) {
            let root_transform = world.get::<Transform>(child_of.parent()).unwrap();
            assert_eq!(
                global_transform,
                &(GlobalTransform::from(*root_transform) * *transform),
                "respawned child kept a stale GlobalTransform",
            );
        }
    }

    #[cfg(feature = "multi_threaded")]
    #[test]
    fn wide_static_container_indexed_propagation_matches_fallback() {
        ComputeTaskPool::get_or_init(TaskPool::default);

        fn run(with_index: bool) -> Vec<(GlobalTransform, bool)> {
            let mut world = World::default();
            world.insert_resource(StaticTransformOptimizations::default());
            if with_index {
                world.init_resource::<DirtyTransformChildren>();
            }
            let mut schedule = Schedule::default();
            schedule.add_systems(
                (mark_dirty_trees, sync_simple_transforms, propagate_parent_transforms).chain(),
            );

            let world_root = world.spawn(Transform::from_xyz(10.0, 0.0, 0.0)).id();
            let cell = world
                .spawn((Transform::from_xyz(0.0, 5.0, 0.0), ChildOf(world_root)))
                .id();
            let children: Vec<Entity> = (0..2000)
                .map(|i| {
                    world
                        .spawn((Transform::from_xyz(i as f32, 0.0, 0.0), ChildOf(cell)))
                        .id()
                })
                .collect();
            let moving = [children[7], children[513], children[1999]];
            let grandchild = world
                .spawn((Transform::from_xyz(0.0, 0.0, 3.0), ChildOf(moving[1])))
                .id();

            // Initial propagation settles all 2,000 static children.
            schedule.run(&mut world);

            let mut snapshots = Vec::new();
            let mut observe = Schedule::default();
            #[derive(Resource, Default)]
            struct Snap(Vec<(GlobalTransform, bool)>);
            world.init_resource::<Snap>();
            observe.add_systems(|q: Query<Ref<GlobalTransform>>, mut snap: ResMut<Snap>| {
                snap.0.extend(q.iter().map(|g| (*g, g.is_changed())));
            });
            observe.run(&mut world);
            world.resource_mut::<Snap>().0.clear();

            for frame in 1..=5 {
                for (k, &entity) in moving.iter().enumerate() {
                    world.get_mut::<Transform>(entity).unwrap().translation.y =
                        (frame * 10 + k) as f32;
                }
                if frame == 3 {
                    world.get_mut::<Transform>(grandchild).unwrap().translation.z = 9.0;
                }
                schedule.run(&mut world);
                observe.run(&mut world);
                snapshots.extend(world.resource_mut::<Snap>().0.drain(..));
            }
            snapshots
        }

        assert_eq!(run(true), run(false));
    }
}
