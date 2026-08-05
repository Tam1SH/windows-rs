# `set_pointer_handlers` revokes and resubscribes every native pointer event on every render, silently ending an in-progress `.capture_pointer_on_press()` capture

`diff_modifiers` calls `set_pointer_handlers` whenever a widget's `PointerHandlers` struct compares unequal to the previous one. But `Callback`'s `PartialEq` is `Rc::ptr_eq`, and a widget's closures (`.on_pointer_moved(|info| ...)` etc.) are freshly reallocated on *every* render, so two functionally-identical closures from consecutive renders never compare equal - every re-render therefore fully revokes and resubscribes `PointerPressed`/`Moved`/`Released`/`CaptureLost`/`Canceled`.

For a drag gesture this is fatal, not just wasteful: a handler using `.capture_pointer_on_press()` typically calls some state setter on every `PointerMoved` (e.g. updating a resize handle's width), which triggers a re-render, which revokes and resubscribes the pointer events *mid-drag* - tearing down the very subscription the capture was routed through. In practice this means only the first `PointerMoved` after a capturing `PointerPressed` ever lands; the rest of the drag goes silent even though the button is still held and the cursor keeps moving.

Reproduction sketch:
```rust
border(Element::Empty)
    .capture_pointer_on_press()
    .on_pointer_pressed(|info| { /* start drag */ })
    .on_pointer_moved(move |info| {
        // any state update here triggers a re-render, which resubscribes
        // this exact handler, which - on real WinUI - drops the capture
        set_width.call(new_width);
    })
```

Suggested fix: keep the native subscriptions stable across renders and have them read the current callbacks through a shared `Rc<RefCell<PointerHandlers>>` instead of closing over a `Callback` directly - `set_pointer_handlers` would update that cell in place when handlers are already subscribed for the control, and only do a real revoke+resubscribe on first attach or on a `Some -> None` transition. Happy to open a PR for this.
