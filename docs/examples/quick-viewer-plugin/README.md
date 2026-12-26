# Quick View plugin example

This Rust viewer shows a heading, selectable text, a code block, and a list item for a small UTF-8 `.qvdemo` file. It checks cancellation between read chunks. Its optional prefetch callback prepares the same snapshot for neighboring small files and returns `Skip` for larger files.

## Build and try it

1. From the DeshCmd checkout, run `cargo build --manifest-path docs/examples/quick-viewer-plugin/Cargo.toml`.
2. In **Settings → Quick View → Plugins**, expand **Plugin folders**. Create an `org.deshcmd.example` folder under one of those roots.
3. Copy [plugin.json](plugin.json) and the shared library from `docs/examples/quick-viewer-plugin/target/debug/` into that folder. The names are `libquick_viewer_example.so` on Linux, `libquick_viewer_example.dylib` on macOS, and `quick_viewer_example.dll` on Windows. For a target triple absent from the manifest, add it under `libraries` with the name of its built library.
4. Click **Rescan**, enable `org.deshcmd.example`, and save. Select [hello.qvdemo](hello.qvdemo) in a file pane and open Quick View.
5. Open the sample once to load the viewer, then copy it to a few nearby names and move the cursor between them. DeshCmd can reuse a warmed snapshot as each file gains focus. Set `prefetch` to `off` in the manifest to try foreground-only rendering. Rescan and approve the changed package. Restart DeshCmd if the previous version was loaded.

The [source](src/lib.rs) implements `Viewer` with the [Rust SDK](../../../crates/deshcmd-viewer-sdk/src/lib.rs). The SDK also supports RGBA surfaces and optional inline styles for document blocks. ABI v1.3 adds `paged-surface.v1` with page metadata and the `SHOW_PAGE` session action. See the [PDF plugin](../../../viewer-plugins/pdf/README.md) for an interactive viewer. DeshCmd owns rendering, scrolling, and cache limits.

Keep the standalone projects in `viewer-plugins/markdown/`, `viewer-plugins/pdf/`, and `viewer-plugins/media/`. The media plugin covers both audio and video. These folders are ignored by Git and excluded from the host workspace so each project can move to its own repository.
