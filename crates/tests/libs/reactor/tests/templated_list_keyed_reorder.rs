use std::rc::Rc;

use test_reactor::{Op, RecordingBackend};
use windows_reactor::ControlKind;
use windows_reactor::Reconciler;
use windows_reactor::list_view;
use windows_reactor::{Element, TextBlock};

fn noop() -> Rc<dyn Fn()> {
    Rc::new(|| {})
}

/// Items are `(key, label)` pairs so a row's key and its rendered content
/// can be varied independently — needed to prove a moved row keeps its
/// content_id even when its label also changes in the same update.
fn make_list(items: Vec<(&'static str, &'static str)>) -> Element {
    list_view(items, |(_, label), _| TextBlock::new(label.to_string()))
        .with_key_selector(|(key, _)| key.to_string())
        .build()
}

fn mount_list(
    items: Vec<(&'static str, &'static str)>,
) -> (
    Reconciler<RecordingBackend>,
    Element,
    windows_reactor::ControlId,
) {
    let el = make_list(items);
    let mut r = Reconciler::new(RecordingBackend::new());
    let list_id = r
        .reconcile(None, &el, None, noop())
        .expect("mount produced an id");
    r.drain_realizations();
    (r, el, list_id)
}

#[test]
fn reordering_keyed_rows_reuses_content_ids_without_remount() {
    let items = vec![
        ("A", "row-A"),
        ("B", "row-B"),
        ("C", "row-C"),
        ("D", "row-D"),
        ("E", "row-E"),
    ];
    let (mut r, old_el, list_id) = mount_list(items);

    // Realize all 5 rows (simulating a fully-visible, non-virtualized window).
    for i in 0..5 {
        r.backend.simulate_prepare_row(list_id, i);
    }
    r.drain_realizations();

    let contents_before = r.backend.row_contents_of(list_id);
    let id_a = contents_before[&0];
    let id_b = contents_before[&1];
    let id_c = contents_before[&2];
    let id_d = contents_before[&3];
    let id_e = contents_before[&4];

    // Reorder [A,B,C,D,E] -> [C,A,E,B,D], same keys throughout, and change
    // B's label to prove prop-diffing still happens on moved rows.
    let new_el = make_list(vec![
        ("C", "row-C"),
        ("A", "row-A"),
        ("E", "row-E"),
        ("B", "row-B-changed"),
        ("D", "row-D"),
    ]);

    r.backend.clear_ops();
    let _ = r.reconcile(Some(&old_el), &new_el, Some(list_id), noop());
    r.drain_realizations();

    // No continuing key should have been destroyed or freshly created.
    assert!(
        !r.backend
            .ops
            .iter()
            .any(|op| matches!(op, Op::Destroy { .. })),
        "no continuing row should be destroyed on a pure reorder, ops: {:?}",
        r.backend.ops
    );
    assert!(
        !r.backend.ops.iter().any(|op| matches!(
            op,
            Op::Create {
                kind: ControlKind::TextBlock,
                ..
            }
        )),
        "no continuing row should be freshly created on a pure reorder, ops: {:?}",
        r.backend.ops
    );

    // Each logical row kept its original content_id, just at a new slot.
    let contents_after = r.backend.row_contents_of(list_id);
    assert_eq!(contents_after[&0], id_c, "slot 0 should now hold C's content");
    assert_eq!(contents_after[&1], id_a, "slot 1 should now hold A's content");
    assert_eq!(contents_after[&2], id_e, "slot 2 should now hold E's content");
    assert_eq!(contents_after[&3], id_b, "slot 3 should now hold B's content");
    assert_eq!(contents_after[&4], id_d, "slot 4 should now hold D's content");

    // B's label change should still have been diffed onto its reused content.
    let text_updates: Vec<String> = r
        .backend
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::SetProp {
                prop: windows_reactor::Prop::Text,
                value: windows_reactor::PropValue::Str(s),
                ..
            } => Some(s.clone()),
            _ => None,
        })
        .collect();
    assert!(
        text_updates.iter().any(|s| s == "row-B-changed"),
        "expected B's label update to be applied to its reused content, saw {text_updates:?}"
    );
}

