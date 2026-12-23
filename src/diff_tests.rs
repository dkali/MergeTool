use super::*;

#[test]
fn identifies_insertions_and_deletions_on_the_correct_sides() {
    let comparison = Comparison::new("one\ntwo\nfour\n", "zero\none\ntwo\nthree\nfour\n");

    assert_eq!(comparison.left_changed, Vec::<usize>::new());
    assert_eq!(comparison.right_changed, vec![0, 3]);
    assert!(comparison.anchors.contains(&Anchor {
        left_line: 0,
        right_line: 0,
        left_range: 0..0,
        right_range: 0..1
    }));
    assert!(comparison.anchors.contains(&Anchor {
        left_line: 2,
        right_line: 3,
        left_range: 2..2,
        right_range: 3..4
    }));
}

#[test]
fn maps_buffer_lines_through_insertions_in_both_directions() {
    let comparison = Comparison::new("a\nb\nc\n", "x\na\nb\nc\n");

    assert_eq!(comparison.left_buffer_line_target(0), 1);
    assert_eq!(comparison.right_buffer_line_target(0), 0);
    assert_eq!(comparison.right_buffer_line_target(1), 0);
}

#[test]
fn maps_a_middle_buffer_line_after_an_earlier_insertion() {
    let left = (0..100)
        .map(|line| format!("line {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut right_lines = left.lines().map(str::to_owned).collect::<Vec<_>>();
    right_lines.insert(20, "inserted".to_string());
    let right = right_lines.join("\n");
    let comparison = Comparison::new(&left, &right);
    assert_eq!(comparison.left_buffer_line_target(57), 58);
    assert_eq!(comparison.right_buffer_line_target(58), 57);
}

#[test]
fn preserves_identical_scroll_offsets_past_the_last_line() {
    let text = (0..52)
        .map(|line| format!("line {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let comparison = Comparison::new(&text, &text);
    assert_eq!(comparison.left_buffer_line_target(35), 35);
    assert_eq!(comparison.right_buffer_line_target(35), 35);
}

#[test]
fn maps_the_end_position_after_an_inserted_line_near_eof() {
    let left = (0..53)
        .map(|line| format!("line {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut right_lines = left.lines().map(str::to_owned).collect::<Vec<_>>();
    right_lines.insert(46, "inserted".to_string());
    let right = right_lines.join("\n");
    let comparison = Comparison::new(&left, &right);
    assert_eq!(comparison.left_buffer_line_target(52), 53);
}

#[test]
fn jumps_after_the_last_shared_line_for_a_large_insertion() {
    let left_lines = (0..60)
        .map(|line| format!("line {line}"))
        .collect::<Vec<_>>();
    let left = left_lines.join("\n");
    let mut right_lines = left_lines;
    right_lines.splice(24..24, (0..35).map(|line| format!("inserted {line}")));
    let right = right_lines.join("\n");
    let comparison = Comparison::new(&left, &right);
    assert_eq!(comparison.left_buffer_line_target(23), 23);
    assert_eq!(comparison.left_buffer_line_target(24), 59);
}

#[test]
fn preserves_scroll_distance_past_eof_after_an_insertion() {
    let left = (0..53)
        .map(|line| format!("line {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut right_lines = left.lines().map(str::to_owned).collect::<Vec<_>>();
    right_lines.insert(46, "inserted".to_string());
    let right = right_lines.join("\n");
    let comparison = Comparison::new(&left, &right);
    assert_eq!(comparison.left_buffer_line_target(65), 66);
    assert_eq!(comparison.right_buffer_line_target(66), 65);
}

#[test]
fn unchanged_text_has_no_change_ranges() {
    let comparison = Comparison::new("same\ntext\n", "same\ntext\n");

    assert!(comparison.left_changed.is_empty());
    assert!(comparison.right_changed.is_empty());
    assert!(comparison.anchors.is_empty());
}

#[test]
fn highlights_replaced_lines_on_both_sides() {
    let comparison = Comparison::new("before\nold\nafter\n", "before\nnew\nafter\n");

    assert_eq!(comparison.left_changed, vec![1]);
    assert_eq!(comparison.right_changed, vec![1]);
    assert_eq!(
        comparison.anchors,
        vec![Anchor {
            left_line: 1,
            right_line: 1,
            left_range: 1..2,
            right_range: 1..2
        }]
    );
}

#[test]
fn highlights_only_the_added_word_within_a_replaced_line() {
    let comparison = Comparison::new("there is a word here\n", "there is a new word here\n");

    assert!(comparison.left_word_changes.is_empty());
    assert_eq!(comparison.right_word_changes, vec![11..14]);
}

#[test]
fn highlights_only_the_deleted_word_within_a_replaced_line() {
    let comparison = Comparison::new("there is a new word here\n", "there is a word here\n");

    assert_eq!(comparison.left_word_changes, vec![11..14]);
    assert!(comparison.right_word_changes.is_empty());
}

#[test]
fn highlights_replaced_words_on_both_sides() {
    let comparison = Comparison::new("keep the old value\n", "keep the new value\n");

    assert_eq!(comparison.left_word_changes, vec![9..12]);
    assert_eq!(comparison.right_word_changes, vec![9..12]);
}

#[test]
fn word_highlight_ranges_use_utf8_byte_offsets() {
    let comparison = Comparison::new("keep 猫\n", "keep 犬\n");

    assert_eq!(comparison.left_word_changes, vec![5..8]);
    assert_eq!(comparison.right_word_changes, vec![5..8]);
}

#[test]
fn manual_anchor_alignment_maps_lines_below_the_moved_endpoint() {
    let left = (0..50)
        .map(|line| format!("line {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut right_lines = left.lines().map(str::to_owned).collect::<Vec<_>>();
    right_lines[30] = "changed line 30".to_string();
    let right = right_lines.join("\n");
    let alignment = AlignmentOverride {
        left_range: 30..31,
        right_range: 30..31,
        left_line: 15,
        right_line: 30,
    };
    let comparison = Comparison::new_with_alignment_overrides(&left, &right, &[alignment]);

    assert_eq!(comparison.left_buffer_line_target(15), 30);
    assert_eq!(comparison.left_buffer_line_target(30), 30);
    assert_eq!(comparison.right_buffer_line_target(30), 15);
    assert_eq!(comparison.anchors[0].left_line, 15);
    assert_eq!(comparison.anchors[0].right_line, 30);
}

#[test]
fn standalone_alignment_override_adds_an_anchor_at_the_selected_lines() {
    let text = (0..20)
        .map(|line| format!("line {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let alignment = AlignmentOverride {
        left_range: 5..5,
        right_range: 10..10,
        left_line: 5,
        right_line: 10,
    };
    let comparison = Comparison::new_with_alignment_overrides(&text, &text, &[alignment]);

    assert!(
        comparison
            .anchors
            .iter()
            .any(|anchor| anchor.left_line == 5 && anchor.right_line == 10)
    );
    assert_eq!(comparison.left_buffer_line_target(5), 10);
}

#[test]
fn manual_anchor_replaces_a_link_at_the_same_left_line_and_rechecks_following_text() {
    let left_lines = (0..80)
        .map(|line| format!("line {line}"))
        .collect::<Vec<_>>();
    let left = left_lines.join("\n");
    let mut right_lines = left_lines.clone();
    let moved_block = right_lines.drain(20..40).collect::<Vec<_>>();
    right_lines.splice(40..40, moved_block);
    let right = right_lines.join("\n");

    let insertion = Comparison::new(&left, &right)
        .anchors
        .into_iter()
        .find(|anchor| anchor.left_range.is_empty() && !anchor.right_range.is_empty())
        .expect("moved block should create an insertion anchor");
    let alignment = AlignmentOverride {
        left_range: insertion.left_range,
        right_range: insertion.right_range,
        left_line: 20,
        right_line: 40,
    };
    let comparison = Comparison::new_with_alignment_overrides(&left, &right, &[alignment]);

    assert!(
        comparison
            .anchors
            .iter()
            .any(|anchor| anchor.left_line == 20 && anchor.right_line == 40)
    );
    assert!(
        !comparison
            .anchors
            .iter()
            .any(|anchor| anchor.left_line == 20 && anchor.right_line == 20)
    );
    assert!(!(20..40).any(|line| comparison.left_changed.contains(&line)));
    assert!(!(40..60).any(|line| comparison.right_changed.contains(&line)));
    assert_eq!(comparison.left_buffer_line_target(20), 40);
    assert_eq!(comparison.left_buffer_line_target(39), 59);
}

#[test]
fn moving_an_alignment_discards_later_manual_links() {
    let earlier = AlignmentOverride {
        left_range: 1..1,
        right_range: 1..2,
        left_line: 10,
        right_line: 15,
    };
    let moved = AlignmentOverride {
        left_range: 20..20,
        right_range: 20..21,
        left_line: 20,
        right_line: 40,
    };
    let later = AlignmentOverride {
        left_range: 30..30,
        right_range: 30..31,
        left_line: 30,
        right_line: 50,
    };
    let crossing = AlignmentOverride {
        left_range: 15..15,
        right_range: 45..46,
        left_line: 15,
        right_line: 45,
    };
    let mut alignments = vec![earlier.clone(), moved.clone(), later, crossing];

    truncate_alignments_at(&mut alignments, &moved);

    assert_eq!(alignments, vec![earlier, moved]);
}

#[test]
fn anchors_deleted_lines_at_the_matching_insertion_point() {
    let comparison = Comparison::new("one\ntwo\nthree\n", "one\nthree\n");

    assert_eq!(comparison.left_changed, vec![1]);
    assert!(comparison.right_changed.is_empty());
    assert_eq!(
        comparison.anchors,
        vec![Anchor {
            left_line: 1,
            right_line: 1,
            left_range: 1..2,
            right_range: 1..1
        }]
    );
}
