use std::cell::RefCell;
use std::rc::Rc;

use rustc_hash::FxHashMap;

use super::*;

pub struct TemplatedListState {
    pub element: TemplatedListElement,
    pub rows: Vec<Option<RealizedRow>>,
}

pub struct RealizedRow {
    pub rendered: Element,
    pub content_id: ControlId,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RealizationRequest {
    Realize { list_id: ControlId, row_idx: usize },
    Recycle { list_id: ControlId, row_idx: usize },
}

pub type RealizationQueue = Rc<RefCell<Vec<RealizationRequest>>>;

pub fn new_realization_queue() -> RealizationQueue {
    Rc::new(RefCell::new(Vec::new()))
}

impl<B: Backend + 'static> Reconciler<B> {
    pub fn mount_templated_list(&mut self, tl: &TemplatedListElement) -> ControlId {
        let kind = match tl.kind {
            TemplatedKind::ListView => ControlKind::ListView,
            TemplatedKind::GridView => ControlKind::GridView,
            TemplatedKind::FlipView => ControlKind::FlipView,
        };
        let id = self.acquire_control(kind);
        self.apply_modifiers(id, &tl.modifiers);

        let count = tl.item_count();
        let mut rows: Vec<Option<RealizedRow>> = Vec::with_capacity(count);
        rows.resize_with(count, || None);
        self.templated_lists.insert(
            id,
            TemplatedListState {
                element: tl.clone(),
                rows,
            },
        );

        if tl.has_selection_handler() {
            let trampoline = self.selection_callbacks.entry(id).or_default().clone();
            *trampoline.borrow_mut() = tl.raw_selection_callback();
            let trampoline_c = Rc::clone(&trampoline);
            let cb = Callback::new(move |idx: i32| {
                if let Some(inner) = trampoline_c.borrow().as_ref() {
                    inner.invoke(idx);
                }
            });
            self.backend.attach_templated_selection_changed(id, cb);
        }

        if tl.has_reorder_handler() {
            let trampoline = self.reorder_callbacks.entry(id).or_default().clone();
            *trampoline.borrow_mut() = tl.raw_reorder_callback();
            let trampoline_c = Rc::clone(&trampoline);
            let cb = Callback::new(move |order: Vec<usize>| {
                if let Some(inner) = trampoline_c.borrow().as_ref() {
                    inner.invoke(order);
                }
            });
            self.backend.attach_templated_reorder(id, cb);
        }

        // WinUI container-recycling events (ContainerContentChanging) fire
        // during scrolling, outside any render pass. The realize/recycle
        // closures enqueue work and then ask the host to render, so the queue
        // is drained on the next UI-thread frame. `request_render` coalesces,
        // so a burst of scroll events costs about one reconcile per frame.
        let queue_r = Rc::clone(&self.realization_queue);
        let queue_c = Rc::clone(&self.realization_queue);
        let rerender_r = Rc::clone(&self.request_rerender);
        let rerender_c = Rc::clone(&self.request_rerender);
        let list_id = id;
        let realize: Rc<dyn Fn(usize)> = Rc::new(move |row_idx: usize| {
            queue_r
                .borrow_mut()
                .push(RealizationRequest::Realize { list_id, row_idx });
            (rerender_r)();
        });
        let recycle: Rc<dyn Fn(usize)> = Rc::new(move |row_idx: usize| {
            queue_c
                .borrow_mut()
                .push(RealizationRequest::Recycle { list_id, row_idx });
            (rerender_c)();
        });
        self.backend
            .attach_templated_realization(id, realize, recycle);

        self.backend.set_templated_item_count(id, count);
        self.backend
            .set_templated_selection_mode(id, tl.selection_mode);
        if tl.can_drag_items {
            self.backend.set_templated_can_drag_items(id, true);
        }
        if tl.can_reorder_items {
            self.backend.set_templated_can_reorder_items(id, true);
        }
        if tl.allow_drop {
            self.backend.set_templated_allow_drop(id, true);
        }
        let sel = tl.selected_index();
        if sel >= 0 {
            self.backend.set_templated_selected_index(id, sel);
        }

        // FlipView is not a ListViewBase and has no container-recycling
        // events, so it can't self-virtualize. Realize every row up front; it
        // shows one item at a time, so the working set stays tiny anyway.
        if matches!(tl.kind, TemplatedKind::FlipView) {
            let mut q = self.realization_queue.borrow_mut();
            for row_idx in 0..count {
                q.push(RealizationRequest::Realize {
                    list_id: id,
                    row_idx,
                });
            }
        }

        id
    }

