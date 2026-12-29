# DeshCmd

DeshCmd is a native dual-pane file manager for local files and mounted volumes. The desktop uses Rust, egui 0.37, and wgpu. The headless engine owns workspace state and runs file operations on a background queue.

![DeshCmd showing photo thumbnails in Gallery view on the left and an alpine lake in Quick View on the right](docs/screenshots/gallery-quick-view.webp)

## Build and run

Install Rust 1.95 or later and a C toolchain for the native dependencies. On Linux, run under Wayland or X11 with a wgpu-compatible graphics driver. Debian and Ubuntu systems can use `build-essential`, `pkg-config`, `libglib2.0-dev`, `libasound2-dev`, `libvulkan1`, and the Vulkan driver for their GPU. Open with uses GIO from GLib. Native file pickers use the desktop's XDG portal or a desktop dialog fallback. The Linux unmount action uses the `gio` command, provided by `libglib2.0-bin` on Debian-based systems.

```sh
cargo run -p deshcmd
cargo run -p deshcmd -- /path/to/source /path/to/destination
```

An ordinary launch restores the saved workspace. Passing directories opens a fresh workspace with those panel paths.

## Download builds

The **Build desktop packages** workflow builds and attaches the packages before publishing a GitHub release. Download them from the release's **Assets** section. Filenames use the Cargo workspace version.

| Platform | Filename pattern |
| --- | --- |
| Linux x86-64 | `deshcmd-<version>-x86_64-no-updater.AppImage` |
| Windows 64-bit | `deshcmd-windows-x64-<version>.exe` (built-in updater on stable releases with signed updates) |
| macOS Apple Silicon | `deshcmd-<version>-aarch64.dmg` |
| macOS Intel | `deshcmd-<version>-x86_64.dmg` |

On Linux, mark the downloaded AppImage executable with `chmod +x`, then run it. On Windows, launch the `.exe` directly from a folder you can write to. On macOS, open the disk image and drag `DeshCmd.app` into Applications. The macOS app is ad hoc signed. Gatekeeper may block downloaded copies until a build is signed with a Developer ID and notarized.

macOS DMGs from prereleases or releases without configured update signing have a `-no-updater` suffix before `.dmg`.

### Standalone updates

On Windows, use the direct EXE from a stable release with signed updates. The updater fetches `deshcmd-windows-x86_64.zip`, which contains the same executable. On Linux, extract the executable from `deshcmd-linux-x86_64.tar.gz` or `deshcmd-linux-aarch64.tar.gz` into a folder you can write to.

The macOS packages target macOS 12 (Monterey) or later on Apple Silicon and Intel. Install `DeshCmd.app` from the DMG or extract it from `deshcmd-macos-aarch64-app.tar.gz` or `deshcmd-macos-x86_64-app.tar.gz`. Put the app in Applications or another folder where you can replace it.

Choose **Help → Check for Updates…** and then **Install and Restart** when a newer version is ready. You can dismiss an in-progress check and reopen it from Help while it runs.

From a terminal, run `deshcmd --schedule-update` (`--update` is an alias). Exit code 0 means DeshCmd is already up to date or the verified update was scheduled. The helper installs after the command exits and relaunches DeshCmd, so allow it to finish before launching the executable again.

DeshCmd verifies the Ed25519 signature on the release manifest and the SHA-256 digests of the archive and extracted executable. A temporary copy of DeshCmd waits for the original process to exit and installs the update. On macOS, it verifies the new bundle's code signature, swaps the entire bundle on the same volume, and restores the old bundle if the new app cannot confirm startup. macOS may require approval in **System Settings → Privacy & Security** to open an ad hoc-signed copy. On Linux and Windows, the updater replaces the executable and saves the rollback copy as `<executable>.previous` after a successful launch. To restore that copy manually, close DeshCmd and rename it to the original executable filename.

For APT, Flatpak, Homebrew, and other package managers, use the package manager's update command. AppImages use manual release downloads. The same applies to macOS DMGs and Windows EXEs from prereleases or releases without configured update signing. Package maintainers should build with Cargo's default features.

#### Set up release signing

Generate a dedicated Ed25519 signing key once with OpenSSL 3. Keep a secure copy of the private key outside the repository.

