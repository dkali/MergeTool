use std::ops::Range;

use similar::{DiffTag, TextDiff};

pub const LINE_HEIGHT: f64 = 20.0;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Anchor {
    pub left_line: usize,
    pub right_line: usize,
    pub left_range: Range<usize>,
    pub right_range: Range<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct Comparison {
    identical: bool,
    pub left_changed: Vec<usize>,
    pub right_changed: Vec<usize>,
    pub anchors: Vec<Anchor>,
    pub left_anchor_rows: Vec<usize>,
    pub right_anchor_rows: Vec<usize>,
    left_to_right: Vec<usize>,
    right_to_left: Vec<usize>,
}

impl Comparison {
    pub fn new(left: &str, right: &str) -> Self {
        let left_lines = line_count(left);
        let right_lines = line_count(right);
        let mut result = Self {
            identical: left == right,
            left_to_right: vec![0; left_lines],
            right_to_left: vec![0; right_lines],
            ..Self::default()
        };
        let diff = TextDiff::from_lines(left, right);

        for op in diff.ops() {
            let old = op.old_range();
            let new = op.new_range();
            match op.tag() {
                DiffTag::Equal => {
                    for (left_line, right_line) in (old.start..old.end).zip(new.start..new.end) {
                        result.left_to_right[left_line] = right_line;
                        result.right_to_left[right_line] = left_line;
                    }
                }
                DiffTag::Delete => {
                    result.left_changed.extend(old.clone());
                    let right_anchor = new.start.min(right_lines.saturating_sub(1));
                    for left_line in old.clone() {
                        result.left_to_right[left_line] = right_anchor;
                    }
                    if !old.is_empty() {
                        result.anchors.push(Anchor {
                            left_line: old.start,
                            right_line: new.start,
                            left_range: old.clone(),
                            right_range: new.clone(),
                        });
                    }
                }
                DiffTag::Insert => {
                    result.right_changed.extend(new.clone());
                    let left_anchor = old.start.min(left_lines.saturating_sub(1));
                    for right_line in new.clone() {
                        result.right_to_left[right_line] = left_anchor;
                    }
                    if !new.is_empty() {
                        result.anchors.push(Anchor {
                            left_line: old.start,
                            right_line: new.start,
                            left_range: old.clone(),
                            right_range: new.clone(),
                        });
                    }
                }
                DiffTag::Replace => {
                    result.left_changed.extend(old.clone());
                    result.right_changed.extend(new.clone());
                    let common = old.len().min(new.len());
                    for offset in 0..common {
                        result.left_to_right[old.start + offset] = new.start + offset;
                        result.right_to_left[new.start + offset] = old.start + offset;
                    }
                    let last_left = old.start + common.saturating_sub(1);
                    let last_right = new.start + common.saturating_sub(1);
                    for left_line in old.start + common..old.end {
                        result.left_to_right[left_line] = last_right;
                    }
                    for right_line in new.start + common..new.end {
                        result.right_to_left[right_line] = last_left;
                    }
                    result.anchors.push(Anchor {
                        left_line: old.start,
                        right_line: new.start,
                        left_range: old.clone(),
                        right_range: new.clone(),
                    });
                }
            }
        }

        fill_unmapped(&mut result.left_to_right);
        fill_unmapped(&mut result.right_to_left);
        result.left_anchor_rows = result
            .anchors
            .iter()
            .map(|anchor| anchor.left_line.min(left_lines.saturating_sub(1)))
            .collect();
        result.right_anchor_rows = result
            .anchors
            .iter()
            .map(|anchor| anchor.right_line.min(right_lines.saturating_sub(1)))
            .collect();
        result
    }

    pub fn left_buffer_line_target(&self, source_line: usize) -> usize {
        if self.identical {
            source_line
        } else {
            mapped_line(source_line, &self.left_to_right)
        }
    }

    pub fn right_buffer_line_target(&self, source_line: usize) -> usize {
        if self.identical {
            source_line
        } else {
            mapped_line(source_line, &self.right_to_left)
        }
    }
}

fn line_count(text: &str) -> usize {
    text.lines().count().max(1)
}

fn fill_unmapped(mapping: &mut [usize]) {
    let mut previous = 0;
    for line in mapping {
        if *line == 0 {
            *line = previous;
        } else {
            previous = *line;
        }
    }
}

fn mapped_line(source_line: usize, mapping: &[usize]) -> usize {
    let Some(last_mapped_line) = mapping.last().copied() else {
        return source_line;
    };
    if source_line < mapping.len() {
        mapping[source_line]
    } else {
        last_mapped_line.saturating_add(source_line - (mapping.len() - 1))
    }
}

#[cfg(test)]
mod tests {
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
}