    pub fn update_templated_list(
        &mut self,
        old: &TemplatedListElement,
        new: &TemplatedListElement,
        id: ControlId,
    ) {
        self.diff_modifiers(id, &old.modifiers, &new.modifiers);

        if let Some(state) = self.templated_lists.get_mut(&id) {
            state.element = new.clone();
        }

        if let Some(cell) = self.selection_callbacks.get(&id) {
            *cell.borrow_mut() = new.raw_selection_callback();
        }

        if let Some(cell) = self.reorder_callbacks.get(&id) {
            *cell.borrow_mut() = new.raw_reorder_callback();
        }

        if old.selected_index() != new.selected_index() {
            self.backend
                .set_templated_selected_index(id, new.selected_index());
        }

        if old.selection_mode != new.selection_mode {
            self.backend
                .set_templated_selection_mode(id, new.selection_mode);
        }

        if old.can_drag_items != new.can_drag_items {
            self.backend
                .set_templated_can_drag_items(id, new.can_drag_items);
        }

        if old.can_reorder_items != new.can_reorder_items {
            self.backend
                .set_templated_can_reorder_items(id, new.can_reorder_items);
        }

        if old.allow_drop != new.allow_drop {
            self.backend.set_templated_allow_drop(id, new.allow_drop);
        }

        let old_count = old.item_count();
        let new_count = new.item_count();
        if old_count != new_count {
            let to_unmount: Vec<(usize, ControlId)> = {
                let state = self.templated_lists.get_mut(&id).unwrap();
                let mut out = Vec::new();
                if new_count < state.rows.len() {
                    for (i, row) in state.rows.drain(new_count..).enumerate() {
                        if let Some(row) = row {
                            out.push((new_count + i, row.content_id));
                        }
                    }
                }
                state.rows.resize_with(new_count, || None);
                out
            };
            for (row_idx, cid) in to_unmount {
                self.backend.set_templated_row_content(id, row_idx, None);
                self.unmount(cid);
            }
            self.backend.set_templated_item_count(id, new_count);

            // FlipView doesn't self-virtualize, so realize any rows added by
            // the growth (ListView/GridView get these from WinUI recycling).
            if matches!(new.kind, TemplatedKind::FlipView) && new_count > old_count {
                let mut q = self.realization_queue.borrow_mut();
                for row_idx in old_count..new_count {
                    q.push(RealizationRequest::Realize {
                        list_id: id,
                        row_idx,
                    });
                }
            }
        }

        if !old.same_items_as(new) {
            self.refresh_realized_rows(id, old, new);
        }
    }

    fn refresh_realized_rows(
        &mut self,
        id: ControlId,
        old: &TemplatedListElement,
        new: &TemplatedListElement,
    ) {
        let realized_indices: Vec<usize> = {
            let state = self.templated_lists.get(&id).unwrap();
            state
                .rows
                .iter()
                .enumerate()
                .filter_map(|(i, r)| r.as_ref().map(|_| i))
                .collect()
        };

        // Keyed reconciliation: when every item (old and new) carries a
        // stable key, match continuing rows by key rather than by raw
        // position, so a row that merely changed rank (e.g. a re-sort)
        // keeps its realized content/native handle instead of being
        // unmounted+remounted just because something else now occupies
        // its old slot.
        if old.fully_keyed() && new.fully_keyed() {
            self.refresh_realized_rows_keyed(id, old, new, realized_indices);
        } else {
            self.refresh_realized_rows_positional(id, new, realized_indices);
        }
    }

