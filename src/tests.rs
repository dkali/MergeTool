use std::ffi::OsString;

use super::{
    AnchorDrag, Comparison, MergeAction, Modifiers, Side, anchor_with_preview, merge_action,
    merge_indicator, modified_side, nearest_difference_line, parse_anchor_line_number,
    parse_external_diff_args, splice_lines,
};

#[test]
fn anchor_line_number_tracks_the_drag_preview() {
    let anchor = super::diff::Anchor {
        left_line: 20,
        right_line: 40,
        left_range: 20..21,
        right_range: 40..41,
    };
    let drag = AnchorDrag {
        anchor: anchor.clone(),
        side: Side::Left,
    };

    let displayed = anchor_with_preview(&anchor, Some(&(drag, 14)));

    assert_eq!(displayed.left_line, 14);
    assert_eq!(displayed.right_line, 40);
}

#[test]
fn anchor_line_number_input_is_one_based_and_bounds_checked() {
    assert_eq!(parse_anchor_line_number("1", 10), Some(0));
    assert_eq!(parse_anchor_line_number(" 10 ", 10), Some(9));
    assert_eq!(parse_anchor_line_number("0", 10), None);
    assert_eq!(parse_anchor_line_number("11", 10), None);
    assert_eq!(parse_anchor_line_number("line", 10), None);
}

#[test]
fn replacing_lines_preserves_surrounding_text_and_crlf_endings() {
    assert_eq!(
        splice_lines("before\r\nold\r\nafter\r\n", 1..2, "new\r\n"),
        "before\r\nnew\r\nafter\r\n"
    );
}

#[test]
fn inserting_before_and_after_keeps_line_boundaries() {
    assert_eq!(
        splice_lines("first\nlast", 1..1, "middle"),
        "first\nmiddle\nlast"
    );
    assert_eq!(
        splice_lines("first\nlast", 2..2, "after"),
        "first\nlast\nafter"
    );
}

#[test]
fn empty_source_block_removes_the_destination_block() {
    assert_eq!(
        splice_lines("before\nremove\nafter\n", 1..2, ""),
        "before\nafter\n"
    );
}

#[test]
fn merge_modifiers_choose_the_requested_insertion_side() {
    assert!(matches!(
        merge_action(Modifiers::shift()),
        MergeAction::InsertBefore
    ));
    let after_modifier = if cfg!(target_os = "windows") {
        Modifiers::alt()
    } else {
        Modifiers::command()
    };
    assert!(matches!(
        merge_action(after_modifier),
        MergeAction::InsertAfter
    ));
    assert_eq!(merge_indicator(Modifiers::shift(), Side::Left), "↑←");
    assert_eq!(merge_indicator(after_modifier, Side::Right), "↓→");
    assert_eq!(merge_indicator(Modifiers::none(), Side::Right), "→");
}

#[test]
fn save_selects_the_only_dirty_pane_or_the_most_recent_dirty_pane() {
    assert_eq!(modified_side(false, false, None), None);
    assert_eq!(
        modified_side(true, false, Some(Side::Right)),
        Some(Side::Left)
    );
    assert_eq!(
        modified_side(false, true, Some(Side::Left)),
        Some(Side::Right)
    );
    assert_eq!(
        modified_side(true, true, Some(Side::Right)),
        Some(Side::Right)
    );
}

#[test]
fn difference_navigation_selects_the_nearest_strictly_adjacent_block() {
    let comparison = Comparison::new(
        "one\ntwo\nthree\nfour\nfive\n",
        "one\nchanged-two\nthree\nchanged-four\nfive\n",
    );

    assert_eq!(
        nearest_difference_line(&comparison, Side::Left, 2, false),
        Some(1)
    );
    assert_eq!(
        nearest_difference_line(&comparison, Side::Left, 2, true),
        Some(3)
    );
    assert_eq!(
        nearest_difference_line(&comparison, Side::Left, 0, false),
        None
    );
}

#[test]
fn comparison_bundle_round_trips_empty_and_unicode_text() {
    let encoded = super::bundle::encode("", "left 🐈\nright").unwrap();

    assert_eq!(
        super::bundle::decode(&encoded).unwrap(),
        (String::new(), "left 🐈\nright".to_string())
    );
}

#[test]
fn comparison_bundle_compresses_repetitive_text() {
    let left = "repeated line\n".repeat(1000);
    let right = "another repeated line\n".repeat(1000);
    let uncompressed_size = left.len() + right.len();

    let encoded = super::bundle::encode(&left, &right).unwrap();

    assert!(encoded.len() < uncompressed_size);
    assert_eq!(super::bundle::decode(&encoded).unwrap(), (left, right));
}

#[test]
fn comparison_bundle_rejects_invalid_data() {
    assert!(super::bundle::decode(b"not a bundle").is_err());
}

#[test]
fn external_diff_arguments_accept_two_paths_and_git_protocol() {
    let direct = [OsString::from("before.txt"), OsString::from("after.txt")];
    assert_eq!(
        parse_external_diff_args(&direct).unwrap(),
        Some(("before.txt".into(), "after.txt".into(),))
    );

    let git = [
        OsString::from("file.txt"),
        OsString::from("/tmp/old"),
        OsString::from("old-oid"),
        OsString::from("100644"),
        OsString::from("/tmp/new"),
        OsString::from("new-oid"),
        OsString::from("100644"),
    ];
    assert_eq!(
        parse_external_diff_args(&git).unwrap(),
        Some(("/tmp/old".into(), "/tmp/new".into()))
    );
}

#[test]
fn external_diff_arguments_reject_unrecognized_shapes() {
    assert!(parse_external_diff_args(&[OsString::from("single.txt")]).is_err());
    assert_eq!(parse_external_diff_args(&[]).unwrap(), None);
}
