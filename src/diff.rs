use std::ops::Range;

use similar::{ChangeTag, DiffTag, TextDiff};

pub const LINE_HEIGHT: f64 = 20.0;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Anchor {
    pub left_line: usize,
    pub right_line: usize,
    pub left_range: Range<usize>,
    pub right_range: Range<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlignmentOverride {
    pub left_range: Range<usize>,
    pub right_range: Range<usize>,
    pub left_line: usize,
    pub right_line: usize,
}

pub fn truncate_alignments_at(
    alignments: &mut Vec<AlignmentOverride>,
    boundary: &AlignmentOverride,
) {
    alignments.retain(|alignment| {
        (alignment.left_range == boundary.left_range
            && alignment.right_range == boundary.right_range)
            || (alignment.left_line < boundary.left_line
                && alignment.right_line < boundary.right_line)
    });
}

#[derive(Clone, Debug, Default)]
pub struct Comparison {
    identical: bool,
    pub left_changed: Vec<usize>,
    pub right_changed: Vec<usize>,
    pub left_word_changes: Vec<Range<usize>>,
    pub right_word_changes: Vec<Range<usize>>,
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
        // Treat platform-specific newline encodings as equivalent content. Keep
        // the original strings for offsets and word ranges below.
        let normalized_left = normalize_line_endings(left);
        let normalized_right = normalize_line_endings(right);
        let mut result = Self {
            identical: normalized_left == normalized_right,
            left_to_right: vec![0; left_lines],
            right_to_left: vec![0; right_lines],
            ..Self::default()
        };
        let diff = TextDiff::from_lines(&normalized_left, &normalized_right);
        let left_offsets = line_offsets(left);
        let right_offsets = line_offsets(right);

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
                        let left_line = old.start + offset;
                        let right_line = new.start + offset;
                        result.left_to_right[left_line] = right_line;
                        result.right_to_left[right_line] = left_line;
                        let left_start = line_offset(&left_offsets, left_line, left.len());
                        let left_end = line_offset(&left_offsets, left_line + 1, left.len());
                        let right_start = line_offset(&right_offsets, right_line, right.len());
                        let right_end = line_offset(&right_offsets, right_line + 1, right.len());
                        let left_line_text = trim_line_ending(&left[left_start..left_end]);
                        let right_line_text = trim_line_ending(&right[right_start..right_end]);
                        let (left_changes, right_changes) = word_change_ranges(
                            left_line_text,
                            right_line_text,
                            left_start,
                            right_start,
                        );
                        result.left_word_changes.extend(left_changes);
                        result.right_word_changes.extend(right_changes);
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

    pub fn new_with_alignment_overrides(
        left: &str,
        right: &str,
        overrides: &[AlignmentOverride],
    ) -> Self {
        let base = Self::new(left, right);
        let left_count = base.left_to_right.len();
        let right_count = base.right_to_left.len();
        let active_overrides = overrides
            .iter()
            .filter(|alignment| {
                (alignment.left_range.is_empty() && alignment.right_range.is_empty())
                    || base.anchors.iter().any(|anchor| {
                        anchor.left_range == alignment.left_range
                            && anchor.right_range == alignment.right_range
                    })
            })
            .cloned()
            .collect::<Vec<_>>();
        if active_overrides.is_empty() {
            return base;
        }

        let mut boundaries = active_overrides
            .iter()
            .map(|alignment| {
                (
                    alignment.left_line.min(left_count - 1),
                    alignment.right_line.min(right_count - 1),
                )
            })
            .collect::<Vec<_>>();
        boundaries.sort_unstable();
        let mut monotonic_boundaries = vec![(0, 0)];
        for boundary in boundaries {
            if boundary.0 > monotonic_boundaries.last().unwrap().0
                && boundary.1 > monotonic_boundaries.last().unwrap().1
            {
                monotonic_boundaries.push(boundary);
            }
        }
        if monotonic_boundaries.last().copied() != Some((left_count, right_count)) {
            monotonic_boundaries.push((left_count, right_count));
        }

        let mut result = Self {
            identical: false,
            left_to_right: vec![0; left_count],
            right_to_left: vec![0; right_count],
            ..Self::default()
        };
        let left_offsets = line_offsets(left);
        let right_offsets = line_offsets(right);
        for pair in monotonic_boundaries.windows(2) {
            let (left_start, right_start) = pair[0];
            let (left_end, right_end) = pair[1];
            append_segment(
                &mut result,
                left,
                right,
                &left_offsets,
                &right_offsets,
                left_start..left_end,
                right_start..right_end,
                left_count,
                right_count,
            );
        }

        for alignment in active_overrides {
            let left_line = alignment.left_line.min(left_count - 1);
            let right_line = alignment.right_line.min(right_count - 1);
            result
                .anchors
                .retain(|anchor| anchor.left_line != left_line && anchor.right_line != right_line);
            result.anchors.push(Anchor {
                left_line,
                right_line,
                left_range: alignment.left_range,
                right_range: alignment.right_range,
            });
        }
        result
            .anchors
            .sort_by_key(|anchor| (anchor.left_line, anchor.right_line));
        result.left_anchor_rows = result
            .anchors
            .iter()
            .map(|anchor| anchor.left_line)
            .collect();
        result.right_anchor_rows = result
            .anchors
            .iter()
            .map(|anchor| anchor.right_line)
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

fn normalize_line_endings(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

#[allow(clippy::too_many_arguments)]
fn append_segment(
    result: &mut Comparison,
    left: &str,
    right: &str,
    left_offsets: &[usize],
    right_offsets: &[usize],
    left_range: Range<usize>,
    right_range: Range<usize>,
    left_count: usize,
    right_count: usize,
) {
    let left_start = line_offset(left_offsets, left_range.start, left.len());
    let left_end = line_offset(left_offsets, left_range.end, left.len());
    let right_start = line_offset(right_offsets, right_range.start, right.len());
    let right_end = line_offset(right_offsets, right_range.end, right.len());
    let local = Comparison::new(&left[left_start..left_end], &right[right_start..right_end]);
    result.left_changed.extend(
        local
            .left_changed
            .into_iter()
            .map(|line| line + left_range.start)
            .filter(|line| *line < left_range.end),
    );
    result.right_changed.extend(
        local
            .right_changed
            .into_iter()
            .map(|line| line + right_range.start)
            .filter(|line| *line < right_range.end),
    );
    result.left_word_changes.extend(
        local
            .left_word_changes
            .into_iter()
            .map(|range| (range.start + left_start)..(range.end + left_start)),
    );
    result.right_word_changes.extend(
        local
            .right_word_changes
            .into_iter()
            .map(|range| (range.start + right_start)..(range.end + right_start)),
    );
    result
        .anchors
        .extend(local.anchors.into_iter().map(|anchor| Anchor {
            left_line: anchor.left_line + left_range.start,
            right_line: anchor.right_line + right_range.start,
            left_range: (anchor.left_range.start + left_range.start)
                ..(anchor.left_range.end + left_range.start),
            right_range: (anchor.right_range.start + right_range.start)
                ..(anchor.right_range.end + right_range.start),
        }));
    for (line, target) in local.left_to_right.into_iter().enumerate() {
        let global_line = left_range.start + line;
        if global_line < left_range.end {
            result.left_to_right[global_line] = (right_range.start + target).min(right_count - 1);
        }
    }
    for (line, target) in local.right_to_left.into_iter().enumerate() {
        let global_line = right_range.start + line;
        if global_line < right_range.end {
            result.right_to_left[global_line] = (left_range.start + target).min(left_count - 1);
        }
    }
}

fn line_offsets(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut offsets = vec![0];
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\r' => {
                index += 1;
                if bytes.get(index) == Some(&b'\n') {
                    index += 1;
                }
                offsets.push(index);
            }
            b'\n' => {
                index += 1;
                offsets.push(index);
            }
            _ => index += 1,
        }
    }
    if offsets.last().copied() != Some(text.len()) {
        offsets.push(text.len());
    }
    offsets
}

fn line_offset(offsets: &[usize], line: usize, text_len: usize) -> usize {
    offsets.get(line).copied().unwrap_or(text_len)
}

fn line_count(text: &str) -> usize {
    text.lines().count().max(1)
}

fn trim_line_ending(line: &str) -> &str {
    line.strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .or_else(|| line.strip_suffix('\r'))
        .unwrap_or(line)
}

fn word_change_ranges(
    left: &str,
    right: &str,
    left_start: usize,
    right_start: usize,
) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let mut left_ranges = Vec::new();
    let mut right_ranges = Vec::new();
    let mut left_offset = 0;
    let mut right_offset = 0;

    let diff = TextDiff::from_words(left, right);
    for op in diff.ops() {
        for change in diff.iter_changes(op) {
            let value = change.value();
            match change.tag() {
                ChangeTag::Equal => {
                    left_offset += value.len();
                    right_offset += value.len();
                }
                ChangeTag::Delete => {
                    push_trimmed_change_range(&mut left_ranges, left_start + left_offset, value);
                    left_offset += value.len();
                }
                ChangeTag::Insert => {
                    push_trimmed_change_range(&mut right_ranges, right_start + right_offset, value);
                    right_offset += value.len();
                }
            }
        }
    }

    (left_ranges, right_ranges)
}

fn push_trimmed_change_range(ranges: &mut Vec<Range<usize>>, start: usize, value: &str) {
    if value.trim().is_empty() {
        return;
    }
    let leading_whitespace = value.len() - value.trim_start().len();
    let end = value.trim_end().len();
    push_change_range(ranges, (start + leading_whitespace)..(start + end));
}

fn push_change_range(ranges: &mut Vec<Range<usize>>, range: Range<usize>) {
    if range.is_empty() {
        return;
    }
    if let Some(previous) = ranges.last_mut()
        && previous.end == range.start
    {
        previous.end = range.end;
    } else {
        ranges.push(range);
    }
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
#[path = "diff_tests.rs"]
mod tests;
