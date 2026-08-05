use std::cell::Cell;
use std::rc::Rc;

use test_reactor::{Op, RecordingBackend};
use windows_reactor::{
    Component, Dispatcher, DispatcherQueuePriority, Element, Prop, PropValue, RenderCx, RenderHost,
    SetState, TextBlock, component, grid, memo,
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

struct Leaf {
    renders: Rc<Cell<u32>>,
    setter_out: Rc<std::cell::RefCell<Option<SetState<u64>>>>,
}

impl Component for Leaf {
    fn render(&self, _props: &(), cx: &mut RenderCx) -> Element {
        let (n, set) = cx.use_state(0_u64);
        *self.setter_out.borrow_mut() = Some(set);
        self.renders.set(self.renders.get() + 1);
        Element::TextBlock(TextBlock::new(format!("count-{n}")))
    }
}

/// Unlike `Wrapper` in the pass-through test, this owns a REAL widget (a
/// `Grid`) around the leaf - so it gets its own distinct `ControlId`,
/// separate from `Leaf`'s, connected only via `children_mirror`.
struct WidgetWrapper {
    renders: Rc<Cell<u32>>,
    leaf_renders: Rc<Cell<u32>>,
    setter_out: Rc<std::cell::RefCell<Option<SetState<u64>>>>,
}

impl Component for WidgetWrapper {
    fn render(&self, _props: &(), _cx: &mut RenderCx) -> Element {
        self.renders.set(self.renders.get() + 1);
        let leaf = component(
            Leaf {
                renders: Rc::clone(&self.leaf_renders),
                setter_out: Rc::clone(&self.setter_out),
            },
            (),
        );
        Element::Grid(grid(vec![leaf]))
    }
}

/// The root wraps `WidgetWrapper` in `memo(...)`, matching a cached route
/// segment: once mounted with unchanging unit props, `is_equivalent` is
/// always true, so `WidgetWrapper` only re-renders if something forces it.
struct Root {
    wrapper_renders: Rc<Cell<u32>>,
    leaf_renders: Rc<Cell<u32>>,
    setter_out: Rc<std::cell::RefCell<Option<SetState<u64>>>>,
}

impl Component for Root {
    fn render(&self, _props: &(), _cx: &mut RenderCx) -> Element {
        memo(
            WidgetWrapper {
                renders: Rc::clone(&self.wrapper_renders),
                leaf_renders: Rc::clone(&self.leaf_renders),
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

#[test]
fn memoised_widget_owning_wrapper_still_recurses_into_a_dirty_descendant() {
    let dispatcher = TestDispatcher::default();
    let wrapper_renders = Rc::new(Cell::new(0));
    let leaf_renders = Rc::new(Cell::new(0));
    let setter_out = Rc::new(std::cell::RefCell::new(None));

    let root: Box<dyn Component> = Box::new(Root {
        wrapper_renders: Rc::clone(&wrapper_renders),
        leaf_renders: Rc::clone(&leaf_renders),
        setter_out: Rc::clone(&setter_out),
    });
    let host = RenderHost::new(RecordingBackend::new(), root, dispatcher.clone());
    host.kick();
    dispatcher.drain();

    assert_eq!(wrapper_renders.get(), 1);
    assert_eq!(leaf_renders.get(), 1);
    assert_eq!(
        host.with_reconciler(|r| last_text(&r.backend.ops)),
        Some("count-0".to_string())
    );

    // The leaf mutates only its own state. `WidgetWrapper`'s props (unit,
    // unchanging) are unaffected, and it's memoised - so *only* the ancestor
    // walk in `force_state_dirty_components` can make its unchanged
    // `update_component` call still recurse into the dirty leaf beneath it.
    setter_out.borrow().as_ref().unwrap().call(1);
    dispatcher.drain();

    assert_eq!(
        leaf_renders.get(),
        2,
        "BUG: the memoised, unchanged WidgetWrapper swallowed the update - \
         its own needs_update didn't know a distinct-ControlId descendant was dirty"
    );
    assert_eq!(
        host.with_reconciler(|r| last_text(&r.backend.ops)),
        Some("count-1".to_string())
    );
}
