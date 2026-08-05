//! Regression: a "pass-through" component - one whose entire render output is
//! itself another `Element::Component`, with no real widget in between (e.g.
//! a router `Layout` whose `view()` is a bare `cx.outlet()`) - resolves to the
//! *same* `ControlId` as the nested component it wraps.
//!
//! Before the fix, `component_instances` stored a single `ComponentInstance`
//! per `ControlId`. Mounting such a pair called `register_component_instance`
//! twice for that one id - once for the inner component (during the recursive
//! `mount()` call), once for the outer wrapper right after - and the second
//! call silently displaced the first via `HashMap::insert`, discarding its
//! hooks/effects without ever invoking their cleanup. In the field this
//! surfaced as a `use_reducer` subscription (itself set up via
//! `use_effect_with_cleanup`) vanishing the instant it was created, and,
//! separately, once the wrapper and inner component were forced apart to
//! distinct ids, a `debug_assert` panic ("a state-dirty component was not
//! re-rendered by the pass") because the unchanged wrapper's `needs_update`
//! gate didn't know to recurse into its dirty child.
//!
//! The fix stores `component_instances` as `HashMap<ControlId, Vec<ComponentInstance>>`
//! (a stack): mounting a pass-through chain pushes one entry per level instead
//! of overwriting, and `force_state_dirty_components` walks ancestors so an
//! unchanged wrapper still recurses into a dirty descendant.

use std::cell::Cell;
use std::rc::Rc;

use test_reactor::{Op, RecordingBackend};
use windows_reactor::{
    Component, Dispatcher, DispatcherQueuePriority, Element, Prop, PropValue, RenderCx, RenderHost,
    SetState, TextBlock, component, memo,
};

type Job = Box<dyn FnOnce()>;

#[derive(Clone, Default)]
struct TestDispatcher {
    queue: Rc<std::cell::RefCell<Vec<Job>>>,
}

impl TestDispatcher {
    fn drain(&self) {
        loop {
            let item = {
                let mut q = self.queue.borrow_mut();
                if q.is_empty() { None } else { Some(q.remove(0)) }
            };
            match item {
                Some(f) => f(),
                None => break,
            }
        }
    }
}

impl Dispatcher for TestDispatcher {
    fn enqueue(&self, _p: DispatcherQueuePriority, f: Box<dyn FnOnce()>) -> bool {
        self.queue.borrow_mut().push(f);
        true
    }
}

/// The leaf: sets up a `use_effect_with_cleanup((), ..)` (mirrors a
/// `use_reducer` subscription's effect) and its own `use_state` so it can be
/// dirtied independently of its wrapper. Renders a real widget (`TextBlock`),
/// so it - not the wrapper - owns the shared `ControlId`.
struct Leaf {
    renders: Rc<Cell<u32>>,
    effect_setups: Rc<Cell<u32>>,
    effect_cleanups: Rc<Cell<u32>>,
    setter_out: Rc<std::cell::RefCell<Option<SetState<u64>>>>,
}

impl Component for Leaf {
    fn render(&self, _props: &(), cx: &mut RenderCx) -> Element {
        let (n, set) = cx.use_state(0_u64);
        *self.setter_out.borrow_mut() = Some(set);

        let setups = Rc::clone(&self.effect_setups);
        let cleanups = Rc::clone(&self.effect_cleanups);
        cx.use_effect_with_cleanup((), move || {
            setups.set(setups.get() + 1);
            let cleanups = Rc::clone(&cleanups);
            Some(move || cleanups.set(cleanups.get() + 1))
        });

        self.renders.set(self.renders.get() + 1);
        Element::TextBlock(TextBlock::new(format!("count-{n}")))
    }
}

/// The wrapper: a pure pass-through, exactly like `TabsLayout::view()`
/// returning a bare `cx.outlet()`. It has no widget and no state of its own -
/// its rendered `Element` IS the leaf's `Element::Component`, so it resolves
/// to the leaf's own `ControlId`.
struct Wrapper {
    renders: Rc<Cell<u32>>,
    effect_setups: Rc<Cell<u32>>,
    effect_cleanups: Rc<Cell<u32>>,
    setter_out: Rc<std::cell::RefCell<Option<SetState<u64>>>>,
}

impl Component for Wrapper {
    fn render(&self, _props: &(), _cx: &mut RenderCx) -> Element {
        component(
            Leaf {
                renders: Rc::clone(&self.renders),
                effect_setups: Rc::clone(&self.effect_setups),
                effect_cleanups: Rc::clone(&self.effect_cleanups),
                setter_out: Rc::clone(&self.setter_out),
            },
            (),
        )
    }
}