#[test]
fn swapping_two_keyed_rows_detaches_both_before_reattaching_either() {
    // A direct swap: key at slot 1 and key at slot 3 trade places in the
    // same update. A UIElement can only have one visual parent at a time,
    // so naively doing "detach old, attach new" per item in list order can
    // attach into a slot that's still occupied by not-yet-detached content
    // (e.g. attach B into slot 1 before A has been cleared out of slot 1).
    // The fix batches ALL detaches for the whole move-set before ANY
    // attach runs.
    let items = vec![
        ("A", "row-A"),
        ("B", "row-B"),
        ("C", "row-C"),
        ("D", "row-D"),
        ("E", "row-E"),
    ];
    let (mut r, old_el, list_id) = mount_list(items);

    for i in 0..5 {
        r.backend.simulate_prepare_row(list_id, i);
    }
    r.drain_realizations();

    let contents_before = r.backend.row_contents_of(list_id);
    let id_a = contents_before[&0];
    let id_b = contents_before[&1];
    let id_c = contents_before[&2];
    let id_d = contents_before[&3];
    let id_e = contents_before[&4];

    // Swap B (slot 1) and D (slot 3); everything else stays put.
    let new_el = make_list(vec![
        ("A", "row-A"),
        ("D", "row-D"),
        ("C", "row-C"),
        ("B", "row-B"),
        ("E", "row-E"),
    ]);

    r.backend.clear_ops();
    let _ = r.reconcile(Some(&old_el), &new_el, Some(list_id), noop());
    r.drain_realizations();

    // No spurious create/destroy: this is a pure move of two continuing keys.
    assert!(
        !r.backend
            .ops
            .iter()
            .any(|op| matches!(op, Op::Destroy { .. })),
        "a swap must not destroy any continuing row, ops: {:?}",
        r.backend.ops
    );
    assert!(
        !r.backend.ops.iter().any(|op| matches!(
            op,
            Op::Create {
                kind: ControlKind::TextBlock,
                ..
            }
        )),
        "a swap must not freshly create any continuing row, ops: {:?}",
        r.backend.ops
    );

    // Final placement is correct: B now at slot 3, D now at slot 1.
    let contents_after = r.backend.row_contents_of(list_id);
    assert_eq!(contents_after[&0], id_a, "slot 0 should still hold A");
    assert_eq!(contents_after[&1], id_d, "slot 1 should now hold D's content");
    assert_eq!(contents_after[&2], id_c, "slot 2 should still hold C");
    assert_eq!(contents_after[&3], id_b, "slot 3 should now hold B's content");
    assert_eq!(contents_after[&4], id_e, "slot 4 should still hold E");

    // The crux of the fix: both old slots (1 and 3) must be cleared
    // (detached) *before* either new slot (3 and 1 respectively) is
    // attached. Otherwise attaching B into slot 3 would happen while D's
    // content is still parented there (or vice versa), which is exactly
    // the native "element already has a parent" bug this test guards
    // against.
    let clear_slot1 = r.backend.ops.iter().position(
        |op| matches!(op, Op::ClearRowContent { list_id: lid, row_idx: 1 } if *lid == list_id),
    );
    let clear_slot3 = r.backend.ops.iter().position(
        |op| matches!(op, Op::ClearRowContent { list_id: lid, row_idx: 3 } if *lid == list_id),
    );
    let mount_slot1 = r.backend.ops.iter().position(|op| {
        matches!(op, Op::MountRowContent { list_id: lid, row_idx: 1, content } if *lid == list_id && *content == id_d)
    });
    let mount_slot3 = r.backend.ops.iter().position(|op| {
        matches!(op, Op::MountRowContent { list_id: lid, row_idx: 3, content } if *lid == list_id && *content == id_b)
    });

    let clear_slot1 = clear_slot1.expect("expected slot 1 (B's old slot) to be cleared");
    let clear_slot3 = clear_slot3.expect("expected slot 3 (D's old slot) to be cleared");
    let mount_slot1 = mount_slot1.expect("expected D to be mounted into slot 1");
    let mount_slot3 = mount_slot3.expect("expected B to be mounted into slot 3");

    assert!(
        clear_slot1 < mount_slot1 && clear_slot1 < mount_slot3,
        "slot 1 must be detached before either new attach happens, ops: {:?}",
        r.backend.ops
    );
    assert!(
        clear_slot3 < mount_slot1 && clear_slot3 < mount_slot3,
        "slot 3 must be detached before either new attach happens, ops: {:?}",
        r.backend.ops
    );
}

#[test]
fn reorder_with_added_and_removed_key_mounts_and_unmounts_correctly() {
    let items = vec![("A", "row-A"), ("B", "row-B"), ("C", "row-C")];
    let (mut r, old_el, list_id) = mount_list(items);

    for i in 0..3 {
        r.backend.simulate_prepare_row(list_id, i);
    }
    r.drain_realizations();

    let contents_before = r.backend.row_contents_of(list_id);
    let id_a = contents_before[&0];
    let id_c = contents_before[&2];

    // Drop B, add D, and reorder the survivors: [A,B,C] -> [C,D,A].
    let new_el = make_list(vec![("C", "row-C"), ("D", "row-D"), ("A", "row-A")]);

    r.backend.clear_ops();
    let _ = r.reconcile(Some(&old_el), &new_el, Some(list_id), noop());
    r.drain_realizations();

    // B's content must have been destroyed exactly once.
    let destroy_count = r
        .backend
        .ops
        .iter()
        .filter(|op| matches!(op, Op::Destroy { .. }))
        .count();
    assert_eq!(
        destroy_count, 1,
        "expected exactly 1 destroy for the removed key B, ops: {:?}",
        r.backend.ops
    );

    // D is brand new, so a fresh TextBlock must have been created for it.
    let create_count = r
        .backend
        .ops
        .iter()
        .filter(|op| {
            matches!(
                op,
                Op::Create {
                    kind: ControlKind::TextBlock,
                    ..
                }
            )
        })
        .count();
    assert_eq!(
        create_count, 1,
        "expected exactly 1 fresh create for the added key D, ops: {:?}",
        r.backend.ops
    );

    // A and C survive with their original content ids, just moved.
    let contents_after = r.backend.row_contents_of(list_id);
    assert_eq!(contents_after[&0], id_c, "slot 0 should hold C's content");
    assert_eq!(contents_after[&2], id_a, "slot 2 should hold A's content");
}