```sh
key_dir="$HOME/.config/deshcmd-release"
mkdir -m 700 -p "$key_dir"
(umask 077
 test ! -e "$key_dir/update-key.pem" &&
 openssl genpkey -algorithm ED25519 -out "$key_dir/update-key.pem")

openssl pkey -in "$key_dir/update-key.pem" -pubout -outform DER |
  tail -c 32 | od -An -v -tx1 | tr -d ' \n'
printf '\n'
```

In GitHub, open **Settings → Secrets and variables → Actions** and add these repository settings.

| Setting | Value |
| --- | --- |
| Variable `DESHCMD_UPDATE_PUBLIC_KEY` | The 64 hex characters printed above |
| Secret `DESHCMD_UPDATE_SIGNING_KEY` | The complete contents of `update-key.pem`, including its PEM header and footer |

Push a tag matching the workspace version, such as `v0.1.1` for version `0.1.1`, and save a GitHub release for it as a draft. In **Actions → Build desktop packages**, run the workflow with that tag. The workflow embeds the public key, uploads the archives and signed manifest, then publishes the draft and marks it as latest. Prereleases and builds without a configured update key are published with latest promotion disabled.

First-time users and users of pre-updater builds need to download an updater-enabled build manually. On macOS, use a DMG or app archive from a stable release with signed updates. Keep the same key for subsequent releases so installed builds can verify them. A replacement key requires users to download a build that trusts it.

Update signing authenticates files to DeshCmd. macOS Gatekeeper and Windows SmartScreen use their own code-signing systems.

## What is available

- Independent panels with tabs, tab pins and locks, named workspaces, bookmarks, breadcrumbs, history, a folder tree, and mounted volumes. The panel divider is draggable. Layout can be side by side or stacked.
- Details, compact, gallery, and recursive flat views. Quick View shows common images and UTF-8 text. For images, it displays the original pixel dimensions beside the file size. Quick Search jumps to matching names, while the filter narrows the visible list.
- Set the Quick View text font, size, and wrapping under **Settings → Quick View → Text Preview**. In a text preview, toggle wrapping from the header or click the number beside **Aa** to type a size. You can also drag the number to adjust it. Right-click the preview to select all or copy highlighted text, or press **Ctrl+C** (**⌘C** on macOS) to copy. For large files, Select All covers the visible text.
- **Settings → Quick View → Plugins** lists discovered viewer packages and scan errors. Use **Rescan** after changing plugin files. The scan accepts up to 128 MiB of files per package. Save to keep enablement and preferred viewer choices. Quick View can display snapshots from approved viewers and prefetch nearby files. See the [static viewer example](docs/examples/quick-viewer-plugin/README.md) and [interactive viewer SDK guide](docs/examples/interactive-viewer/README.md). The standalone media plugin adds audio playback and video previews with Play, Pause, Seek, and Volume controls. Video decoding uses FFmpeg and ffprobe. Playback starts when you press Play and stops when you leave the file or close Quick View.
- Keyboard and mouse marking, mask and attribute matching, reusable selections, clipboard actions, and import/export of path lists and displayed details.
- Background copy and move with conflict choices, symlink options, masks, and copy verification. Use configurable parallel workers or the serial queue, with a reserved slot for folder and empty-file creation. Create, rename, trash, delete, link, or change file attributes, and inspect logs and progress from **Queue**.
- Split and join files, generate and verify checksum manifests, compare a file with a pasted digest, and benchmark supported hash algorithms.

Open **Help → Keyboard shortcuts** or press **F1**. Press **Shift+F4** to create a text file and **Ctrl+.** to toggle hidden files. **Right** opens the focused directory, **Left** goes up one directory, and **Ctrl+Q** toggles the focused file’s preview in the opposite panel. Returning to a folder in the same tab restores its scroll position and last focused entry. **Left** focuses the folder you just exited in the parent listing. **Tab** switches panels, **Ctrl+L** edits the location, and **F5** and **F6** copy and move to the opposite panel.

Double-click a file or press **Enter** to open it. On Linux and macOS, executable binaries and scripts with a shebang run from their containing folder. Windows uses the system’s default action to launch programs. Images, documents, and other files open in the application associated with their type by the desktop.