    fn refresh_realized_rows_keyed(
        &mut self,
        id: ControlId,
        old: &TemplatedListElement,
        new: &TemplatedListElement,
        realized_indices: Vec<usize>,
    ) {
        // Pull every currently-realized row out of state, keyed by the
        // logical key it held under the OLD element. After this, all those
        // slots are `None` in `state.rows`; the loop below re-fills them
        // (via move, fresh mount, or no-op) and whatever remains unclaimed
        // in `old_by_key` afterwards is truly gone and gets unmounted.
        let mut old_by_key: FxHashMap<String, (usize, RealizedRow)> = FxHashMap::default();
        {
            let state = self.templated_lists.get_mut(&id).unwrap();
            for &row_idx in &realized_indices {
                if let Some(row) = state.rows[row_idx].take() {
                    let key = old
                        .item_key(row_idx)
                        .unwrap_or_else(|| format!("__pos_{row_idx}"));
                    old_by_key.insert(key, (row_idx, row));
                }
            }
        }

        let new_count = new.item_count();

        // A `UIElement` can only have one visual parent at a time in
        // WinUI/XAML. When a continuing key moves to a different row_idx we
        // must detach it from its OLD container before attaching it to its
        // NEW container, otherwise the attach throws (E_INVALIDARG). Doing
        // this inline per-item is not safe either: if two keys swap slots
        // in the same pass (A: 3->7, B: 7->3), attaching A into slot 7
        // before B has been detached from slot 7 would still fail. So we
        // split the pass in two: first detach every moving row from its OLD
        // slot (batch), then attach every row to its NEW slot (batch).
        // Non-moving rows (old_row_idx == row_idx) are left alone entirely.
        let mut detach_old_slots: Vec<usize> = Vec::new();
        let mut pending_attach: Vec<(usize, Option<ControlId>)> = Vec::new();
        let mut row_updates: Vec<(usize, RealizedRow)> = Vec::new();
        let mut appeared: Vec<ControlId> = Vec::new();

        for row_idx in &realized_indices {
            let row_idx = *row_idx;
            if row_idx >= new_count {
                continue;
            }

            let key_new = new
                .item_key(row_idx)
                .unwrap_or_else(|| format!("__pos_{row_idx}"));
            let new_el = new.build_item_view(row_idx);

            if let Some((old_row_idx, old_row)) = old_by_key.remove(&key_new) {
                // Continuing item, possibly at a different slot: reuse its
                // realized content instead of unmounting/remounting.
                if can_skip_update(&old_row.rendered, &new_el) {
                    self.debug_elements_skipped += 1;
                    if old_row_idx != row_idx {
                        detach_old_slots.push(old_row_idx);
                        pending_attach.push((row_idx, Some(old_row.content_id)));
                    }
                    row_updates.push((
                        row_idx,
                        RealizedRow {
                            rendered: new_el,
                            content_id: old_row.content_id,
                        },
                    ));
                    continue;
                }

                match self.update(&old_row.rendered, &new_el, old_row.content_id) {
                    Some(nid) => {
                        if old_row_idx != row_idx || nid != old_row.content_id {
                            if old_row_idx != row_idx {
                                detach_old_slots.push(old_row_idx);
                            }
                            pending_attach.push((row_idx, Some(nid)));
                        }
                        row_updates.push((
                            row_idx,
                            RealizedRow {
                                rendered: new_el,
                                content_id: nid,
                            },
                        ));
                    }
                    None => {
                        if old_row_idx != row_idx {
                            detach_old_slots.push(old_row_idx);
                        }
                        pending_attach.push((row_idx, None));
                    }
                }
                continue;
            }

            // Brand-new key at this position: no existing content to reuse.
            // This does not go through the move/detach dance at all — it
            // has no prior container to detach from.
            let Some(content_id) = self.mount(&new_el) else {
                pending_attach.push((row_idx, None));
                continue;
            };
            pending_attach.push((row_idx, Some(content_id)));
            row_updates.push((
                row_idx,
                RealizedRow {
                    rendered: new_el,
                    content_id,
                },
            ));
            appeared.push(content_id);
        }

        // Pass 1: detach every moving row from its OLD slot first, across
        // the whole batch. This must fully complete before any attach runs,
        // so that a swap (A: 3->7, B: 7->3) never tries to attach into a
        // slot that's still occupied by not-yet-detached content.
        for old_row_idx in detach_old_slots {
            self.backend.set_templated_row_content(id, old_row_idx, None);
        }

        // Pass 2: attach/clear every row at its NEW (current) slot now that
        // all old parenting has been cleared.
        for (row_idx, content) in pending_attach {
            self.backend.set_templated_row_content(id, row_idx, content);
        }

        if let Some(state) = self.templated_lists.get_mut(&id) {
            for (row_idx, row) in row_updates {
                state.rows[row_idx] = Some(row);
            }
        }
        for content_id in appeared {
            self.dispatch_appeared(content_id);
        }

        // Keys still left over were realized before but have no home in the
        // new item set within the realized window (removed entirely, or
        // moved out of the currently-realized range) — free their content.
        for (_, (_, row)) in old_by_key {
            self.unmount(row.content_id);
        }
    }