/// The root, exactly mirroring guinea's route-segment caching: it renders
/// `memo(Wrapper, ())` rather than plain `component(...)`, so once mounted,
/// `Wrapper`'s edge is treated as memoised and its `update_component` call
/// short-circuits to `!is_equivalent` (always false for unchanging unit
/// props) unless something explicitly forces it. This is the actual shape
/// that exposed the ancestor-forcing bug: with unmemoised edges throughout,
/// the trait's default `should_update` (`old_props != new_props`) already
/// returns `false` for unit props too, but only a memoised edge makes the
/// *very first* reconcile-level dirty gate (`is_component_state_dirty`,
/// keyed off this shared `ControlId`) the sole source of truth - which is
/// exactly what the pre-fix displacement bug corrupted.
struct Root {
    renders: Rc<Cell<u32>>,
    effect_setups: Rc<Cell<u32>>,
    effect_cleanups: Rc<Cell<u32>>,
    setter_out: Rc<std::cell::RefCell<Option<SetState<u64>>>>,
}

impl Component for Root {
    fn render(&self, _props: &(), _cx: &mut RenderCx) -> Element {
        memo(
            Wrapper {
                renders: Rc::clone(&self.renders),
                effect_setups: Rc::clone(&self.effect_setups),
                effect_cleanups: Rc::clone(&self.effect_cleanups),
                setter_out: Rc::clone(&self.setter_out),
            },
            (),
        )
    }
}

fn last_text(ops: &[Op]) -> Option<String> {
    ops.iter().rev().find_map(|op| match op {
        Op::SetProp { prop: Prop::Text, value: PropValue::Str(s), .. } => Some(s.clone()),
        _ => None,
    })
}

struct Harness {
    host: RenderHost<RecordingBackend, TestDispatcher>,
    dispatcher: TestDispatcher,
    renders: Rc<Cell<u32>>,
    effect_setups: Rc<Cell<u32>>,
    effect_cleanups: Rc<Cell<u32>>,
    setter_out: Rc<std::cell::RefCell<Option<SetState<u64>>>>,
}

fn setup() -> Harness {
    let dispatcher = TestDispatcher::default();
    let renders = Rc::new(Cell::new(0));
    let effect_setups = Rc::new(Cell::new(0));
    let effect_cleanups = Rc::new(Cell::new(0));
    let setter_out = Rc::new(std::cell::RefCell::new(None));

    let root: Box<dyn Component> = Box::new(Root {
        renders: Rc::clone(&renders),
        effect_setups: Rc::clone(&effect_setups),
        effect_cleanups: Rc::clone(&effect_cleanups),
        setter_out: Rc::clone(&setter_out),
    });
    let host = RenderHost::new(RecordingBackend::new(), root, dispatcher.clone());
    host.kick();
    dispatcher.drain();

    Harness { host, dispatcher, renders, effect_setups, effect_cleanups, setter_out }
}

#[test]
fn leaf_effect_survives_the_wrapper_registering_over_the_same_control_id() {
    let h = setup();

    // BUG (pre-fix): the wrapper's `register_component_instance` call, right
    // after the leaf's own registration during the same mount pass, silently
    // displaced the leaf's fresh `ComponentInstance` - dropping its
    // just-created effect state before the test ever got a chance to dirty
    // anything.
    assert_eq!(h.renders.get(), 1, "leaf mounts once");
    assert_eq!(
        h.effect_setups.get(),
        1,
        "BUG: leaf's mount-time effect was torn down (or never survived) because \
         the wrapper's registration under the same ControlId displaced it"
    );
    assert_eq!(h.effect_cleanups.get(), 0, "not unmounted yet, cleanup must not have run");
}

#[test]
fn leaf_own_state_dirty_rerenders_through_the_unchanged_pass_through_wrapper() {
    let h = setup();
    assert_eq!(h.renders.get(), 1);

    // The leaf mutates only its own state; the wrapper's rendered output is
    // structurally identical (still `component(Leaf, ())`). BUG (pre-fix):
    // once wrapper and leaf were forced onto distinct ids, the unchanged
    // wrapper's `needs_update` gate did not know a descendant was dirty and
    // never recursed - tripping `reconcile()`'s
    // "a state-dirty component was not re-rendered by the pass" debug_assert.
    h.setter_out.borrow().as_ref().unwrap().call(1);
    h.dispatcher.drain();

    assert_eq!(h.renders.get(), 2, "leaf re-renders from its own use_state");
    assert_eq!(
        h.host.with_reconciler(|r| last_text(&r.backend.ops)),
        Some("count-1".to_string())
    );
    assert_eq!(
        h.effect_setups.get(),
        1,
        "deps unchanged across the re-render - effect must not re-run"
    );
    assert_eq!(h.effect_cleanups.get(), 0);
}

#[test]
fn unmounting_the_pass_through_chain_cleans_up_every_stacked_instance_exactly_once() {
    let h = setup();
    assert_eq!(h.effect_setups.get(), 1);
    assert_eq!(h.effect_cleanups.get(), 0);

    // Both the wrapper's and the leaf's `ComponentInstance` live under the one
    // shared `ControlId` the reconciler assigned to the leaf's widget.
    let root_id = h.host.root_id().expect("root mounted");
    h.host.with_reconciler_mut(|r| r.unmount(root_id));

    assert_eq!(
        h.effect_cleanups.get(),
        1,
        "the leaf's cleanup must run exactly once on unmount, not zero (leaked) \
         and not more than once (double-freed stack entry)"
    );
}
