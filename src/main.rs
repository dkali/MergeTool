mod bundle;
mod diff;

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs,
    ops::{Deref, DerefMut, Range},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use diff::{AlignmentOverride, Comparison, LINE_HEIGHT, truncate_alignments_at};
use gpui_kit::{
    assets::IconName,
    base::input::{TextDecoration, TextDecorationCollection},
    component::button::{Button, ButtonVariants},
    component::input::{
        Editor, EditorState, Enter, Input, InputEvent, InputState, LineDecoration,
        LineDecorationCollection, LineDecorationProvider,
    },
    component::menu::ContextMenuExt,
    prelude::*,
    *,
};

actions!(anchor_map_menu, [AddAnchorLink, RemoveAnchorLinks]);

const PANE_HEADER_HEIGHT: f32 = 49.0;
const SHOW_DEBUG_FOOTER: bool = false;

fn line_height(state: &EditorState) -> f64 {
    state
        .line_height()
        .map(f32::from)
        .unwrap_or(LINE_HEIGHT as f32) as f64
}

fn editor_viewport_height(state: &EditorState) -> f64 {
    f64::from(f32::from(state.input_bounds().size.height))
}

fn center_display_row(state: &EditorState, scroll_y: f64) -> f64 {
    (-scroll_y + editor_viewport_height(state) / 2.0).max(0.0) / line_height(state)
}

fn center_buffer_line_at(state: &EditorState, scroll_y: f64) -> usize {
    let display_map = state.display_map();
    let display_row_count = display_map.display_row_count();
    if display_row_count == 0 {
        return 1;
    }
    display_map.display_row_to_buffer_line(
        (center_display_row(state, scroll_y).floor() as usize).min(display_row_count - 1),
    ) + 1
}

fn buffer_line_at_screen_y(state: &EditorState, screen_y: Pixels) -> usize {
    let display_map = state.display_map();
    let row_count = display_map.display_row_count();
    if row_count == 0 {
        return 0;
    }
    let viewport_y = f64::from(f32::from(screen_y - state.input_bounds().origin.y));
    let display_row = ((viewport_y - state.scroll_y_f64()) / line_height(state))
        .floor()
        .max(0.0) as usize;
    display_map.display_row_to_buffer_line(display_row.min(row_count - 1))
}

fn scroll_y_to_center_buffer_line(state: &EditorState, buffer_line: usize) -> f64 {
    let display_row = state.display_map().buffer_line_to_display_row(buffer_line) as f64;
    -((display_row + 0.5) * line_height(state) - editor_viewport_height(state) / 2.0)
}

fn buffer_line_center_y(state: &EditorState, buffer_line: usize, scroll_y: f64) -> f64 {
    let display_row = state.display_map().buffer_line_to_display_row(buffer_line);
    display_row as f64 * line_height(state) + scroll_y + line_height(state) / 2.0
}

fn anchor_endpoint_center_y(
    state: &EditorState,
    range: &Range<usize>,
    anchor_line: usize,
    scroll_y: f64,
) -> f64 {
    // A manually aligned endpoint (or its drag preview) is an intentional
    // single-line target. Otherwise, center the connector on the whole block.
    if anchor_line != range.start {
        return buffer_line_center_y(state, anchor_line, scroll_y);
    }

    if range.is_empty() {
        let line_height = line_height(state);
        let display_map = state.display_map();
        if let Some(next_rows) = display_map.buffer_line_to_display_row_range(range.start) {
            return next_rows.start as f64 * line_height + scroll_y;
        }

        let last_display_row = display_map.display_row_count().saturating_sub(1);
        return (last_display_row + 1) as f64 * line_height + scroll_y;
    }

    let display_map = state.display_map();
    let first_row = display_map
        .buffer_line_to_display_row_range(range.start)
        .map(|rows| rows.start)
        .unwrap_or_else(|| display_map.buffer_line_to_display_row(range.start));
    let last_row = display_map
        .buffer_line_to_display_row_range(range.end - 1)
        .map(|rows| rows.end.saturating_sub(1))
        .unwrap_or_else(|| display_map.buffer_line_to_display_row(range.end - 1));
    (first_row + last_row) as f64 / 2.0 * line_height(state) + scroll_y + line_height(state) / 2.0
}

fn mapped_scroll_y(
    comparison: &Comparison,
    side: Side,
    source: &EditorState,
    target: &EditorState,
    source_y: f64,
) -> f64 {
    let source_map = source.display_map();
    let target_map = target.display_map();
    let source_row = center_display_row(source, source_y);
    let source_row_count = source_map.display_row_count();
    let target_row_count = target_map.display_row_count();
    if source_row_count == 0 || target_row_count == 0 {
        return source_y;
    }

    let target_row = if source_row >= source_row_count as f64 {
        target_row_count as f64 + source_row - source_row_count as f64
    } else {
        let buffer_line = source_map.display_row_to_buffer_line(source_row.floor() as usize);
        let line_progress = source_map
            .buffer_line_to_display_row_range(buffer_line)
            .map(|range| {
                ((source_row - range.start as f64) / (range.end - range.start) as f64)
                    .clamp(0.0, 1.0)
            })
            .unwrap_or(0.0);
        let target_line = match side {
            Side::Left => comparison.left_buffer_line_target(buffer_line),
            Side::Right => comparison.right_buffer_line_target(buffer_line),
        };
        match target_map.buffer_line_to_display_row_range(target_line) {
            Some(range) => range.start as f64 + line_progress * (range.end - range.start) as f64,
            None => target_map.buffer_line_to_display_row(target_line) as f64,
        }
    };

    -(target_row * line_height(target) - editor_viewport_height(target) / 2.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MergeAction {
    Replace,
    InsertBefore,
    InsertAfter,
}

#[derive(Clone, Debug)]
struct AnchorDrag {
    anchor: diff::Anchor,
    side: Side,
}

fn anchor_with_preview(
    anchor: &diff::Anchor,
    preview: Option<&(AnchorDrag, usize)>,
) -> diff::Anchor {
    let mut displayed = anchor.clone();
    if let Some((drag, line)) = preview
        && drag.anchor.left_range == anchor.left_range
        && drag.anchor.right_range == anchor.right_range
    {
        match drag.side {
            Side::Left => displayed.left_line = *line,
            Side::Right => displayed.right_line = *line,
        }
    }
    displayed
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct AnchorKey {
    left_start: usize,
    left_end: usize,
    right_start: usize,
    right_end: usize,
}

impl From<&diff::Anchor> for AnchorKey {
    fn from(anchor: &diff::Anchor) -> Self {
        Self {
            left_start: anchor.left_range.start,
            left_end: anchor.left_range.end,
            right_start: anchor.right_range.start,
            right_end: anchor.right_range.end,
        }
    }
}

#[derive(Clone)]
struct AnchorLineInputs {
    left: Entity<InputState>,
    right: Entity<InputState>,
    left_line: usize,
    right_line: usize,
}

struct AnchorDragPreview {
    side: Side,
}

impl Render for AnchorDragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(0x3b3020))
            .text_color(rgb(0xffc66d))
            .child(match self.side {
                Side::Left => "←",
                Side::Right => "→",
            })
    }
}

fn modified_side(
    left_dirty: bool,
    right_dirty: bool,
    last_modified_side: Option<Side>,
) -> Option<Side> {
    match (left_dirty, right_dirty) {
        (false, false) => None,
        (true, false) => Some(Side::Left),
        (false, true) => Some(Side::Right),
        (true, true) => Some(last_modified_side.unwrap_or(Side::Left)),
    }
}

#[derive(Clone)]
struct GitDiffStartup {
    left_path: PathBuf,
    right_path: PathBuf,
    left_text: String,
    right_text: String,
}

fn parse_external_diff_args(args: &[OsString]) -> Result<Option<(PathBuf, PathBuf)>, String> {
    match args {
        [] => Ok(None),
        [left, right] => Ok(Some((PathBuf::from(left), PathBuf::from(right)))),
        [_, left, _, _, right, _, _] => Ok(Some((PathBuf::from(left), PathBuf::from(right)))),
        _ => Err(format!(
            "expected two file paths or Git's seven-argument external-diff format, got {} arguments",
            args.len()
        )),
    }
}

fn read_external_diff_file(path: &Path) -> std::io::Result<String> {
    if path == Path::new("/dev/null") || path == Path::new("NUL") {
        return Ok(String::new());
    }
    fs::read_to_string(path)
}

fn load_external_diff(paths: (PathBuf, PathBuf)) -> Result<GitDiffStartup, String> {
    let (left_path, right_path) = paths;
    let left_text = read_external_diff_file(&left_path)
        .map_err(|error| format!("Could not read {}: {error}", left_path.display()))?;
    let right_text = read_external_diff_file(&right_path)
        .map_err(|error| format!("Could not read {}: {error}", right_path.display()))?;
    Ok(GitDiffStartup {
        left_path,
        right_path,
        left_text,
        right_text,
    })
}

fn parse_anchor_line_number(value: &str, line_count: usize) -> Option<usize> {
    let line = value.trim().parse::<usize>().ok()?;
    if (1..=line_count).contains(&line) {
        Some(line - 1)
    } else {
        None
    }
}

fn mark_tab_clean(tab: &mut ComparisonTab, side: Side) {
    match side {
        Side::Left => tab.left_dirty = false,
        Side::Right => tab.right_dirty = false,
    }
    if tab.last_modified_side == Some(side) {
        tab.last_modified_side = if tab.left_dirty {
            Some(Side::Left)
        } else if tab.right_dirty {
            Some(Side::Right)
        } else {
            None
        };
    }
}

fn merge_action(modifiers: Modifiers) -> MergeAction {
    if modifiers.shift {
        MergeAction::InsertBefore
    } else if (cfg!(target_os = "windows") && modifiers.alt)
        || (!cfg!(target_os = "windows") && modifiers.platform)
    {
        MergeAction::InsertAfter
    } else {
        MergeAction::Replace
    }
}

