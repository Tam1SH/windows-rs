# `TemplatedList` ignored `item_key` on reorder, causing full remounts for every row that changed position

## Symptom

A `list_view`/`grid_view` sorted by a frequently-changing value (e.g. a
process table sorted by live CPU%, where the ranking reshuffles almost
every tick) visibly flickered - specifically, any row whose visual
position changed between two consecutive renders would flash/reset its
content, most noticeably an `Image` loaded from a `file:///` URI (WinUI
decodes `BitmapImage` from a URI asynchronously even when the file is
already on disk, so a freshly-mounted `Image` control briefly renders
blank before the decode completes - a visible pop-in on every affected
row).

The consuming app (uniproc's Processes page) had already wrapped the
expensive part of each row (an icon-cache lookup) in `memo(...)` keyed on
stable identity fields (executable path / package name), deliberately
excluding volatile per-tick fields (CPU%, memory) from the memo key. That
fix had no effect on the flicker for rows that changed sort position -
the memo was being invalidated by something outside its own key.

## Root cause

`TemplatedListElement`/`items_impl` has carried a per-item `item_key`
(surfaced via `with_key_selector`) for a while, but nothing in the
reconciler ever read it. Two separate gaps combined:

1. **`TemplatedListElement::same_items_as`** (the guard deciding whether
   `update_templated_list` needs to touch realized rows at all) compared
   only `items_ptr()` - `Rc` pointer identity of the whole backing items
   collection. Real call sites (e.g. `guinea`'s `table_with_sort_indicator`)
   rebuild the `Vec<T>` fresh on every render, so `items_ptr()` never
   matches between renders and this guard is effectively always "items
   differ" - harmless on its own (just means the refresh path always
   runs), but it meant the positional bug below fired on every render, not
   just genuine reorders.

2. **`refresh_realized_rows`** (the actual per-row diff) iterated by
   `row_idx` - raw visual/native slot position - and diffed "whatever
   `Element` was rendered into this slot last time" against "whatever's
   supposed to be in this slot now," with no concept of "the logical item
   that used to be at slot 5 is now at slot 2, carry its `ControlId`/state
   along." A process moving from row_idx 5 to row_idx 2 was invisible to
   this code as a *move* - slot 2 just looked like it went from holding
   process A to holding process B, so the reconciler ran a full diff of
   two structurally-unrelated `Element`s and typically remounted, throwing
   away the outgoing element's `ComponentInstance` (and with it, the memo
   cache the app had set up specifically to survive per-tick data churn).

## Fix

Added a keyed path, used whenever every item in the list reports a key
(`TemplatedListElement::fully_keyed()`, previously gated behind
`#[cfg(feature = "test")]`, now available in production code):

- `refresh_realized_rows_keyed` (new, in
  `crates/libs/reactor/src/reconciler/templated.rs`) pulls every
  currently-realized row out of `state.rows`, indexed by its *old* key
  (falling back to positional matching only for unkeyed lists via the
  untouched `refresh_realized_rows_positional`).
- For each new position, if its key matches an old (possibly
  differently-positioned) row: reuse the existing `content_id` - a
  `can_skip_update` hit reattaches it with no diff at all; otherwise a
  normal `self.update(...)` diffs the *matched* old/new pair (same
  logical item, so props usually differ only in the fields that actually
  changed) instead of two unrelated items.
- Keys with no match in the new set are unmounted; keys with no match in
  the old set are freshly mounted. Neither path changed.

### Follow-up bug found while testing against the real app

The first version of the fix called
`self.backend.set_templated_row_content(id, new_row_idx, Some(content_id))`
to reattach a moved row's content at its new slot without first detaching
it from its old slot's native container. WinUI containers hold a
`UIElement` as content via `container.SetContent(&ui)`
(`crates/libs/reactor/src/backend/winui/mod.rs`), and a `UIElement` can
only have one visual parent at a time - attaching it to a second container
while still parented to the first fails at the WinUI layer:

```
windows-reactor: ignored error at .../backend/winui/mod.rs:1889:33:
Error { code: HRESULT(0x80070057), message: "The parameter is incorrect." }
```

This didn't crash the app (the error is caught and logged, not
propagated), but it meant moved rows silently failed to reattach their
content correctly.

Fixed by batching the reconciliation into two passes: collect every
old-slot detach (`set_templated_row_content(id, old_row_idx, None)`)
across the whole update first, run all of them, *then* run every new-slot
attach. This also handles the swap case correctly (key A: slot 3 → 7, key
B: slot 7 → 3 in the same update) - both old slots are cleared before
either new attach runs, so no attach ever targets a slot whose previous
occupant hasn't been detached yet.

## Tests

[`crates/tests/libs/reactor/tests/templated_list_keyed_reorder.rs`](../../tests/libs/reactor/tests/templated_list_keyed_reorder.rs):

- a same-keys reorder (plus a prop change on one item) produces zero
  Create/Destroy ops and reuses `content_id`s at their new slots
- an add+remove in the same update mounts/unmounts exactly the changed
  keys while continuing keys keep their identity
- `swapping_two_keyed_rows_detaches_both_before_reattaching_either`
  asserts, via the ops log, that both `ClearRowContent` detaches happen
  before either `MountRowContent` attach

## Scope / non-goals

A key that moves from outside the currently-realized virtualization
window to inside it (or vice versa) within the same update is still
treated as a mount/unmount, not a move - there's no prior native
container to reuse for a row that was never realized, and virtualization
deciding what's realized is orthogonal to this fix. This only eliminates
churn for rows that stay within the currently-visible/realized set and
simply reorder among themselves - which is the case that was actually
producing visible flicker in the field (a live-sorted table's top ranks
reshuffling among already-visible rows).
