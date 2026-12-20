# Bwliss Files

Bwliss Files is the native Rust/Vulkan file manager for Bwliss and KitWM. It
runs as a standalone xdg-toplevel (`bwliss-files [directory]`) and also
implements `--chooser` mode and single-instance IPC with the shell.

## Features

- Places sidebar, breadcrumbs, history, back/forward/up, refresh, hidden files.
- List/grid views, sortable Name/Kind/Size/Modified columns, pixel scrolling.
- Tabs, editable path (`Ctrl+L`) and live filter (`Ctrl+F`).
- Multi-select, marquee, rename (`F2`), copy/cut/paste, drag/drop, trash,
  conflict dialog, undo, properties, context menus and a preview pane.
- Shared Bwliss preferences and Glass opacity, theme and typography from
  libglint/Bwliss Shell.

## Build

This repository expects sibling checkouts of `Bwliss-Shell`, `libglint` and
`libsystematics` (see the parent workspace layout).

```sh
cargo build --release
cargo test --offline
./target/release/bwliss-files ~/Documents
```

## Architecture

`src/main.rs` owns the Wayland client and renderer target, `src/ops.rs`
contains bounded filesystem operations and preferences, and `src/view/`
contains input, navigation, editing and scene composition. Rendering and
Material primitives come from Glint through the shared Bwliss shell library;
no shell runtime is needed to launch the app.
