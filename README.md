# Merge Tool

A native, side-by-side text comparison app built with GPUI Kit (GPUI).

## Run

```sh
cargo run
```

Click **New comparison** in the top toolbar to open a fresh comparison tab.
Switching tabs preserves each comparison's text, paths, differences, and scroll
positions. Use the **×** on a tab to close it; tabs with unsaved edits ask for
confirmation before discarding them. Closing the final tab opens a fresh blank
comparison. Use **Save comparison** to save both panes in a compact, compressed
`.mtcmp` bundle, and **Open comparison** to load that bundle. Bundles contain
the pane text, not the original file paths. Opening a bundle reuses the current
tab only when it is completely empty; otherwise, it opens in a new tab.
The bundle filename is shown as the tab title.

Use **Open file** on either side, or paste a file path into that pane's path
field and press Enter. You can also click an editor and paste/type text. Changed
lines are highlighted on both sides; the center anchor map connects the
corresponding line positions. Added and removed words within paired changed
lines receive a brighter highlight than the full-line background. Scrolling
either editor keeps the line at the viewport's center aligned with its mapped
counterpart in the opposite editor, using the actual buffer line under the
guide even when preceding lines wrap.
When one row is replaced by a longer block, scrolling from the shorter side
jumps to the next matching row after that block.
Active-line shading is disabled so diff backgrounds remain visible while
editing. Changed rows also get a colored gutter arrow, which remains visible
when the editor's selection covers the row. Press **F7** to navigate to the
previous difference or **F8** to navigate to the next.

Use the anchor-map arrows to merge a changed block in either direction: click
to replace the target block, Shift-click to insert above it, or Command-click
on macOS / Alt-click on Windows to insert below it.
Right-click the anchor map to add a link at the lines under the pointer or reset
all manually dragged and added links to restore a fresh comparison.
Drag either anchor arrow vertically to adjust that side's line alignment. The
opposite endpoint stays fixed, and scrolling below the new anchor follows the
updated line mapping. Dropping an endpoint onto another anchor's line replaces
the overlapping link, removes later manual alignments, and recalculates the
diff from the new alignment. Edit either displayed line number and press Enter
to move that endpoint; line numbers are one-based and must be within the file.
Arrow merges preserve the destination pane's scroll position. Press **F7** to
center the previous difference, or **F8** to center the next difference.

Press **Command-S** on macOS or **Ctrl-S** on Windows to save the most recently
modified loaded file. If both panes have unsaved edits, repeat the shortcut to
save the other pane. Use **Save comparison** for pasted text or to create/update
a portable bundle containing both panes. An asterisk after a tab name indicates
that one or both panes have unsaved text changes. A loaded file with unsaved
edits also shows an asterisk beside its pane's path field.

The app compares UTF-8 text by line. Changes are written only when you use a
save action.

## Git external diff

The executable accepts two file paths for `git difftool`, or Git's standard
seven-argument external-diff invocation. The old and new file contents open in
the left and right panes. For `git difftool`, configure a custom command:

```gitconfig
[diff]
    tool = merge-tool
    guitool = merge-tool
[difftool "merge-tool"]
    cmd = "\"/absolute/path/to/merge-tool\" \"$LOCAL\" \"$REMOTE\""
    prompt = false
```

For `git diff --ext-diff`, set `diff.external` to the executable path; Git
passes the seven-argument external-diff protocol automatically.