Right-click a local file and pick a registered application or custom command from the **Open with** submenu. Press **Shift+Enter** to open the same choices for the focused file. **Settings → File operations → Open with** lists custom commands by name, extension, and executable. Double-click a row to edit or remove its command, then click **Save** in Settings to commit your changes. Add file extension chips and enter or browse for an executable. Separate arguments with spaces and use double quotes around any argument that contains spaces. Select **+ {file}** to insert the selected file path as an argument. The preview shows the executable and argument template and can be copied. Saved commands are available for matching extensions inside DeshCmd. Flatpak uses the host's app chooser for system apps and runs custom commands inside its sandbox.

Press **Ctrl+Shift+C** (**Cmd+Shift+C** on macOS) to copy the full path of the focused item or the full paths of all marked items.

Press **Ctrl+Up** to open the focused folder in a new tab in the same panel, or **Ctrl+Right** from the left panel to open it in a new tab on the right. **Ctrl+T** duplicates the current location in the same panel. **Ctrl+Shift+T** copies the current tab to the opposite panel.
Use **Ctrl+Tab** and **Ctrl+Shift+Tab** to cycle forward and backward through tabs in the active panel.
Right-click a tab to **Pin tab** or **Unpin tab**. Pinned tabs stay in their current positions, survive restarts, and are protected from closing and duplicate cleanup.

Press **F9** or choose **Tools → Open Terminal** to start an external terminal in the active panel's folder.

On Linux, choose **Tools → Add DeshCmd to Application Menu** or run `deshcmd --install-menu-entry` to install a launcher for your user account. The launcher points to the running executable or AppImage. Run the command again after moving it.

On Windows, choose **Tools → Add DeshCmd to Start Menu** or run the executable with `--install-menu-entry` to create a Start menu shortcut for your user account. Run the command again if you move the executable.

This version supports local files, mounted locations, archives, and virtual path lists. See [Features.md](Features.md) for the broader feature inventory. The deshcmd workspace and bookmark interchange format is JSON. The integrity tools support 22 checksum options, including SFV. HAVAL and native ACL editing remain outside this version. Trash, volume discovery, and system clipboard behavior depend on the desktop. Linux/X11 is the verified desktop target.

### Run commands on selected items

In **Settings → File operations → Commands**, choose **Add command**, give it a name, choose **Files**, **Folders**, or **Files and folders**, then enter a command or multiline script. Click **Apply**, then **Save**. Right-click a marked item and choose your command from **Commands**. Right-clicking an unmarked item targets that item alone. A command is available when it applies to every item being targeted. Archive members need to be extracted before they can be passed to a command.

DeshCmd runs the script once per item, in sequence, from the item's parent folder. The shell variable `$file` holds the full path. On Linux and macOS, scripts use `/bin/sh`. Quote the variable as `"$file"` to keep spaces and wildcard characters in the path intact. For example, with 7-Zip installed, this creates a separate archive for each selected item.

```sh
7za a "$file.7z" "$file"
```

On Windows, scripts use Windows PowerShell. You can use `& 'C:\Path\To\7z.exe' a "${file}.7z" $file` or call a script such as `& 'C:\Scripts\process.ps1' $file`. Use **Queue** to follow progress and inspect failures. Commands run without a terminal, so write any output you want to keep to a file. On Windows, pausing takes effect between items, and cancelling stops the PowerShell process and skips the remaining items. Programs launched by PowerShell may continue running.

## Archives and packages

Install 7-Zip and put `7zz`, `7z`, or `7za` on your PATH. On Windows, DeshCmd also looks in the default 7-Zip installation folder. Set `DESHCMD_7ZIP` to use a specific executable.

- Press **Enter** or double-click an archive to browse it in the active panel. Use **Left** to go up or leave the archive. Press **Ctrl+Q** to preview a member. For supported Office, OpenDocument, and other ZIP-based documents, use **Browse archive** from the context menu to see their internal files.
- Choose **Tools → Archives → Unlock archive** to browse encrypted headers or preview encrypted files. The password is remembered for that archive until you close the app.
- **F5** copies selected members to a local folder or adds local files to the archive open in the opposite panel. **Tools → Archives** also contains **Pack**, **Extract**, **Delete archive members**, and **Test archive**.
- In **Pack**, choose the format by typing its extension in the destination path. ZIP and 7z support passwords and split volumes. To open a split archive, start with the `.001` file. In **Extract**, choose a mask, path preservation or flattening, and how existing files are handled. **Smart Extract** creates a containing folder when the matched members have multiple top-level items.