fn nearest_difference_line(
    comparison: &Comparison,
    side: Side,
    center_line: usize,
    forward: bool,
) -> Option<usize> {
    comparison
        .anchors
        .iter()
        .map(|anchor| match side {
            Side::Left => anchor.left_line,
            Side::Right => anchor.right_line,
        })
        .filter(|line| {
            if forward {
                *line > center_line
            } else {
                *line < center_line
            }
        })
        .reduce(|nearest, line| {
            if forward {
                nearest.min(line)
            } else {
                nearest.max(line)
            }
        })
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

fn line_slice(text: &str, range: Range<usize>) -> &str {
    let offsets = line_offsets(text);
    let start = offsets.get(range.start).copied().unwrap_or(text.len());
    let end = offsets.get(range.end).copied().unwrap_or(text.len());
    &text[start.min(end)..end]
}

fn line_ending(text: &str) -> Option<&'static str> {
    if text.contains("\r\n") {
        Some("\r\n")
    } else if text.contains('\n') {
        Some("\n")
    } else if text.contains('\r') {
        Some("\r")
    } else {
        None
    }
}

fn starts_with_line_ending(text: &str) -> bool {
    text.starts_with('\n') || text.starts_with('\r')
}

fn ends_with_line_ending(text: &str) -> bool {
    text.ends_with('\n') || text.ends_with('\r')
}

fn splice_lines(text: &str, range: Range<usize>, replacement: &str) -> String {
    let offsets = line_offsets(text);
    let start = offsets.get(range.start).copied().unwrap_or(text.len());
    let end = offsets.get(range.end).copied().unwrap_or(text.len());
    let prefix = &text[..start.min(end)];
    let suffix = &text[end.max(start)..];
    let separator = line_ending(text)
        .or_else(|| line_ending(replacement))
        .unwrap_or("\n");
    let mut replacement = replacement.to_string();
    if !prefix.is_empty()
        && !replacement.is_empty()
        && !ends_with_line_ending(prefix)
        && !starts_with_line_ending(&replacement)
    {
        replacement.insert_str(0, separator);
    }
    if !replacement.is_empty()
        && !suffix.is_empty()
        && !ends_with_line_ending(&replacement)
        && !starts_with_line_ending(suffix)
    {
        replacement.push_str(separator);
    }
    format!("{prefix}{replacement}{suffix}")
}

struct ChangedRows {
    rows: Rc<RefCell<Vec<usize>>>,
    anchor_rows: Rc<RefCell<Vec<usize>>>,
    icon: &'static str,
    color: Hsla,
    changed_icon_color: Hsla,
    anchor_color: Hsla,
}

impl LineDecorationProvider for ChangedRows {
    fn line_decorations(&self, rows: std::ops::Range<usize>, _: &App) -> Vec<LineDecoration> {
        let changed = self.rows.borrow();
        let anchors = self.anchor_rows.borrow();
        rows.filter_map(|row| {
            let is_changed = changed.binary_search(&row).is_ok();
            let is_anchor = anchors.binary_search(&row).is_ok();
            if !is_changed && !is_anchor {
                return None;
            }
            let mut decoration = LineDecoration::new(row);
            if is_changed {
                decoration = decoration
                    .with_background(self.color)
                    .with_gutter_icon(self.icon, self.changed_icon_color);
            }
            if is_anchor && !is_changed {
                decoration = decoration.with_gutter_icon(self.icon, self.anchor_color);
            }
            Some(decoration)
        })
        .collect()
    }

    fn has_gutter_icons(&self) -> bool {
        true
    }
}

struct ComparisonTab {
    id: usize,
    left: Entity<EditorState>,
    right: Entity<EditorState>,
    left_path_input: Entity<InputState>,
    right_path_input: Entity<InputState>,
    left_path: Option<PathBuf>,
    right_path: Option<PathBuf>,
    bundle_path: Option<PathBuf>,
    name: Option<String>,
    left_dirty: bool,
    right_dirty: bool,
    last_modified_side: Option<Side>,
    left_rows: Rc<RefCell<Vec<usize>>>,
    right_rows: Rc<RefCell<Vec<usize>>>,
    left_anchor_rows: Rc<RefCell<Vec<usize>>>,
    right_anchor_rows: Rc<RefCell<Vec<usize>>>,
    left_decorations: LineDecorationCollection,
    right_decorations: LineDecorationCollection,
    left_word_decorations: TextDecorationCollection,
    right_word_decorations: TextDecorationCollection,
    comparison: Comparison,
    comparison_revision: u64,
    alignment_overrides: Vec<AlignmentOverride>,
    anchor_line_inputs: HashMap<AnchorKey, AnchorLineInputs>,
    context_anchor_lines: Option<(usize, usize)>,
    drag_preview: Option<(AnchorDrag, usize)>,
    drag_preview_revision: u64,
    error: Option<String>,
    last_left_scroll: f64,
    last_right_scroll: f64,
    left_anchor_scroll_y: f64,
    right_anchor_scroll_y: f64,
    last_scrolled_side: Option<Side>,
    pending_left_scroll: bool,
    pending_right_scroll: bool,
}

fn comparison_tab_is_empty(tab: &ComparisonTab, cx: &App) -> bool {
    tab.left.read(cx).value().is_empty()
        && tab.right.read(cx).value().is_empty()
        && tab.left_path_input.read(cx).value().is_empty()
        && tab.right_path_input.read(cx).value().is_empty()
        && tab.left_path.is_none()
        && tab.right_path.is_none()
        && tab.bundle_path.is_none()
        && !tab.left_dirty
        && !tab.right_dirty
        && tab.alignment_overrides.is_empty()
        && tab.anchor_line_inputs.is_empty()
        && tab.context_anchor_lines.is_none()
        && tab.drag_preview.is_none()
}

fn bundle_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Comparison".to_string())
}

struct CompareApp {
    tabs: Vec<ComparisonTab>,
    active_tab: usize,
    active_modifiers: Modifiers,
    next_tab_id: usize,
    scroll_beyond_last_line_rows: usize,
    _subscriptions: Vec<Subscription>,
}

impl Deref for CompareApp {
    type Target = ComparisonTab;

    fn deref(&self) -> &Self::Target {
        &self.tabs[self.active_tab]
    }
}

impl DerefMut for CompareApp {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.tabs[self.active_tab]
    }
}