    fn refresh_realized_rows_positional(
        &mut self,
        id: ControlId,
        new: &TemplatedListElement,
        realized_indices: Vec<usize>,
    ) {
        for row_idx in realized_indices {
            if row_idx >= new.item_count() {
                continue;
            }
            let (old_el, content_id) = {
                let state = self.templated_lists.get(&id).unwrap();
                let row = state.rows[row_idx].as_ref().unwrap();
                (row.rendered.clone(), row.content_id)
            };
            let new_el = new.build_item_view(row_idx);

            if can_skip_update(&old_el, &new_el) {
                self.debug_elements_skipped += 1;
                if let Some(state) = self.templated_lists.get_mut(&id)
                    && let Some(Some(row)) = state.rows.get_mut(row_idx)
                {
                    row.rendered = new_el;
                }
                continue;
            }

            let new_id = self.update(&old_el, &new_el, content_id);
            if let Some(nid) = new_id {
                if let Some(state) = self.templated_lists.get_mut(&id)
                    && let Some(slot) = state.rows.get_mut(row_idx)
                {
                    *slot = Some(RealizedRow {
                        rendered: new_el,
                        content_id: nid,
                    });
                }
                if nid != content_id {
                    self.backend
                        .set_templated_row_content(id, row_idx, Some(nid));
                }
            } else {
                if let Some(state) = self.templated_lists.get_mut(&id)
                    && let Some(slot) = state.rows.get_mut(row_idx)
                {
                    *slot = None;
                }
                self.backend.set_templated_row_content(id, row_idx, None);
            }
        }
    }

    pub fn drain_realizations(&mut self) {
        let drained = {
            let mut q = self.realization_queue.borrow_mut();
            std::mem::take(&mut *q)
        };
        for req in drained {
            match req {
                RealizationRequest::Realize { list_id, row_idx } => {
                    self.realize_row_inner(list_id, row_idx);
                }
                RealizationRequest::Recycle { list_id, row_idx } => {
                    self.recycle_row_inner(list_id, row_idx);
                }
            }
        }
    }

    fn realize_row_inner(&mut self, list_id: ControlId, row_idx: usize) {
        let (rendered, count) = {
            let Some(state) = self.templated_lists.get(&list_id) else {
                return;
            };
            if row_idx >= state.element.item_count() {
                return;
            }
            (
                state.element.build_item_view(row_idx),
                state.element.item_count(),
            )
        };

        if let Some(existing) = self.clear_row_realized_state(list_id, row_idx) {
            self.unmount(existing);
        }

        let Some(content_id) = self.mount(&rendered) else {
            return;
        };

        self.backend
            .set_templated_row_content(list_id, row_idx, Some(content_id));
        if let Some(state) = self.templated_lists.get_mut(&list_id) {
            if state.rows.len() < count {
                state.rows.resize_with(count, || None);
            }
            state.rows[row_idx] = Some(RealizedRow {
                rendered,
                content_id,
            });
        }

        self.dispatch_appeared(content_id);
    }

    fn recycle_row_inner(&mut self, list_id: ControlId, row_idx: usize) {
        let Some(existing) = self.clear_row_realized_state(list_id, row_idx) else {
            return;
        };

        self.dispatch_disappeared(existing);
        self.backend
            .set_templated_row_content(list_id, row_idx, None);
        if self.defer_templated_unmounts {
            self.deferred_unmounts.push(existing);
        } else {
            self.unmount(existing);
        }
    }

    fn clear_row_realized_state(
        &mut self,
        list_id: ControlId,
        row_idx: usize,
    ) -> Option<ControlId> {
        let state = self.templated_lists.get_mut(&list_id)?;
        let row = state.rows.get_mut(row_idx)?;
        row.take().map(|r| r.content_id)
    }

    fn dispatch_appeared(&mut self, id: ControlId) {
        if self.appeared_listener_count == 0 {
            return;
        }
        let subtree = self.collect_subtree_ids(id);
        for node in subtree {
            if let Some(insts) = self.component_instances.get_mut(&node) {
                for inst in insts.iter_mut() {
                    if !inst.last_obj.has_on_appeared() {
                        continue;
                    }
                    inst.render_cx
                        .set_context_stack(Rc::clone(&self.context_stack));
                    inst.last_obj.invoke_appeared(&mut inst.render_cx);
                }
            }
        }
    }

    fn dispatch_disappeared(&mut self, id: ControlId) {
        if self.disappeared_listener_count == 0 {
            return;
        }
        let subtree = self.collect_subtree_ids(id);
        for node in subtree {
            if let Some(insts) = self.component_instances.get_mut(&node) {
                for inst in insts.iter_mut() {
                    if !inst.last_obj.has_on_disappeared() {
                        continue;
                    }
                    inst.render_cx
                        .set_context_stack(Rc::clone(&self.context_stack));
                    inst.last_obj.invoke_disappeared(&mut inst.render_cx);
                }
            }
        }
    }

    fn collect_subtree_ids(&self, id: ControlId) -> Vec<ControlId> {
        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(node) = stack.pop() {
            out.push(node);
            if let Some(children) = self.children_mirror.get(&node) {
                for child in children.iter().rev() {
                    stack.push(*child);
                }
            }
        }
        out
    }
}
