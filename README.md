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
comparison. Open and Save comparison buttons are reserved for future
functionality. Previous and Next navigate differences.

Use **Open file** on either side, or paste a file path into that pane's path
field and press Enter. You can also click an editor and paste/type text. Changed
lines are highlighted on both sides; the center anchor map connects the
corresponding line positions. Scrolling either editor keeps the line at the
viewport's center aligned with its mapped counterpart in the opposite editor,
using the actual buffer line under the guide even when preceding lines wrap.
When one row is replaced by a longer block, scrolling from the shorter side
jumps to the next matching row after that block.
Active-line shading is disabled so diff backgrounds remain visible while
editing. Changed rows also get a colored gutter arrow, which remains visible
when the editor's selection covers the row. Red horizontal guides mark the
center line in both editors; the status bar shows each pane's center line
number, maximum reachable center line, and mapped center. Use **Copy debug** to
copy those scroll diagnostics.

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
center the previous difference above the red guide, or **F8** to center the
next difference below it.

Press **Command-S** on macOS or **Ctrl-S** on Windows to save the most recently
modified loaded file. If both panes have unsaved edits, repeat the shortcut to
save the other pane. Text without a loaded file path cannot be saved this way.

The app compares UTF-8 text by line. It writes changes only when you use the
save shortcut.
