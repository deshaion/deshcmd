# Build and distribute an interactive Quick View plugin

Byte Plot reads the first 64 KiB of a local `.qvplot` file. It renders a byte
histogram, supports pointer selection and arrow keys, and can switch to
selectable text. The plugin defines its controls, actions, and animation
interval. DeshCmd handles input focus, graphics, worker scheduling, and cleanup.

## Build and install

1. Use Rust 1.95 or later. Run `cargo build --release --offline --manifest-path docs/examples/interactive-viewer/Cargo.toml` from the checkout. This standalone Cargo project depends only on the [SDK](../../../crates/deshcmd-viewer-sdk/src/lib.rs) and its ABI crate. You can copy the project outside the checkout and point its SDK path at a matching DeshCmd source checkout.
2. Create a folder named `dev.deshhub.deshcmd.byteplot`. Put [plugin.json](plugin.json) and the matching library from this project's `target/release/` inside. Linux uses `libbyte_plot.so`, macOS uses `libbyte_plot.dylib`, and Windows uses `byte_plot.dll`. Distribute that folder to users on the same target. The [sample file](sample.qvplot) can go anywhere outside the package.
3. In a DeshCmd build supporting ABI v1.5, open **Settings → Quick View → Plugins → Plugin folders**. Copy the package folder under a listed root. Choose **Rescan**, enable the trusted package, and save. Approval covers the package location and contents. Restart to replace a library already loaded in this process.
4. Select the sample and press **F3**. Click or drag over the plot, use the slider or arrow buttons, try **Auto advance**, then select **View → Details**. Navigate away and return to see the original static snapshot.

The Linux acceptance test builds the example while the host test process is
already running. It installs a temporary package, uses the normal discovery
and native loader, and drives Quick View with headless egui events. Run
`cargo test -p deshcmd-ui installs_independent_viewer`.

## Implement your own viewer

Choose a unique package ID, library name and extensions. Keep the ID identical
in the folder name, manifest and `Viewer::ID`. Declare `interaction.v1` alongside
the base formats you emit in the manifest and include `abi::INTERACTION` in
`Viewer::VIEWS`. Set `INTERACTIVE` to true. See the [source](src/lib.rs) and
[C ABI](../../../crates/deshcmd-viewer-abi/include/deshcmd_viewer_v1.h).

- Check `request.views()` before using optional capabilities. On older hosts return a supported static snapshot or `Failure::Unsupported`.
- `prepare` and optional `prefetch` each return an immutable first view. Only visible snapshots receive input or scheduled updates. The first event opens a session. Initialize it with the same state used for the first view.
- For every UI snapshot, call `output.interaction(flags, tick_ms, zoom_milli)` once, emit the controls in order, then emit one base view. Use document blocks for selectable text, RGBA8 for custom rendering, a numbered page for paginated content, or audio metadata for playback.
- Assign stable action IDs from 3 upwards. A button emits 1, a toggle emits 0 or 1, and a slider emits an absolute integer when committed. Use ranges within ±9,007,199,254,740,991. Reflect accepted state in the next complete snapshot. The host serializes steps on a worker. Check cancellation during expensive work.
- Use `Control::new` with action 0 for labels, row breaks and menus. Place buttons and toggles between `MENU` and `END_MENU`. Leave labels empty on `ROW`, `END_MENU` and `CLOCK`. Each declaration costs 64 bytes plus up to 1,024 UTF-8 label bytes. The limit is 64 items.
- Bind supported `KEY_*` shortcuts to enabled buttons. They apply while the content has focus. F3 remains available. Opt into pointer clicks, drag positions, release and vertical scrolling on surfaces. Coordinates refer to pixels of the displayed source image.
- Use `ON_RESIZE` to rerender when pixel bounds change. A zoom of 1000 fits the viewport. Surface zoom ranges from 100 to 4000. Set the delay to 16–60,000 ms for one `UI_TICK` after display. Return zero to stop ticks.
- Audio plugins can arrange `TRANSPORT`, `CLOCK`, `TIMELINE` and `GAIN` controls. Playback begins with a user activation. The PCM worker owns a separate session. Read accepted custom sliders and toggles with `request.control_value(action)` on PCM steps. A settings change during playback requests a fresh batch at the current position.
- Session state belongs to the plugin. Navigation, closing Quick View, provider changes and tab switches invalidate pending work. The host calls `close` on the owning worker. The SDK drops the session there.

The native library runs with the user's privileges. Ship trusted builds for
each supported target and link plugin-specific dependencies statically.
