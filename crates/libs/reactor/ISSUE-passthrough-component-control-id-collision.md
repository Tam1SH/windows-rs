# Pass-through components sharing a `ControlId` silently displace each other's hooks/effects

## Symptom

A `Layout`/`Component` whose entire render output is *itself* another
`Element::Component` - no real widget in between (e.g. a router `Layout`
whose `view()` is a bare `cx.outlet()`) - could make a stateful descendant's
UI updates simply stop applying. In the field: a sidebar resize-drag handle
that kept firing pointer events (the actor received and processed every
message) but the UI never visually updated, and a Toggle button with the
same symptom. Restarting the app *did* pick up the last-persisted value, so
state was reaching the domain layer correctly - only the render side was
stuck.

Once the two components involved were forced onto distinct `ControlId`s (as
a workaround), the symptom changed to a hard panic:

```
thread 'main' panicked at reconciler.rs:230:17:
a state-dirty component was not re-rendered by the pass
```

## Root cause

`Reconciler::component_instances` was a plain `HashMap<ControlId, ComponentInstance>`
- one slot per id. But a `ControlId` is not 1:1 with "component": when a
component's `render()` returns `Element::Component(inner)` directly (no
widget of its own), `mount()`/`mount_component()` recurse into the inner
component and the *outer* component's `mount_component` call ends up
registering its own `ComponentInstance` under the exact same id the inner
component just registered under - via `HashMap::insert`, silently
overwriting it.

This has two independent consequences:

1. **Effects/subscriptions lost.** The overwritten (displaced)
   `ComponentInstance` owns a `RenderCx` holding any hooks the inner
   component set up via `use_effect_with_cleanup` (e.g. a `use_reducer`'s
   store subscription). Being silently dropped as a plain Rust value meant
   its cleanup was never explicitly run, and - worse - the map entry needed
   to look the instance back up (for dirty-checking, re-rendering, appeared/
   disappeared dispatch, `unmount`) was gone. Any dirty flag set on the
   *orphaned* instance (e.g. via a `SetState` call whose `Arc<AtomicBool>`
   handle survives independently of the map) became permanently invisible
   to `force_state_dirty_components()`, since it only scans map *values*.

2. **Ancestor never re-renders a dirty descendant.** Once the outer/inner
   pair are pushed onto distinct ids (removing the collision), a *memoised*
   outer edge (`windows_reactor::memo(...)`, matching route-segment caching
   that compares props for equality to skip unnecessary work) sees "no
   props change" and returns `needs_update = false` from
   `update_component`, since `forced_by_context` only checked
   `forced_components.contains(&id)` for *that exact id* - not for any
   dirty id further down the tree. The state-dirty descendant never gets
   recursed into, and `reconcile()`'s own bookkeeping (which expects every
   dirty component to have been revisited) trips its `debug_assert`.

## Minimal repro

Two independent tests, because the two fixes below turned out to be
independently necessary - verified by disabling each one in isolation and
confirming its own test (only) fails:

### 1. Collapsed `ControlId` (the stack fix)

[`crates/tests/libs/reactor/tests/passthrough_component_control_id_collision.rs`](../../tests/libs/reactor/tests/passthrough_component_control_id_collision.rs):

```
Root
 └─ memo(Wrapper, ())      // memoised edge, like a cached route segment
     └─ Wrapper::render()  // pass-through: no widget of its own
         └─ component(Leaf, ())
             └─ Leaf::render() -> real widget (TextBlock)
                              -> use_state + use_effect_with_cleanup
```

`Wrapper` and `Leaf` share one `ControlId` (Leaf's, since Wrapper mounts no
widget). Run against the pre-fix code (`git stash` the reconciler changes
and re-run):

- `leaf_effect_survives_the_wrapper_registering_over_the_same_control_id` -
  passes even pre-fix (the effect runs fine on first mount; the collision's
  damage is only visible once you try to act on the dirty state afterward).
- `leaf_own_state_dirty_rerenders_through_the_unchanged_pass_through_wrapper` -
  **fails pre-fix**: calling `Leaf`'s own `SetState` and draining the
  dispatcher never re-renders anything (`renders` stays `1`, the widget text
  never updates) - the exact "spams events, nothing changes" symptom.
- `unmounting_the_pass_through_chain_cleans_up_every_stacked_instance_exactly_once` -
  **fails pre-fix**: `Leaf`'s cleanup never runs on unmount (`effect_cleanups`
  stays `0`) because only the outer `Wrapper`'s instance was ever reachable
  from the map to be torn down.

Because everything here collapses onto one shared id, `forced_components`
already contains that id directly (no ancestor walk needed) - this test
does *not* exercise the ancestor-walk fix at all. Confirmed empirically:
temporarily gutting the ancestor-walk block in `force_state_dirty_components`
left this whole file (and the entire `test_reactor` suite) green.

### 2. Genuinely distinct ancestor `ControlId` (the ancestor-walk fix)

[`crates/tests/libs/reactor/tests/memoised_ancestor_dirty_descendant.rs`](../../tests/libs/reactor/tests/memoised_ancestor_dirty_descendant.rs):

```
Root
 └─ memo(WidgetWrapper, ())   // memoised edge
     └─ WidgetWrapper::render() -> Grid(...)   // owns a REAL widget - its own distinct ControlId
         └─ component(Leaf, ())                // reached via children_mirror, not id-collapse
             └─ Leaf::render() -> real widget (TextBlock), use_state
```

`WidgetWrapper` genuinely owns its own widget (a `Grid`), so its `ControlId`
differs from `Leaf`'s - they're connected only through `children_mirror`.
With the ancestor-walk block in `force_state_dirty_components` disabled
(everything else - the stack fix - left in place), this test reproduces the
*exact* original panic:

```
thread '...' panicked at reconciler.rs:237:17:
a state-dirty component was not re-rendered by the pass
```

With the ancestor walk restored, it passes.

## Fix

Changed `component_instances` to `HashMap<ControlId, Vec<ComponentInstance>>`
- a stack instead of a single slot:

- `register_component_instance` **pushes** instead of `insert`-overwriting.
- `take_component_instance` **pops from the end**. This is safe because
  mounting a pass-through chain always pushes innermost-first (the
  recursive `mount()` call registers the inner component before the outer
  one's own `register_component_instance` call runs), and updating always
  visits the chain outer-to-inner (the same order, just reversed) - so
  popping from the end during update always returns the instance for the
  level currently being processed.
- `unmount`, `is_component_state_dirty`, `force_state_dirty_components`,
  `collect_affected_components`, and the appeared/disappeared dispatch in
  `templated.rs` all now iterate every instance stacked at an id instead of
  assuming exactly one.

Separately, `force_state_dirty_components()` now also walks *up* the
ancestor chain from each dirty component (via a reverse `parent_of` map
built from `children_mirror`) and adds every ancestor to
`forced_components`, so `update_component`'s existing (and otherwise
unchanged) `forced_by_context` check naturally covers ancestors of a dirty
descendant without broadening it to "re-render anything, anywhere" (an
earlier, broader attempt - adding `|| self.force_component_rerender`
directly to `needs_update` - broke
`changing_a_provision_only_rerenders_consumers_that_read_it`, since it made
every component re-render on any unrelated dirty state anywhere in the
tree).

Both fixes are independent and both are needed: the stack fix alone doesn't
help an already-correctly-separated ancestor recurse into a dirty
descendant; the ancestor-walk fix alone doesn't help if the descendant's
dirty flag was never reachable in the first place because its instance got
displaced.