ZIP, 7z, and TAR support creation and member changes. TAR can also be packed with gzip, bzip2, XZ, LZMA, or Zstandard compression. The LZMA packer uses `xz`, Zstandard packing uses `zstd`, Brotli reads use `brotli`, and Base64 encoding uses `base64`. RAR uses UnRAR when available, with 7-Zip as the default when UnRAR is absent. Set `DESHCMD_UNRAR` to select the reader or `DESHCMD_RAR` to select the writer. Read-only formats and supported codecs depend on the installed archiver. DEB and RPM browsing opens the package payload. Archive extraction stages regular files and directories and skips links, special files, and unsafe paths.

### External archivers

Set `DESHCMD_ARCHIVERS` to a JSON configuration path and restart DeshCmd to register extensions or override existing handlers. Each action is an argument array passed directly to the configured executable.

```json
[
  {
    "extensions": ["example"],
    "executable": "/path/to/archiver-adapter",
    "listing": "json",
    "commands": {
      "list": ["list", "{archive}"],
      "extract": ["extract-to-stdout", "{archive}", "{member}"],
      "pack": ["pack", "{archive}", "{input}"],
      "delete": ["delete", "{archive}", "{input}"],
      "test": ["test", "{archive}"]
    }
  }
]
```

The list action can return a JSON array of members with `path`, optional `size`, and optional booleans `folder` and `link`. With `"listing": "technical"`, it returns the same record format as `7z l -slt -ba`. The extract action writes one member’s bytes to stdout. The pack action receives a staged directory as `{input}`, and delete receives a UTF-8 file with one selected member path per line. Add `{password}` as an argument if your adapter supports it. Omit unsupported actions from the configuration.

## Workspace

- `apps/deshcmd-desktop` owns the window, native dialogs, clipboard, and operating-system integration.
- `crates/deshcmd-ui` owns presentation, shortcuts, dialogs, and preview textures.
- `crates/deshcmd-engine` owns navigation, filtering, selections, and file operations.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets
cargo test --workspace
cargo build --release -p deshcmd
```

## Multi-rename

Mark two or more files or folders and press **Ctrl+M** to open the live preview. Drag the column divider to adjust the name columns or the lower-right grip to resize the dialog. DeshCmd remembers the dialog dimensions and the name-column split between sessions.

Copy or paste the entire pattern as plain text. Type `[` to search for variables or `{` to add a replacement. Click a replacement chip to edit or remove its rule. The arrow at the start of the pattern field opens **Recent patterns**, which keeps the last 15 distinct patterns submitted for renaming across sessions.

| Pattern | Result |
| --- | --- |
| `[F]` | Full original filename |
| `[N]`, `[E]` | Original name without extension and extension without the dot |
| `[P]`, `[P:2]` | Parent and grandparent folder names |
| `[D]`, `[T]`, `[CD]` | Local modification date, modification time, and creation date if available |
| `[N:3]`, `[N:1:5]`, `[N:-3]` | From character three, first five characters, and last three characters |
| `[C:001:5]` | Counter starting at 001 and increasing by five |
| `[N:1:10\|upper].[E\|lower]` | Uppercase the first ten name characters and lowercase the extension |

Chain `upper`, `lower`, `title`, `trim`, and `capitalize` with `|`. Use the start-and-length form, such as `[P:1:5]`, to slice a parent name. Escape a literal opening bracket, brace, or backslash with a backslash.

A pattern such as `[F]{"0z":"3z"}{" ":"_"}` applies literal replacements to the generated name from left to right. Use `|.*` for regular expressions and `|Aa` for case matching in a rule such as `{"^photo":"Image"|.*|Aa}`. The preview flags duplicate destinations and names already in use. The batch uses temporary names to support swaps and longer cycles.