impl CompareApp {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        external_diff: Option<GitDiffStartup>,
    ) -> Self {
        let scroll_beyond_last_line_rows = (f64::from(f32::from(window.bounds().size.height))
            / (2.0 * LINE_HEIGHT))
            .ceil() as usize;
        let tab = Self::new_tab(0, window, cx, scroll_beyond_last_line_rows);
        if let Some(external_diff) = external_diff {
            tab.left.update(cx, |state, cx| {
                state.set_value(external_diff.left_text, window, cx)
            });
            tab.right.update(cx, |state, cx| {
                state.set_value(external_diff.right_text, window, cx)
            });
            tab.left_path_input.update(cx, |state, cx| {
                state.set_value(external_diff.left_path.display().to_string(), window, cx)
            });
            tab.right_path_input.update(cx, |state, cx| {
                state.set_value(external_diff.right_path.display().to_string(), window, cx)
            });
        }
        let mut app = Self {
            tabs: vec![tab],
            active_tab: 0,
            active_modifiers: Modifiers::none(),
            next_tab_id: 1,
            scroll_beyond_last_line_rows,
            _subscriptions: Vec::new(),
        };
        app.recompute(cx);
        app.bind_active_tab(cx);
        app
    }

    fn new_tab(
        id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
        scroll_beyond_last_line_rows: usize,
    ) -> ComparisonTab {
        let left = cx.new(|cx| {
            EditorState::new(window, cx)
                .line_number(true)
                .scroll_beyond_last_line(Some(scroll_beyond_last_line_rows))
                .placeholder("Paste or type the original text here...")
        });
        let right = cx.new(|cx| {
            EditorState::new(window, cx)
                .line_number(true)
                .scroll_beyond_last_line(Some(scroll_beyond_last_line_rows))
                .placeholder("Paste or type the comparison text here...")
        });
        let left_path_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Path to original file · Enter"));
        let right_path_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Path to comparison file · Enter"));

        let left_rows = Rc::new(RefCell::new(Vec::new()));
        let right_rows = Rc::new(RefCell::new(Vec::new()));
        let left_anchor_rows = Rc::new(RefCell::new(Vec::new()));
        let right_anchor_rows = Rc::new(RefCell::new(Vec::new()));
        let left_decorations = left.update(cx, |state, cx| {
            state.create_line_decorations_collection(
                Rc::new(ChangedRows {
                    rows: left_rows.clone(),
                    anchor_rows: left_anchor_rows.clone(),
                    icon: "icons/arrow-right.svg",
                    color: hsla(0.01, 0.72, 0.45, 0.23),
                    changed_icon_color: hsla(0.01, 0.72, 0.68, 1.0),
                    anchor_color: hsla(0.58, 0.70, 0.62, 1.0),
                }),
                cx,
            )
        });
        let right_decorations = right.update(cx, |state, cx| {
            state.create_line_decorations_collection(
                Rc::new(ChangedRows {
                    rows: right_rows.clone(),
                    anchor_rows: right_anchor_rows.clone(),
                    icon: "icons/arrow-left.svg",
                    color: hsla(0.37, 0.62, 0.40, 0.23),
                    changed_icon_color: hsla(0.37, 0.62, 0.58, 1.0),
                    anchor_color: hsla(0.58, 0.70, 0.62, 1.0),
                }),
                cx,
            )
        });
        let left_word_decorations = left.update(cx, |state, cx| {
            state.create_decorations_collection(Vec::new(), cx)
        });
        let right_word_decorations = right.update(cx, |state, cx| {
            state.create_decorations_collection(Vec::new(), cx)
        });

        ComparisonTab {
            id,
            left,
            right,
            left_path_input,
            right_path_input,
            left_path: None,
            right_path: None,
            bundle_path: None,
            name: None,
            left_dirty: false,
            right_dirty: false,
            last_modified_side: None,
            left_rows,
            right_rows,
            left_anchor_rows,
            right_anchor_rows,
            left_decorations,
            right_decorations,
            left_word_decorations,
            right_word_decorations,
            comparison: Comparison::default(),
            comparison_revision: 0,
            alignment_overrides: Vec::new(),
            anchor_line_inputs: HashMap::new(),
            context_anchor_lines: None,
            drag_preview: None,
            drag_preview_revision: 0,
            error: None,
            last_left_scroll: 0.0,
            last_right_scroll: 0.0,
            left_anchor_scroll_y: 0.0,
            right_anchor_scroll_y: 0.0,
            last_scrolled_side: None,
            pending_left_scroll: false,
            pending_right_scroll: false,
        }
    }

    fn bind_active_tab(&mut self, cx: &mut Context<Self>) {
        let tab_id = self.active_tab_id();
        let left = self.left.clone();
        let right = self.right.clone();
        let left_events = cx.subscribe(&left, move |this, _, event, cx| {
            if this.active_tab_id() == tab_id && matches!(event, InputEvent::Change) {
                this.mark_dirty(Side::Left);
                cx.notify();
                this.recompute(cx);
            }
        });
        let right_events = cx.subscribe(&right, move |this, _, event, cx| {
            if this.active_tab_id() == tab_id && matches!(event, InputEvent::Change) {
                this.mark_dirty(Side::Right);
                cx.notify();
                this.recompute(cx);
            }
        });
        let compare_app = cx.entity();
        let left_scroll = cx.observe(&left, {
            let compare_app = compare_app.clone();
            move |this, editor, cx| {
                if this.active_tab_id() != tab_id {
                    return;
                }
                this.observe_anchor_scroll(Side::Left, editor.read(cx).scroll_y_f64());
                cx.notify();
                let compare_app = compare_app.clone();
                cx.defer(move |app| {
                    compare_app.update(app, |this, cx| {
                        if this.active_tab_id() == tab_id {
                            this.handle_editor_scroll_change(Side::Left, editor, cx);
                        }
                    });
                });
            }
        });
        let right_scroll = cx.observe(&right, {
            let compare_app = compare_app.clone();
            move |this, editor, cx| {
                if this.active_tab_id() != tab_id {
                    return;
                }
                this.observe_anchor_scroll(Side::Right, editor.read(cx).scroll_y_f64());
                cx.notify();
                let compare_app = compare_app.clone();
                cx.defer(move |app| {
                    compare_app.update(app, |this, cx| {
                        if this.active_tab_id() == tab_id {
                            this.handle_editor_scroll_change(Side::Right, editor, cx);
                        }
                    });
                });
            }
        });
        self._subscriptions = vec![left_events, right_events, left_scroll, right_scroll];
    }

    fn activate_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.tabs.len() || index == self.active_tab {
            return;
        }
        self._subscriptions.clear();
        self.active_tab = index;
        self.recompute(cx);
        self.bind_active_tab(cx);
        cx.notify();
    }

    fn active_tab_id(&self) -> usize {
        self.tabs[self.active_tab].id
    }

    fn new_comparison(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;
        let tab = Self::new_tab(tab_id, window, cx, self.scroll_beyond_last_line_rows);
        self._subscriptions.clear();
        self.tabs.push(tab);
        self.active_tab = self.tabs.len() - 1;
        self.recompute(cx);
        self.bind_active_tab(cx);
        cx.notify();
    }

    fn request_close_tab(&mut self, tab_id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == tab_id) else {
            return;
        };
        if !tab.left_dirty && !tab.right_dirty {
            self.close_tab(tab_id, window, cx);
            return;
        }

        let window_handle = window.window_handle();
        let dialog = rfd::AsyncMessageDialog::new()
            .set_title("Close comparison?")
            .set_description("This comparison has unsaved edits. Close and discard them?")
            .set_level(rfd::MessageLevel::Warning)
            .set_buttons(rfd::MessageButtons::YesNo)
            .set_parent(window);
        cx.spawn(async move |this, cx| {
            if dialog.show().await != rfd::MessageDialogResult::Yes {
                return;
            }
            if let Err(error) = cx.update_window(window_handle, move |_, window, app| {
                if let Err(error) = this.update(app, |this, cx| this.close_tab(tab_id, window, cx))
                {
                    eprintln!("Could not close the comparison tab: {error}");
                }
            }) {
                eprintln!("Could not confirm closing the comparison tab: {error}");
            }
        })
        .detach();
    }

    fn close_tab(&mut self, tab_id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == tab_id) else {
            return;
        };
        self._subscriptions.clear();
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            let id = self.next_tab_id;
            self.next_tab_id += 1;
            self.tabs.push(Self::new_tab(
                id,
                window,
                cx,
                self.scroll_beyond_last_line_rows,
            ));
            self.active_tab = 0;
        } else if index < self.active_tab {
            self.active_tab -= 1;
        } else if index == self.active_tab {
            self.active_tab = index.min(self.tabs.len() - 1);
        }
        self.recompute(cx);
        self.bind_active_tab(cx);
        cx.notify();
    }

    fn sync_anchor_line_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let anchors = self.comparison.anchors.clone();
        let valid_keys = anchors.iter().map(AnchorKey::from).collect::<HashSet<_>>();
        self.anchor_line_inputs
            .retain(|key, _| valid_keys.contains(key));

        for anchor in anchors {
            let displayed = anchor_with_preview(&anchor, self.drag_preview.as_ref());
            let key = AnchorKey::from(&anchor);
            if let Some(inputs) = self.anchor_line_inputs.get_mut(&key) {
                if inputs.left_line != displayed.left_line {
                    let value = (displayed.left_line + 1).to_string();
                    inputs
                        .left
                        .update(cx, |state, cx| state.set_value(value, window, cx));
                    inputs.left_line = displayed.left_line;
                }
                if inputs.right_line != displayed.right_line {
                    let value = (displayed.right_line + 1).to_string();
                    inputs
                        .right
                        .update(cx, |state, cx| state.set_value(value, window, cx));
                    inputs.right_line = displayed.right_line;
                }
            } else {
                let left = cx.new(|cx| InputState::new(window, cx));
                let right = cx.new(|cx| InputState::new(window, cx));
                left.update(cx, |state, cx| {
                    state.set_value((displayed.left_line + 1).to_string(), window, cx)
                });
                right.update(cx, |state, cx| {
                    state.set_value((displayed.right_line + 1).to_string(), window, cx)
                });
                self.anchor_line_inputs.insert(
                    key,
                    AnchorLineInputs {
                        left,
                        right,
                        left_line: displayed.left_line,
                        right_line: displayed.right_line,
                    },
                );
            }
        }
    }

    fn text(&self, side: Side, cx: &App) -> String {
        match side {
            Side::Left => self.left.read(cx).value().to_string(),
            Side::Right => self.right.read(cx).value().to_string(),
        }
    }

    fn mark_dirty(&mut self, side: Side) {
        match side {
            Side::Left => self.left_dirty = true,
            Side::Right => self.right_dirty = true,
        }
        self.last_modified_side = Some(side);
    }

    fn save_modified(&mut self, window_handle: AnyWindowHandle, cx: &mut Context<Self>) {
        let tab_id = self.active_tab_id();
        let Some(side) = modified_side(self.left_dirty, self.right_dirty, self.last_modified_side)
        else {
            return;
        };
        let path = match side {
            Side::Left => self.left_path.clone(),
            Side::Right => self.right_path.clone(),
        };
        let Some(path) = path else {
            if let Some(bundle_path) = self.bundle_path.clone() {
                self.save_comparison_to_path(tab_id, bundle_path, window_handle, cx);
                return;
            }
            self.error = Some("Cannot save: no file is loaded for the modified pane".to_string());
            cx.notify();
            return;
        };
        let contents = self.text(side, cx);
        let saved_contents = contents.clone();
        cx.spawn(async move |this, cx| {
            let write_path = path.clone();
            let result = cx
                .background_executor()
                .spawn(async move { fs::write(write_path, contents) })
                .await;
            let update_result = cx.update_window(window_handle, move |_, _, app| match result {
                Ok(()) => {
                    if let Err(error) = this.update(app, |this, cx| {
                        if let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                            let text = match side {
                                Side::Left => tab.left.read(cx).value().to_string(),
                                Side::Right => tab.right.read(cx).value().to_string(),
                            };
                            if text == saved_contents {
                                mark_tab_clean(tab, side);
                            }
                            tab.error = None;
                        }
                        cx.notify();
                    }) {
                        eprintln!("Could not update save status: {error}");
                    }
                }
                Err(error) => {
                    let message = format!("Could not save {}: {error}", path.display());
                    if let Err(error) = this.update(app, |this, cx| {
                        if let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                            tab.error = Some(message);
                        }
                        cx.notify();
                    }) {
                        eprintln!("Could not report the save error: {error}");
                    }
                }
            });
            if let Err(error) = update_result {
                eprintln!("Could not update the save result: {error}");
            }
        })
        .detach();
    }

    fn save_comparison(&mut self, window_handle: AnyWindowHandle, cx: &mut Context<Self>) {
        let tab_id = self.active_tab_id();
        if let Some(path) = self.bundle_path.clone() {
            self.save_comparison_to_path(tab_id, path, window_handle, cx);
            return;
        }

        cx.spawn(async move |this, cx| {
            let Some(file) = rfd::AsyncFileDialog::new()
                .add_filter("Merge Tool Comparison", &["mtcmp"])
                .set_file_name("comparison.mtcmp")
                .save_file()
                .await
            else {
                return;
            };
            let mut path = file.path().to_path_buf();
            if path.extension().and_then(|extension| extension.to_str()) != Some("mtcmp") {
                path.set_extension("mtcmp");
            }
            if let Err(error) = this.update(cx, |this, cx| {
                this.save_comparison_to_path(tab_id, path, window_handle, cx);
            }) {
                eprintln!("Could not start saving the comparison bundle: {error}");
            }
        })
        .detach();
    }

    fn save_comparison_to_path(
        &mut self,
        tab_id: usize,
        path: PathBuf,
        window_handle: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == tab_id) else {
            return;
        };
        let left = tab.left.read(cx).value().to_string();
        let right = tab.right.read(cx).value().to_string();
        let saved_left = left.clone();
        let saved_right = right.clone();
        let title = bundle_name(&path);

        cx.spawn(async move |this, cx| {
            let write_path = path.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let bytes = bundle::encode(&left, &right)?;
                    fs::write(write_path, bytes)
                })
                .await;
            let failure = result
                .as_ref()
                .err()
                .map(|error| format!("Could not save {}: {error}", path.display()));
            let update_failure = failure.clone();
            let update_result = cx.update_window(window_handle, move |_, _, app| match result {
                Ok(()) => {
                    if let Err(error) = this.update(app, |this, cx| {
                        if let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                            tab.bundle_path = Some(path);
                            tab.name = Some(title);
                            tab.error = None;
                            if tab.left_path.is_none() && tab.left.read(cx).value() == saved_left {
                                mark_tab_clean(tab, Side::Left);
                            }
                            if tab.right_path.is_none() && tab.right.read(cx).value() == saved_right
                            {
                                mark_tab_clean(tab, Side::Right);
                            }
                        }
                        cx.notify();
                    }) {
                        eprintln!("Could not update comparison save status: {error}");
                    }
                }
                Err(_) => {
                    if let Some(message) = update_failure.as_ref()
                        && let Err(error) = this.update(app, |this, cx| {
                            if let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                                tab.error = Some(message.clone());
                            }
                            cx.notify();
                        })
                    {
                        eprintln!("Could not report the bundle save error: {error}");
                    }
                }
            });
            if let Err(error) = update_result {
                eprintln!("Could not update the comparison save result: {error}");
            }
            if let Some(message) = failure {
                eprintln!("{message}");
                rfd::AsyncMessageDialog::new()
                    .set_title("Could not save comparison")
                    .set_description(message)
                    .set_level(rfd::MessageLevel::Error)
                    .show()
                    .await;
            }
        })
        .detach();
    }

    fn open_comparison(&mut self, window_handle: AnyWindowHandle, cx: &mut Context<Self>) {
        let tab_id = self.active_tab_id();
        cx.spawn(async move |this, cx| {
            let Some(file) = rfd::AsyncFileDialog::new()
                .add_filter("Merge Tool Comparison", &["mtcmp"])
                .pick_file()
                .await
            else {
                return;
            };
            let path = file.path().to_path_buf();
            let title = bundle_name(&path);
            let read_path = path.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let bytes = fs::read(read_path)?;
                    bundle::decode(&bytes)
                })
                .await;
            let failure = result
                .as_ref()
                .err()
                .map(|error| format!("Could not open {}: {error}", path.display()));
            let update_failure = failure.clone();
            let update_result =
                cx.update_window(window_handle, move |_, window, app| match result {
                    Ok((left_contents, right_contents)) => {
                        let loaded = this.update(app, |this, cx| {
                            let use_current_tab = this
                                .tabs
                                .iter()
                                .find(|tab| tab.id == tab_id)
                                .is_some_and(|tab| comparison_tab_is_empty(tab, cx));
                            let target_tab_id = if use_current_tab {
                                tab_id
                            } else {
                                this.new_comparison(window, cx);
                                this.active_tab_id()
                            };
                            let Some(tab) =
                                this.tabs.iter_mut().find(|tab| tab.id == target_tab_id)
                            else {
                                return None;
                            };
                            tab.left_path = None;
                            tab.right_path = None;
                            tab.bundle_path = Some(path);
                            tab.name = Some(title);
                            tab.left_dirty = false;
                            tab.right_dirty = false;
                            tab.last_modified_side = None;
                            tab.alignment_overrides.clear();
                            tab.anchor_line_inputs.clear();
                            tab.context_anchor_lines = None;
                            tab.drag_preview = None;
                            tab.left_anchor_scroll_y = 0.0;
                            tab.right_anchor_scroll_y = 0.0;
                            tab.last_left_scroll = 0.0;
                            tab.last_right_scroll = 0.0;
                            tab.pending_left_scroll = false;
                            tab.pending_right_scroll = false;
                            tab.error = None;
                            cx.notify();
                            Some((
                                target_tab_id,
                                tab.left.clone(),
                                tab.right.clone(),
                                tab.left_path_input.clone(),
                                tab.right_path_input.clone(),
                            ))
                        });
                        match loaded {
                            Ok(Some((target_tab_id, left, right, left_path, right_path))) => {
                                left.update(app, |state, cx| {
                                    state.set_value(left_contents, window, cx);
                                    state.set_scroll_y_f64(0.0, cx);
                                });
                                right.update(app, |state, cx| {
                                    state.set_value(right_contents, window, cx);
                                    state.set_scroll_y_f64(0.0, cx);
                                });
                                left_path.update(app, |state, cx| {
                                    state.set_value(String::new(), window, cx)
                                });
                                right_path.update(app, |state, cx| {
                                    state.set_value(String::new(), window, cx)
                                });
                                if let Err(error) = this.update(app, |this, cx| {
                                    if this.active_tab_id() == target_tab_id {
                                        this.recompute(cx);
                                    }
                                }) {
                                    eprintln!("Could not compare the loaded bundle: {error}");
                                }
                            }
                            Ok(None) => {
                                eprintln!("Could not find a comparison tab for the bundle");
                            }
                            Err(error) => {
                                eprintln!(
                                    "Could not update the comparison from the bundle: {error}"
                                );
                            }
                        }
                    }
                    Err(_) => {
                        if let Some(message) = update_failure.as_ref()
                            && let Err(error) = this.update(app, |this, cx| {
                                if let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == tab_id)
                                {
                                    tab.error = Some(message.clone());
                                }
                                cx.notify();
                            })
                        {
                            eprintln!("Could not report the bundle open error: {error}");
                        }
                    }
                });
            if let Err(error) = update_result {
                eprintln!("Could not update the comparison after opening a bundle: {error}");
            }
            if let Some(message) = failure {
                eprintln!("{message}");
                rfd::AsyncMessageDialog::new()
                    .set_title("Could not open comparison")
                    .set_description(message)
                    .set_level(rfd::MessageLevel::Error)
                    .show()
                    .await;
            }
        })
        .detach();
    }

    fn load_path_from_input(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let path_input = match side {
            Side::Left => &self.left_path_input,
            Side::Right => &self.right_path_input,
        };
        let path_text = path_input.read(cx).value().to_string();
        if path_text.trim().is_empty() {
            self.error = Some("Enter a file path before loading".to_string());
            cx.notify();
            return;
        }
        self.load_path(
            self.active_tab_id(),
            side,
            PathBuf::from(path_text.trim()),
            window.window_handle(),
            cx,
        );
    }

    fn apply_anchor_merge(
        &mut self,
        destination_side: Side,
        anchor: &diff::Anchor,
        action: MergeAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let destination_range = match destination_side {
            Side::Left => &anchor.left_range,
            Side::Right => &anchor.right_range,
        };
        let source_range = match destination_side {
            Side::Left => &anchor.right_range,
            Side::Right => &anchor.left_range,
        };
        if destination_range.is_empty() && source_range.is_empty() {
            return;
        }
        let (source_side, source_range, destination_range) = match destination_side {
            Side::Left => (Side::Right, &anchor.right_range, &anchor.left_range),
            Side::Right => (Side::Left, &anchor.left_range, &anchor.right_range),
        };
        let source = self.text(source_side, cx);
        let destination = self.text(destination_side, cx);
        let replacement = line_slice(&source, source_range.clone());
        let edit_range = match action {
            MergeAction::Replace => destination_range.clone(),
            MergeAction::InsertBefore => destination_range.start..destination_range.start,
            MergeAction::InsertAfter => destination_range.end..destination_range.end,
        };
        let updated = splice_lines(&destination, edit_range, replacement);
        let editor = match destination_side {
            Side::Left => self.left.clone(),
            Side::Right => self.right.clone(),
        };
        let previous_scroll_y = editor.read(cx).scroll_y_f64();
        let previous_cursor_position = editor.read(cx).cursor_position();
        match destination_side {
            Side::Left => {
                self.left_anchor_scroll_y = previous_scroll_y;
                self.last_left_scroll = 0.0;
                self.pending_left_scroll = previous_scroll_y.abs() >= 0.5;
            }
            Side::Right => {
                self.right_anchor_scroll_y = previous_scroll_y;
                self.last_right_scroll = 0.0;
                self.pending_right_scroll = previous_scroll_y.abs() >= 0.5;
            }
        }
        editor.update(cx, |state, cx| {
            state.replace_all(updated, window, cx);
            state.set_cursor_position(previous_cursor_position, window, cx);
            state.set_scroll_y_f64(previous_scroll_y, cx);
        });
        self.mark_dirty(destination_side);
        self.error = None;
        cx.notify();
        self.recompute(cx);
    }

    fn update_anchor_drag(&mut self, drag: AnchorDrag, screen_y: Pixels, cx: &mut Context<Self>) {
        let editor = match drag.side {
            Side::Left => self.left.clone(),
            Side::Right => self.right.clone(),
        };
        let target_line = buffer_line_at_screen_y(&editor.read(cx), screen_y);
        let is_same_anchor = |current: &AnchorDrag| {
            current.anchor.left_range == drag.anchor.left_range
                && current.anchor.right_range == drag.anchor.right_range
                && current.side == drag.side
        };
        if self
            .drag_preview
            .as_ref()
            .is_some_and(|(current, line)| is_same_anchor(current) && *line == target_line)
        {
            return;
        }
        self.drag_preview_revision = self.drag_preview_revision.wrapping_add(1);
        self.drag_preview = Some((drag, target_line));
        cx.notify();
    }

    fn drop_anchor_drag(&mut self, drag: &AnchorDrag, cx: &mut Context<Self>) {
        self.drag_preview_revision = self.drag_preview_revision.wrapping_add(1);
        let Some((preview, moved_line)) = self.drag_preview.take() else {
            return;
        };
        if preview.anchor.left_range != drag.anchor.left_range
            || preview.anchor.right_range != drag.anchor.right_range
            || preview.side != drag.side
        {
            cx.notify();
            return;
        }
        let Some(anchor) = self
            .comparison
            .anchors
            .iter()
            .find(|anchor| {
                anchor.left_range == drag.anchor.left_range
                    && anchor.right_range == drag.anchor.right_range
            })
            .cloned()
        else {
            cx.notify();
            return;
        };
        self.set_anchor_endpoint(&anchor, drag.side, moved_line, cx);
    }

    fn set_anchor_endpoint(
        &mut self,
        anchor: &diff::Anchor,
        side: Side,
        moved_line: usize,
        cx: &mut Context<Self>,
    ) {
        let (left_line, right_line) = match side {
            Side::Left => (moved_line, anchor.right_line),
            Side::Right => (anchor.left_line, moved_line),
        };
        let alignment = AlignmentOverride {
            left_range: anchor.left_range.clone(),
            right_range: anchor.right_range.clone(),
            left_line,
            right_line,
        };
        truncate_alignments_at(&mut self.alignment_overrides, &alignment);
        if let Some(existing) = self.alignment_overrides.iter_mut().find(|existing| {
            existing.left_range == alignment.left_range
                && existing.right_range == alignment.right_range
        }) {
            *existing = alignment;
        } else {
            self.alignment_overrides.push(alignment);
        }
        self.error = None;
        self.recompute(cx);
    }

    fn add_anchor_link_at_context_position(&mut self, cx: &mut Context<Self>) {
        let Some((left_line, right_line)) = self.context_anchor_lines.take() else {
            self.error = Some("Could not determine the clicked line in the anchor map".into());
            cx.notify();
            return;
        };
        let alignment = AlignmentOverride {
            left_range: left_line..left_line,
            right_range: right_line..right_line,
            left_line,
            right_line,
        };
        truncate_alignments_at(&mut self.alignment_overrides, &alignment);
        if let Some(existing) = self.alignment_overrides.iter_mut().find(|existing| {
            existing.left_range == alignment.left_range
                && existing.right_range == alignment.right_range
        }) {
            *existing = alignment;
        } else {
            self.alignment_overrides.push(alignment);
        }
        self.error = None;
        self.recompute(cx);
    }

    fn remove_manual_anchor_links(&mut self, cx: &mut Context<Self>) {
        self.alignment_overrides.clear();
        self.drag_preview = None;
        self.error = None;
        self.recompute(cx);
    }

    fn commit_anchor_line_input(&mut self, key: AnchorKey, side: Side, cx: &mut Context<Self>) {
        let inputs = match self.anchor_line_inputs.get(&key) {
            Some(inputs) => inputs,
            None => return,
        };
        let value = match side {
            Side::Left => inputs.left.read(cx).value().to_string(),
            Side::Right => inputs.right.read(cx).value().to_string(),
        };
        let line_count = self.text(side, cx).lines().count().max(1);
        let Some(line) = parse_anchor_line_number(&value, line_count) else {
            self.error = Some(format!("Enter a line number from 1 to {line_count}"));
            cx.notify();
            return;
        };
        let Some(anchor) = self
            .comparison
            .anchors
            .iter()
            .find(|anchor| AnchorKey::from(*anchor) == key)
            .cloned()
        else {
            return;
        };
        self.set_anchor_endpoint(&anchor, side, line, cx);
    }

    fn clear_drag_preview_later(&mut self, cx: &mut Context<Self>) {
        if self.drag_preview.is_none() {
            return;
        }
        let revision = self.drag_preview_revision;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(40))
                .await;
            if let Err(error) = this.update(cx, |this, cx| {
                if this.drag_preview_revision == revision && this.drag_preview.take().is_some() {
                    this.drag_preview_revision = this.drag_preview_revision.wrapping_add(1);
                    cx.notify();
                }
            }) {
                eprintln!("Could not clear the anchor drag preview: {error}");
            }
        })
        .detach();
    }

    fn navigate_difference(&mut self, forward: bool, cx: &mut Context<Self>) {
        let side = self.last_scrolled_side.unwrap_or(Side::Left);
        let editor = match side {
            Side::Left => self.left.clone(),
            Side::Right => self.right.clone(),
        };
        let center_line = {
            let state = editor.read(cx);
            center_buffer_line_at(&state, state.scroll_y_f64()).saturating_sub(1)
        };
        let Some(target_line) =
            nearest_difference_line(&self.comparison, side, center_line, forward)
        else {
            return;
        };
        let target_y = scroll_y_to_center_buffer_line(&editor.read(cx), target_line);
        let target_editor = match side {
            Side::Left => self.right.clone(),
            Side::Right => self.left.clone(),
        };
        let previous_source_y = editor.read(cx).scroll_y_f64();
        let previous_target_y = target_editor.read(cx).scroll_y_f64();
        let target_scroll_y = {
            let source = editor.read(cx);
            let target = target_editor.read(cx);
            mapped_scroll_y(&self.comparison, side, &source, &target, target_y)
        };
        self.last_scrolled_side = Some(side);
        match side {
            Side::Left => {
                self.left_anchor_scroll_y = target_y;
                self.right_anchor_scroll_y = target_scroll_y;
                self.last_left_scroll = previous_source_y;
                self.last_right_scroll = previous_target_y;
                self.pending_left_scroll = (target_y - previous_source_y).abs() >= 0.5;
                self.pending_right_scroll = (target_scroll_y - previous_target_y).abs() >= 0.5;
            }
            Side::Right => {
                self.right_anchor_scroll_y = target_y;
                self.left_anchor_scroll_y = target_scroll_y;
                self.last_right_scroll = previous_source_y;
                self.last_left_scroll = previous_target_y;
                self.pending_right_scroll = (target_y - previous_source_y).abs() >= 0.5;
                self.pending_left_scroll = (target_scroll_y - previous_target_y).abs() >= 0.5;
            }
        }
        editor.update(cx, |state, cx| state.set_scroll_y_f64(target_y, cx));
        target_editor.update(cx, |state, cx| state.set_scroll_y_f64(target_scroll_y, cx));
        cx.notify();
    }

    fn observe_anchor_scroll(&mut self, side: Side, scroll_y: f64) {
        let tab = &mut self.tabs[self.active_tab];
        let (anchor_scroll, last_scroll, pending_scroll) = match side {
            Side::Left => (
                &mut tab.left_anchor_scroll_y,
                &mut tab.last_left_scroll,
                &mut tab.pending_left_scroll,
            ),
            Side::Right => (
                &mut tab.right_anchor_scroll_y,
                &mut tab.last_right_scroll,
                &mut tab.pending_right_scroll,
            ),
        };
        if *pending_scroll {
            if (scroll_y - *last_scroll).abs() >= 0.5 {
                *last_scroll = scroll_y;
                *anchor_scroll = scroll_y;
                *pending_scroll = false;
            }
        } else {
            *anchor_scroll = scroll_y;
        }
    }

    fn center_line_number(&self, side: Side, cx: &App) -> usize {
        let state = match side {
            Side::Left => self.left.read(cx),
            Side::Right => self.right.read(cx),
        };
        center_buffer_line_at(&state, state.scroll_y_f64())
    }

    fn recompute(&mut self, cx: &mut Context<Self>) {
        let tab_id = self.active_tab_id();
        self.comparison_revision = self.comparison_revision.wrapping_add(1);
        let revision = self.comparison_revision;
        let left_text = self.text(Side::Left, cx);
        let right_text = self.text(Side::Right, cx);
        let alignment_overrides = self.alignment_overrides.clone();

        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;

            let is_current = match this.update(cx, |this, _| {
                this.active_tab_id() == tab_id && this.comparison_revision == revision
            }) {
                Ok(is_current) => is_current,
                Err(error) => {
                    eprintln!("Could not check whether the comparison is current: {error}");
                    return;
                }
            };
            if !is_current {
                return;
            }

            let comparison = cx
                .background_executor()
                .spawn(async move {
                    Comparison::new_with_alignment_overrides(
                        &left_text,
                        &right_text,
                        &alignment_overrides,
                    )
                })
                .await;

            if let Err(error) = this.update(cx, |this, cx| {
                if this.active_tab_id() == tab_id && this.comparison_revision == revision {
                    this.apply_comparison(comparison, cx);
                }
            }) {
                eprintln!("Could not apply the text comparison: {error}");
            }
        })
        .detach();
    }

    fn apply_comparison(&mut self, comparison: Comparison, cx: &mut Context<Self>) {
        self.comparison = comparison;
        *self.left_rows.borrow_mut() = self.comparison.left_changed.clone();
        *self.right_rows.borrow_mut() = self.comparison.right_changed.clone();
        *self.left_anchor_rows.borrow_mut() = self.comparison.left_anchor_rows.clone();
        *self.right_anchor_rows.borrow_mut() = self.comparison.right_anchor_rows.clone();
        self.left_decorations.set_provider(
            Rc::new(ChangedRows {
                rows: self.left_rows.clone(),
                anchor_rows: self.left_anchor_rows.clone(),
                icon: "icons/arrow-right.svg",
                color: hsla(0.01, 0.72, 0.45, 0.23),
                changed_icon_color: hsla(0.01, 0.72, 0.68, 1.0),
                anchor_color: hsla(0.58, 0.70, 0.62, 1.0),
            }),
            cx,
        );
        self.right_decorations.set_provider(
            Rc::new(ChangedRows {
                rows: self.right_rows.clone(),
                anchor_rows: self.right_anchor_rows.clone(),
                icon: "icons/arrow-left.svg",
                color: hsla(0.37, 0.62, 0.40, 0.23),
                changed_icon_color: hsla(0.37, 0.62, 0.58, 1.0),
                anchor_color: hsla(0.58, 0.70, 0.62, 1.0),
            }),
            cx,
        );
        self.left_word_decorations.set(
            self.comparison
                .left_word_changes
                .iter()
                .cloned()
                .map(|range| {
                    TextDecoration::new(
                        range,
                        HighlightStyle {
                            background_color: Some(hsla(0.01, 0.88, 0.62, 0.56)),
                            ..Default::default()
                        },
                    )
                })
                .collect(),
            cx,
        );
        self.right_word_decorations.set(
            self.comparison
                .right_word_changes
                .iter()
                .cloned()
                .map(|range| {
                    TextDecoration::new(
                        range,
                        HighlightStyle {
                            background_color: Some(hsla(0.37, 0.82, 0.58, 0.56)),
                            ..Default::default()
                        },
                    )
                })
                .collect(),
            cx,
        );
        self.resync_after_comparison(cx);
        cx.notify();
    }

    fn scroll_snapshot(&self, side: Side, cx: &App) -> (Entity<EditorState>, f64) {
        let editor = match side {
            Side::Left => self.left.clone(),
            Side::Right => self.right.clone(),
        };
        let scroll_y = editor.read(cx).scroll_y_f64();
        (editor, scroll_y)
    }

    fn resync_after_comparison(&mut self, cx: &mut Context<Self>) {
        let Some(side) = self.last_scrolled_side else {
            return;
        };
        let (editor, source_y) = self.scroll_snapshot(side, cx);
        self.pending_left_scroll = false;
        self.pending_right_scroll = false;
        self.sync_scroll_to_target(side, editor, source_y, cx);
    }

    fn handle_editor_scroll_change(
        &mut self,
        side: Side,
        editor: Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        let source_y = editor.read(cx).scroll_y_f64();
        let return_early = {
            let tab = &mut self.tabs[self.active_tab];
            let (last_scroll, pending_scroll) = match side {
                Side::Left => (tab.last_left_scroll, &mut tab.pending_left_scroll),
                Side::Right => (tab.last_right_scroll, &mut tab.pending_right_scroll),
            };
            if *pending_scroll {
                if (source_y - last_scroll).abs() >= 0.5 {
                    match side {
                        Side::Left => {
                            tab.last_left_scroll = source_y;
                            tab.left_anchor_scroll_y = source_y;
                        }
                        Side::Right => {
                            tab.last_right_scroll = source_y;
                            tab.right_anchor_scroll_y = source_y;
                        }
                    }
                    *pending_scroll = false;
                    cx.notify();
                }
                true
            } else {
                (source_y - last_scroll).abs() < 0.5
            }
        };
        if return_early {
            return;
        }

        self.last_scrolled_side = Some(side);
        self.sync_scroll_to_target(side, editor, source_y, cx);
    }

    fn sync_scroll_to_target(
        &mut self,
        side: Side,
        source_editor: Entity<EditorState>,
        source_y: f64,
        cx: &mut Context<Self>,
    ) {
        let target_editor = match side {
            Side::Left => self.right.clone(),
            Side::Right => self.left.clone(),
        };
        let target_y = {
            let source = source_editor.read(cx);
            let target = target_editor.read(cx);
            mapped_scroll_y(&self.comparison, side, &source, &target, source_y)
        };
        let target_current_y = target_editor.read(cx).scroll_y_f64();
        match side {
            Side::Left => self.pending_left_scroll = false,
            Side::Right => self.pending_right_scroll = false,
        }
        if (target_y - target_current_y).abs() < 0.5 {
            match side {
                Side::Left => {
                    self.last_left_scroll = source_y;
                    self.last_right_scroll = target_current_y;
                    self.left_anchor_scroll_y = source_y;
                    self.right_anchor_scroll_y = target_y;
                }
                Side::Right => {
                    self.last_right_scroll = source_y;
                    self.last_left_scroll = target_current_y;
                    self.right_anchor_scroll_y = source_y;
                    self.left_anchor_scroll_y = target_y;
                }
            }
            cx.notify();
            return;
        }
        match side {
            Side::Left => {
                self.last_left_scroll = source_y;
                self.last_right_scroll = target_current_y;
                self.left_anchor_scroll_y = source_y;
                self.right_anchor_scroll_y = target_y;
                self.pending_right_scroll = true;
            }
            Side::Right => {
                self.last_right_scroll = source_y;
                self.last_left_scroll = target_current_y;
                self.right_anchor_scroll_y = source_y;
                self.left_anchor_scroll_y = target_y;
                self.pending_left_scroll = true;
            }
        }
        cx.notify();

        cx.defer(move |app| {
            target_editor.update(app, |state, cx| state.set_scroll_y_f64(target_y, cx));
        });
    }

    fn open_file(&mut self, side: Side, window_handle: AnyWindowHandle, cx: &mut Context<Self>) {
        let tab_id = self.active_tab_id();
        cx.spawn(async move |this, cx| {
            let Some(file) = rfd::AsyncFileDialog::new().pick_file().await else {
                return;
            };
            let path = file.path().to_path_buf();
            if let Err(error) = this.update(cx, |this, cx| {
                this.load_path(tab_id, side, path, window_handle, cx)
            }) {
                eprintln!("Could not start loading the selected file: {error}");
            }
        })
        .detach();
    }

    fn load_path(
        &mut self,
        tab_id: usize,
        side: Side,
        path: PathBuf,
        window_handle: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let read_path = path.clone();
            let contents = cx
                .background_executor()
                .spawn(async move { fs::read_to_string(read_path) })
                .await;
            let display_path = path.display().to_string();

            let update_result =
                cx.update_window(window_handle, move |_, window, app| match contents {
                    Ok(contents) => {
                        let entities = this.update(app, |this, cx| {
                            let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == tab_id)
                            else {
                                return None;
                            };
                            tab.bundle_path = None;
                            tab.name = None;
                            let (editor, path_input) = match side {
                                Side::Left => {
                                    tab.left_path = Some(path.clone());
                                    tab.left_anchor_scroll_y = 0.0;
                                    tab.last_left_scroll = 0.0;
                                    tab.pending_left_scroll = false;
                                    (tab.left.clone(), tab.left_path_input.clone())
                                }
                                Side::Right => {
                                    tab.right_path = Some(path.clone());
                                    tab.right_anchor_scroll_y = 0.0;
                                    tab.last_right_scroll = 0.0;
                                    tab.pending_right_scroll = false;
                                    (tab.right.clone(), tab.right_path_input.clone())
                                }
                            };
                            mark_tab_clean(tab, side);
                            tab.error = None;
                            cx.notify();
                            Some((editor, path_input))
                        });
                        match entities {
                            Ok(Some((editor, path_input))) => {
                                editor
                                    .update(app, |state, cx| state.set_value(contents, window, cx));
                                path_input.update(app, |state, cx| {
                                    state.set_value(display_path, window, cx)
                                });
                                if let Err(error) = this.update(app, |this, cx| {
                                    if this.active_tab_id() == tab_id {
                                        this.recompute(cx);
                                    }
                                }) {
                                    eprintln!("Could not compare the loaded files: {error}");
                                }
                            }
                            Ok(None) => {}
                            Err(error) => {
                                eprintln!(
                                    "Could not update the selected file in the editor: {error}"
                                );
                            }
                        }
                    }
                    Err(error) => {
                        let message = format!("Could not open {display_path}: {error}");
                        if let Err(error) = this.update(app, |this, cx| {
                            if let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                                tab.error = Some(message);
                            }
                            cx.notify();
                        }) {
                            eprintln!("Could not report the file read error: {error}");
                        }
                    }
                });
            if let Err(error) = update_result {
                eprintln!("Could not update the selected file in the editor: {error}");
            }
        })
        .detach();
    }

    fn render_side(
        &self,
        side: Side,
        insertion_gaps: &[f64],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let insertion_gaps = insertion_gaps.to_vec();
        let tab_id = self.active_tab_id();
        let file_dirty = match side {
            Side::Left => self.left_path.is_some() && self.left_dirty,
            Side::Right => self.right_path.is_some() && self.right_dirty,
        };
        let (path_input, editor, side_label, open_id, path_input_id) = match side {
            Side::Left => (
                &self.left_path_input,
                &self.left,
                "ORIGINAL",
                "open-left",
                "path-left",
            ),
            Side::Right => (
                &self.right_path_input,
                &self.right,
                "COMPARISON",
                "open-right",
                "path-right",
            ),
        };
        let editor_origin_y = f32::from(editor.read(cx).input_bounds().origin.y);

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .bg(rgb(0x11151c))
            .on_drop(cx.listener(move |this, paths: &ExternalPaths, window, cx| {
                if let Some(path) = paths.paths().first() {
                    this.load_path(tab_id, side, path.clone(), window.window_handle(), cx);
                }
            }))
            .child(
                div()
                    .h(px(PANE_HEADER_HEIGHT))
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(rgb(0x252c37))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(0x8e9bad))
                            .child(side_label),
                    )
                    .child(
                        div()
                            .id(open_id)
                            .cursor_pointer()
                            .rounded_md()
                            .px_3()
                            .py_1()
                            .bg(rgb(0x283241))
                            .text_sm()
                            .text_color(rgb(0xdce5f1))
                            .hover(|style| style.bg(rgb(0x354357)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_file(side, window.window_handle(), cx);
                            }))
                            .child("Open file"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .on_action(cx.listener(move |this, action: &Enter, window, cx| {
                                if Enter::is_primary(action) {
                                    this.load_path_from_input(side, window, cx);
                                }
                            }))
                            .child(Input::new(path_input).id(path_input_id).w_full()),
                    )
                    .when(file_dirty, |this| {
                        this.child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(0xffc66d))
                                .child("*"),
                        )
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .relative()
                    .child(
                        Editor::new(editor)
                            .h_full()
                            .appearance(false)
                            .bordered(false),
                    )
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                let panel_left = f32::from(bounds.origin.x);
                                let panel_right = f32::from(bounds.origin.x + bounds.size.width);
                                let panel_top = f32::from(bounds.origin.y);
                                let panel_bottom = panel_top + f32::from(bounds.size.height);
                                let mut builder = PathBuilder::stroke(px(2.0));
                                let mut has_visible_gap = false;
                                for gap_y in &insertion_gaps {
                                    let y = editor_origin_y + *gap_y as f32;
                                    if (panel_top..=panel_bottom).contains(&y) {
                                        builder.move_to(point(px(panel_left), px(y)));
                                        builder.line_to(point(px(panel_right), px(y)));
                                        has_visible_gap = true;
                                    }
                                }
                                if has_visible_gap && let Ok(path) = builder.build() {
                                    window.paint_path(path, rgb(0xffc66d));
                                }
                            },
                        )
                        .absolute()
                        .left_0()
                        .right_0()
                        .top_0()
                        .bottom_0(),
                    ),
            )
    }

    fn render_anchor(
        anchor: &diff::Anchor,
        index: usize,
        left_y: f64,
        right_y: f64,
        action: MergeAction,
        line_inputs: AnchorLineInputs,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + 'static {
        let key = AnchorKey::from(anchor);
        let left_input_id = format!("anchor-left-line-{}-{index}", key.left_start);
        let right_input_id = format!("anchor-right-line-{}-{index}", key.right_start);
        let left_input_width =
            (line_inputs.left.read(cx).value().len() as f32 * 10.0 + 24.0).max(40.0);
        let right_input_width =
            (line_inputs.right.read(cx).value().len() as f32 * 10.0 + 24.0).max(40.0);
        let left_input_key = key;
        let right_input_key = key;
        let left_drag = AnchorDrag {
            anchor: anchor.clone(),
            side: Side::Left,
        };
        let right_drag = AnchorDrag {
            anchor: anchor.clone(),
            side: Side::Right,
        };
        let compare_app = cx.entity();
        let left_anchor = anchor.clone();
        let right_anchor = anchor.clone();
        let label_top = (left_y + right_y) / 2.0 - 14.0;
        div()
            .absolute()
            .left_0()
            .right_0()
            .top_0()
            .bottom_0()
            .child(
                div()
                    .id(format!("anchor-left-{index}"))
                    .absolute()
                    .left_0()
                    .top(px((left_y - 10.0) as f32))
                    .w(px(16.))
                    .h(px(20.))
                    .cursor_pointer()
                    .on_drag(left_drag.clone(), |drag, _, _, cx| {
                        cx.new(|_| AnchorDragPreview { side: drag.side })
                    })
                    .on_drag_move({
                        let compare_app = compare_app.clone();
                        move |event: &DragMoveEvent<AnchorDrag>, _, app| {
                            let drag = event.drag(app).clone();
                            let screen_y = event.event.position.y;
                            compare_app.update(app, |this, cx| {
                                this.update_anchor_drag(drag, screen_y, cx);
                            });
                        }
                    })
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        let action = merge_action(event.modifiers());
                        this.apply_anchor_merge(Side::Left, &left_anchor, action, window, cx);
                    })),
            )
            .child(
                div()
                    .id(format!("anchor-right-{index}"))
                    .absolute()
                    .right_0()
                    .top(px((right_y - 10.0) as f32))
                    .w(px(16.))
                    .h(px(20.))
                    .cursor_pointer()
                    .on_drag(right_drag.clone(), |drag, _, _, cx| {
                        cx.new(|_| AnchorDragPreview { side: drag.side })
                    })
                    .on_drag_move({
                        let compare_app = compare_app.clone();
                        move |event: &DragMoveEvent<AnchorDrag>, _, app| {
                            let drag = event.drag(app).clone();
                            let screen_y = event.event.position.y;
                            compare_app.update(app, |this, cx| {
                                this.update_anchor_drag(drag, screen_y, cx);
                            });
                        }
                    })
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        let action = merge_action(event.modifiers());
                        this.apply_anchor_merge(Side::Right, &right_anchor, action, window, cx);
                    })),
            )
            .when(action != MergeAction::Replace, |this| {
                let hint_top = |y: f64| match action {
                    MergeAction::InsertBefore => y - 18.0,
                    MergeAction::InsertAfter => y + 6.0,
                    MergeAction::Replace => y,
                };
                this.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(hint_top(left_y) as f32))
                        .w(px(16.))
                        .h(px(12.))
                        .flex()
                        .justify_center()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(0xffc66d))
                        .child("+"),
                )
                .child(
                    div()
                        .absolute()
                        .right_0()
                        .top(px(hint_top(right_y) as f32))
                        .w(px(16.))
                        .h(px(12.))
                        .flex()
                        .justify_center()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(0xffc66d))
                        .child("+"),
                )
            })
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(label_top as f32))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap_1()
                            .h(px(28.))
                            .px_1()
                            .text_xs()
                            .font_family("monospace")
                            .text_color(rgb(0xb8c5d6))
                            .child(
                                div()
                                    .on_action(cx.listener(move |this, action: &Enter, _, cx| {
                                        if Enter::is_primary(action) {
                                            this.commit_anchor_line_input(
                                                left_input_key,
                                                Side::Left,
                                                cx,
                                            );
                                        }
                                    }))
                                    .child(
                                        Input::new(&line_inputs.left)
                                            .id(left_input_id)
                                            .w(px(left_input_width)),
                                    ),
                            )
                            .child(
                                div()
                                    .on_action(cx.listener(move |this, action: &Enter, _, cx| {
                                        if Enter::is_primary(action) {
                                            this.commit_anchor_line_input(
                                                right_input_key,
                                                Side::Right,
                                                cx,
                                            );
                                        }
                                    }))
                                    .child(
                                        Input::new(&line_inputs.right)
                                            .id(right_input_id)
                                            .w(px(right_input_width)),
                                    ),
                            ),
                    ),
            )
    }
}

impl Render for CompareApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_anchor_line_inputs(window, cx);
        let tab_count = self.tabs.len();
        let active_tab = self.active_tab;
        let tab_elements = (0..tab_count)
            .map(|index| {
                let selected = active_tab == index;
                let tab_id = self.tabs[index].id;
                let tab_dirty = self.tabs[index].left_dirty || self.tabs[index].right_dirty;
                let tab_name = self.tabs[index]
                    .name
                    .clone()
                    .unwrap_or_else(|| format!("Comparison {}", index + 1));
                let tab_name = if tab_dirty {
                    format!("{tab_name} *")
                } else {
                    tab_name
                };
                div()
                    .id(format!("comparison-tab-{index}"))
                    .px_4()
                    .py_1()
                    .rounded_t_md()
                    .bg(if selected {
                        rgb(0x1b2531)
                    } else {
                        rgb(0x11151c)
                    })
                    .text_sm()
                    .text_color(if selected {
                        rgb(0xf0f4fa)
                    } else {
                        rgb(0x91a0b2)
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .id(format!("comparison-tab-select-{tab_id}"))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.activate_tab(index, cx);
                                    }))
                                    .child(tab_name),
                            )
                            .child(
                                Button::new(format!("close-comparison-{tab_id}"))
                                    .ghost()
                                    .compact()
                                    .icon(IconName::Close)
                                    .tooltip("Close comparison")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.request_close_tab(tab_id, window, cx);
                                    })),
                            ),
                    )
            })
            .collect::<Vec<_>>();
        let line_height = self
            .left
            .read(cx)
            .line_height()
            .map(f32::from)
            .unwrap_or(LINE_HEIGHT as f32) as f64;
        let left_viewport_height =
            f64::from(f32::from(self.left.read(cx).input_bounds().size.height));
        let right_viewport_height =
            f64::from(f32::from(self.right.read(cx).input_bounds().size.height));
        let viewport_height = left_viewport_height.max(right_viewport_height);
        let scroll_beyond_last_line_rows = if viewport_height > 0.0 {
            (viewport_height / (2.0 * line_height)).ceil() as usize
        } else {
            self.scroll_beyond_last_line_rows
        };
        if scroll_beyond_last_line_rows != self.scroll_beyond_last_line_rows {
            self.scroll_beyond_last_line_rows = scroll_beyond_last_line_rows;
            self.left.update(cx, |state, cx| {
                state.set_scroll_beyond_last_line(Some(scroll_beyond_last_line_rows), window, cx);
            });
            self.right.update(cx, |state, cx| {
                state.set_scroll_beyond_last_line(Some(scroll_beyond_last_line_rows), window, cx);
            });
        }

        let left_count = self.comparison.left_changed.len();
        let right_count = self.comparison.right_changed.len();
        let change_count = self.comparison.anchors.len();
        let anchor_map_text_offset = self
            .left
            .read(cx)
            .line_height()
            .map(f32::from)
            .unwrap_or(LINE_HEIGHT as f32) as f64
            / 2.0;
        let left_center_line = self.center_line_number(Side::Left, cx);
        let right_center_line = self.center_line_number(Side::Right, cx);
        let (
            left_to_right_center,
            right_to_left_center,
            max_left_center,
            max_right_center,
            anchor_positions,
        ) = {
            let left_state = self.left.read(cx);
            let right_state = self.right.read(cx);
            let left_scroll = left_state.scroll_y_f64();
            let right_scroll = right_state.scroll_y_f64();
            let left_max_scroll =
                (editor_viewport_height(&left_state) - left_state.content_height_f64()).min(0.0);
            let right_max_scroll =
                (editor_viewport_height(&right_state) - right_state.content_height_f64()).min(0.0);
            let left_to_right_center = center_buffer_line_at(
                &right_state,
                mapped_scroll_y(
                    &self.comparison,
                    Side::Left,
                    &left_state,
                    &right_state,
                    left_scroll,
                ),
            );
            let right_to_left_center = center_buffer_line_at(
                &left_state,
                mapped_scroll_y(
                    &self.comparison,
                    Side::Right,
                    &right_state,
                    &left_state,
                    right_scroll,
                ),
            );
            let anchor_positions = self
                .comparison
                .anchors
                .iter()
                .map(|anchor| {
                    let displayed_anchor = anchor_with_preview(anchor, self.drag_preview.as_ref());
                    let (left_y, right_y) = if displayed_anchor.left_range.is_empty()
                        && displayed_anchor.right_range.is_empty()
                    {
                        (
                            buffer_line_center_y(
                                &left_state,
                                displayed_anchor.left_line,
                                self.left_anchor_scroll_y,
                            ),
                            buffer_line_center_y(
                                &right_state,
                                displayed_anchor.right_line,
                                self.right_anchor_scroll_y,
                            ),
                        )
                    } else {
                        (
                            anchor_endpoint_center_y(
                                &left_state,
                                &displayed_anchor.left_range,
                                displayed_anchor.left_line,
                                self.left_anchor_scroll_y,
                            ),
                            anchor_endpoint_center_y(
                                &right_state,
                                &displayed_anchor.right_range,
                                displayed_anchor.right_line,
                                self.right_anchor_scroll_y,
                            ),
                        )
                    };
                    (displayed_anchor.clone(), left_y, right_y)
                })
                .collect::<Vec<_>>();

            (
                left_to_right_center,
                right_to_left_center,
                center_buffer_line_at(&left_state, left_max_scroll),
                center_buffer_line_at(&right_state, right_max_scroll),
                anchor_positions,
            )
        };
        let status = if let Some(error) = &self.error {
            error.clone()
        } else if change_count == 0 && !self.text(Side::Left, cx).is_empty() {
            "Files are identical".to_string()
        } else {
            format!(
                "{change_count} difference block(s) · {left_count} removed · {right_count} added"
            )
        };
        let debug_status = format!(
            "{status} · center L{left_center_line} / R{right_center_line} · max L{max_left_center} / R{max_right_center} · map L>R{left_to_right_center} / R>L{right_to_left_center}"
        );
        let mut anchor_elements = Vec::with_capacity(anchor_positions.len());
        for (index, (anchor, left_y, right_y)) in anchor_positions.iter().enumerate() {
            let line_inputs = self
                .anchor_line_inputs
                .get(&AnchorKey::from(anchor))
                .expect("every rendered anchor has line-number inputs")
                .clone();
            anchor_elements.push(Self::render_anchor(
                anchor,
                index,
                *left_y + anchor_map_text_offset,
                *right_y + anchor_map_text_offset,
                merge_action(self.active_modifiers),
                line_inputs,
                cx,
            ));
        }
        let left_insertion_gaps = anchor_positions
            .iter()
            .filter(|(anchor, _, _)| {
                anchor.left_range.is_empty()
                    && !anchor.right_range.is_empty()
                    && anchor.left_line == anchor.left_range.start
                    && !self.drag_preview.as_ref().is_some_and(|(drag, _)| {
                        drag.side == Side::Left
                            && drag.anchor.left_range == anchor.left_range
                            && drag.anchor.right_range == anchor.right_range
                    })
            })
            .map(|(_, left_y, _)| *left_y)
            .collect::<Vec<_>>();
        let right_insertion_gaps = anchor_positions
            .iter()
            .filter(|(anchor, _, _)| {
                anchor.right_range.is_empty()
                    && !anchor.left_range.is_empty()
                    && anchor.right_line == anchor.right_range.start
                    && !self.drag_preview.as_ref().is_some_and(|(drag, _)| {
                        drag.side == Side::Right
                            && drag.anchor.left_range == anchor.left_range
                            && drag.anchor.right_range == anchor.right_range
                    })
            })
            .map(|(_, _, right_y)| *right_y)
            .collect::<Vec<_>>();
        let connector_positions = anchor_positions
            .iter()
            .map(|(_, left_y, right_y)| {
                (
                    *left_y + anchor_map_text_offset,
                    *right_y + anchor_map_text_offset,
                )
            })
            .collect::<Vec<_>>();
        let anchor_canvas = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let left_x = f32::from(bounds.origin.x) + 8.0;
                let right_x = f32::from(bounds.origin.x + bounds.size.width) - 8.0;
                let origin_y = f32::from(bounds.origin.y);

                for (left_y, right_y) in &connector_positions {
                    let start_x = left_x;
                    let start_y = origin_y + *left_y as f32;
                    let end_x = right_x;
                    let end_y = origin_y + *right_y as f32;
                    let dx = end_x - start_x;
                    let dy = end_y - start_y;
                    let length = dx.hypot(dy).max(1.0);
                    let unit_x = dx / length;
                    let unit_y = dy / length;
                    let normal_x = -unit_y;
                    let normal_y = unit_x;
                    let arrow_length = 8.0;
                    let arrow_half_width = 4.0;

                    let mut builder = PathBuilder::stroke(px(1.5));
                    builder.move_to(point(px(start_x), px(start_y)));
                    builder.line_to(point(px(end_x), px(end_y)));

                    builder.move_to(point(px(start_x), px(start_y)));
                    builder.line_to(point(
                        px(start_x + unit_x * arrow_length + normal_x * arrow_half_width),
                        px(start_y + unit_y * arrow_length + normal_y * arrow_half_width),
                    ));
                    builder.move_to(point(px(start_x), px(start_y)));
                    builder.line_to(point(
                        px(start_x + unit_x * arrow_length - normal_x * arrow_half_width),
                        px(start_y + unit_y * arrow_length - normal_y * arrow_half_width),
                    ));

                    builder.move_to(point(px(end_x), px(end_y)));
                    builder.line_to(point(
                        px(end_x - unit_x * arrow_length + normal_x * arrow_half_width),
                        px(end_y - unit_y * arrow_length + normal_y * arrow_half_width),
                    ));
                    builder.move_to(point(px(end_x), px(end_y)));
                    builder.line_to(point(
                        px(end_x - unit_x * arrow_length - normal_x * arrow_half_width),
                        px(end_y - unit_y * arrow_length - normal_y * arrow_half_width),
                    ));

                    if let Ok(path) = builder.build() {
                        window.paint_path(path, rgb(0x6da9d6));
                    }
                }
            },
        )
        .size_full();
        let context_menu_app = cx.entity();
        let context_menu_left = self.left.clone();
        let context_menu_right = self.right.clone();

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x0c1016))
            .text_color(rgb(0xdce5f1))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.is_held {
                    return;
                }
                if cfg!(target_os = "macos")
                    && event.keystroke.key == "q"
                    && event.keystroke.modifiers.platform
                {
                    cx.quit();
                    return;
                }
                let save_modifier = if cfg!(target_os = "macos") {
                    event.keystroke.modifiers.platform
                } else {
                    event.keystroke.modifiers.control
                };
                if event.keystroke.key == "z" && save_modifier {
                    let left = this.left.clone();
                    let right = this.right.clone();
                    let left_scroll = left.read(cx).scroll_y_f64();
                    let right_scroll = right.read(cx).scroll_y_f64();
                    cx.defer(move |app| {
                        left.update(app, |state, cx| {
                            state.set_scroll_y_f64(left_scroll, cx);
                        });
                        right.update(app, |state, cx| {
                            state.set_scroll_y_f64(right_scroll, cx);
                        });
                    });
                } else if event.keystroke.key == "s" && save_modifier {
                    this.save_modified(window.window_handle(), cx);
                } else {
                    match event.keystroke.key.as_str() {
                        "f7" => this.navigate_difference(false, cx),
                        "f8" => this.navigate_difference(true, cx),
                        _ => {}
                    }
                }
            }))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
                if this.active_modifiers != event.modifiers {
                    this.active_modifiers = event.modifiers;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &AddAnchorLink, _, cx| {
                this.add_anchor_link_at_context_position(cx);
            }))
            .on_action(cx.listener(|this, _: &RemoveAnchorLinks, _, cx| {
                this.remove_manual_anchor_links(cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.clear_drag_preview_later(cx);
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_5()
                    .py_3()
                    .border_b_1()
                    .border_color(rgb(0x252c37))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(0xf0f4fa))
                                    .child("Merge Tool"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0x7f8b9b))
                                    .child("Side-by-side text comparison"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("new-comparison")
                                    .ghost()
                                    .compact()
                                    .icon(IconName::FilePlus)
                                    .tooltip("New comparison")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.new_comparison(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("open-comparison")
                                    .ghost()
                                    .compact()
                                    .icon(IconName::FolderOpen)
                                    .tooltip("Open comparison")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_comparison(window.window_handle(), cx);
                                    })),
                            )
                            .child(
                                Button::new("save-comparison")
                                    .ghost()
                                    .compact()
                                    .icon(IconName::Save)
                                    .tooltip("Save comparison")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_comparison(window.window_handle(), cx);
                                    })),
                            )
                            .child(div().mx_2().h(px(20.)).w(px(1.)).bg(rgb(0x303a48)))
                            .child(
                                Button::new("previous-difference")
                                    .ghost()
                                    .compact()
                                    .icon(IconName::ArrowUp)
                                    .tooltip("Previous (F7)")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.navigate_difference(false, cx);
                                    })),
                            )
                            .child(
                                Button::new("next-difference")
                                    .ghost()
                                    .compact()
                                    .icon(IconName::ArrowDown)
                                    .tooltip("Next (F8)")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.navigate_difference(true, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .rounded_full()
                            .px_3()
                            .py_1()
                            .bg(rgb(0x1b2531))
                            .text_sm()
                            .text_color(rgb(0xaec0d5))
                            .child(format!("{change_count} blocks")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_1()
                    .px_4()
                    .pt_2()
                    .bg(rgb(0x0c1016))
                    .border_b_1()
                    .border_color(rgb(0x252c37))
                    .children(tab_elements),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.))
                    .child(self.render_side(Side::Left, &left_insertion_gaps, cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w(px(150.))
                            .bg(rgb(0x151b24))
                            .border_x_1()
                            .border_color(rgb(0x252c37))
                            .child(
                                div()
                                    .h(px(PANE_HEADER_HEIGHT))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .border_b_1()
                                    .border_color(rgb(0x252c37))
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(0x8493a5))
                                    .child("ANCHOR MAP"),
                            )
                            .child(
                                div()
                                    .id("anchor-map-drop-target")
                                    .relative()
                                    .flex_1()
                                    .min_h(px(0.))
                                    .overflow_hidden()
                                    .child(anchor_canvas)
                                    .children(anchor_elements)
                                    .on_drop(cx.listener(|this, drag: &AnchorDrag, _, cx| {
                                        this.drop_anchor_drag(drag, cx);
                                    }))
                                    .context_menu(move |menu, window, menu_cx| {
                                        let position = window.mouse_position();
                                        let left_line = buffer_line_at_screen_y(
                                            &context_menu_left.read(menu_cx),
                                            position.y,
                                        );
                                        let right_line = buffer_line_at_screen_y(
                                            &context_menu_right.read(menu_cx),
                                            position.y,
                                        );
                                        context_menu_app.update(menu_cx, |this, _| {
                                            this.context_anchor_lines =
                                                Some((left_line, right_line));
                                        });
                                        menu.menu("Add anchor link", Box::new(AddAnchorLink))
                                            .menu("Reset anchor links", Box::new(RemoveAnchorLinks))
                                    }),
                            ),
                    )
                    .child(self.render_side(Side::Right, &right_insertion_gaps, cx)),
            )
            .when(SHOW_DEBUG_FOOTER, |this| {
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px_5()
                        .py_2()
                        .border_t_1()
                        .border_color(rgb(0x252c37))
                        .text_sm()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_color(if self.error.is_some() {
                                    rgb(0xff8c82)
                                } else {
                                    rgb(0x91a0b2)
                                })
                                .child(debug_status.clone()),
                        )
                        .child(
                            div()
                                .id("copy-scroll-debug")
                                .cursor_pointer()
                                .rounded_md()
                                .px_2()
                                .py_1()
                                .text_xs()
                                .text_color(rgb(0xdce5f1))
                                .bg(rgb(0x283241))
                                .hover(|style| style.bg(rgb(0x354357)))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        debug_status.clone(),
                                    ));
                                }))
                                .child("Copy debug"),
                        ),
                )
            })
    }
}

fn main() {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let external_diff_paths = match parse_external_diff_args(&args) {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("Merge Tool: {error}");
            std::process::exit(2);
        }
    };
    let external_diff = match external_diff_paths.map(load_external_diff).transpose() {
        Ok(external_diff) => external_diff,
        Err(error) => {
            eprintln!("Merge Tool: {error}");
            std::process::exit(1);
        }
    };

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            gpui_kit::component::theme::Theme::change(
                gpui_kit::component::theme::ThemeMode::Dark,
                None,
                cx,
            );
            gpui_kit::component::theme::Theme::update(cx, |theme| {
                Arc::make_mut(&mut theme.highlight_theme)
                    .style
                    .editor_active_line = None;
            });
            let mut window_options = WindowOptions::default();
            window_options.titlebar = Some(TitlebarOptions {
                title: Some("Merge Tool".into()),
                ..Default::default()
            });
            gpui_kit::open_window(window_options, cx, move |window, cx| {
                cx.new(|cx| CompareApp::new(window, cx, external_diff))
            })
            .detach_and_log_err(cx);
        });
}

#[cfg(test)]
mod tests;
