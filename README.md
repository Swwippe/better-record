<p align="center">
  <img src="apps/desktop/src-tauri/icons/128x128@2x.png" width="96" alt="">
</p>

<h1 align="center">Better Record</h1>

<p align="center">
  A free, open-source screen recorder that makes polished videos:<br>
  smooth zooms, a clean cursor, backgrounds, webcam and subtitles.
</p>

<p align="center">
  <a href="https://better-record.com"><b>better-record.com</b></a> ·
  <a href="#every-feature-system-by-system">Every feature, system by system</a> ·
  <a href="#building-it">Building it</a>
</p>

<p align="center">
  <img src="docs/media/hero.webp" width="820" alt="A form being filled in inside an app: the picture glides towards each click and each word typed.">
</p>

You record your screen or a window. Better Record remembers where you clicked
and typed, and turns the raw recording into a video that is pleasant to watch.
Everything can then be changed, and nothing leaves your computer unless you
send it yourself.

> **Early version**, made and tested mostly on Windows 11: expect rough edges. See [what works where](#every-feature-system-by-system).

| A round magnifier | The same recording, vertical |
|:---:|:---:|
| <img src="docs/media/lens.webp" width="540" alt="A round magnifier enlarges the part of the screen being used."> | <img src="docs/media/tall.webp" width="200" alt="The same recording as a vertical video that follows the cursor."> |

These videos are one recording, exported by the app without any manual editing.

<img src="docs/media/editor.webp" alt="The editor: backgrounds on the left, the preview in the middle, the timeline and its zoom block at the bottom.">

## What it does

**Records**

- A whole screen or one window, up to 60 images per second, encoded by the
  graphics card (NVIDIA, AMD, Intel) with a software encoder as a fallback
- What the computer plays and your microphone, on separate tracks
- Your webcam, in its own file
- A countdown, a small bar with pause and stop, and a keyboard shortcut
- If the app or the computer crashes, the recording is kept up to its last second

**Edits, without ever changing the recording**

- Automatic zooms on clicks and on what you type, a zoom in a circle, 3D tilt
- A smoothed cursor in several styles and sizes, with click effects
- Backgrounds, rounded corners, shadows, motion blur
- Horizontal, square or vertical video that follows the cursor
- Cuts, speed, blurred areas, shortcuts shown on screen
- Noise removal, clearer voice, music lowered while you speak
- Subtitles in about thirty languages, made on your computer, word by word
- A webcam that moves by itself: full screen when you only speak, beside the
  screen when you point at it, in its corner when you use it

**Exports**

- MP4 in 1080p or 4K, at 30 or 60 images per second
- To your own Google Drive or Dropbox, with a link to share. There is no Better
  Record server and no Better Record account

The app speaks English, French, Spanish, German, Portuguese and Italian.

## Every feature, system by system

In _italics_: the feature is made, but it still has to be tried for real on that
system.

<details>
<summary><b>See the full table</b></summary>

<!-- features -->

**Record**

| | Windows | Linux | macOS |
|---|---|---|---|
| A whole screen | Yes | Yes | Yes |
| A single window | Yes | Yes, on X11, being tried on Wayland | Yes |
| Pictures of the screens and windows to choose from | Yes | Yes, on X11 | Yes, macOS 14 or later |
| Up to 60 images per second | Yes | Yes | Yes |
| Sound of the computer | Yes | Yes | Yes |
| Microphone, on its own track | Yes | _Tried with a virtual one_ | _Not tried yet_ |
| Webcam, in its own file | Yes | _Tried with a virtual one_ | _Not tried yet_ |
| Encoding by the graphics card | Yes | **No**, by the processor | _Not on a virtual Mac_ |
| 3-2-1 countdown | Yes | Yes | Yes |
| Pause and stop bar | Yes | Yes, in the desktop's panel with a single screen | Yes, Tried on a virtual Mac |
| Start and stop with a shortcut, from any app | Yes | _On X11; tried with a stand-in on Wayland_ | Yes |
| Follows the mouse from one screen to another | Yes | Yes, on X11 | _Made, needs two screens to try_ |
| Draw on the recording with Ctrl + Alt | Yes | Yes, on X11, seen in the video only | Yes |
| Recording kept after a crash | Yes | Yes | Yes |

**Edit**

| | Windows | Linux | macOS |
|---|---|---|---|
| Automatic zooms on your clicks | Yes | Yes, on Wayland with a permission | Yes |
| Automatic zooms on what you type | Yes | Yes, on X11 | Yes, with a permission |
| Round magnifier | Yes | Yes | Yes |
| 3D tilt and motion blur | Yes | Yes | Yes |
| Smooth cursor, in several styles | Yes | Yes | Yes |
| Click effects | Yes | Yes | Yes |
| Backgrounds, rounded corners and shadows | Yes | Yes | Yes |
| Screen only: no background, no webcam | Yes | Yes | Yes |
| 16:9, 1:1 and 9:16 formats | Yes | Yes | Yes |
| Cuts, speed, undo and redo | Yes | Yes | Yes |
| Blurred areas | Yes | Yes | Yes |
| Private information found for you, to blur it | Yes | Yes, after a 13 MB download | Yes |
| Shortcuts shown in the video | Yes | Yes, on X11 | Yes, with a permission |
| Webcam that places itself | Yes | Yes | Yes |
| Noise removal and clearer voice | Yes | Yes | Yes |
| Subtitles in about thirty languages | Yes | Yes | Yes |
| Your own style, for every new recording | Yes | Yes | Yes |

**Export and share**

| | Windows | Linux | macOS |
|---|---|---|---|
| MP4 in 1080p or 4K, 30 or 60 images per second | Yes | Yes | Yes |
| Link from your own Dropbox | Yes | _Not tried yet_ | _Not tried yet_ |
| Link from your own Google Drive | _Not tried yet_ | _Not tried yet_ | _Not tried yet_ |

**The app**

| | Windows | Linux | macOS |
|---|---|---|---|
| Six languages | Yes | Yes | Yes |
| Installer | .exe | .deb, .rpm and AppImage | .dmg, Intel and Apple Silicon |
| Automatic updates | Yes | _Not tried yet_ | _Not tried yet_ |

<!-- /features -->

</details>

### Good to know

The Linux version has mostly run on virtual desktops (X11, and GNOME under
Wayland) so far, and the macOS one on GitHub's Macs, never on a real desk.

Under Wayland, your desktop asks what to record each time, and does not tell
apps about clicks. To get the clicks, and the automatic zooms on them, let your
user read the mouse: `sudo usermod -aG input $USER`, then log in again. This
lets every program you run read your mouse and keyboard, so it is your choice.
Better Record never opens the keyboard.

Some Wayland desktops do not tell where the mouse is: clicks then have no
effect. Hyprland is asked for it, unless two screens have the same size.

The shortcut that starts and stops a recording is handed to your desktop, which
may ask you to accept it. GNOME (48 and later), KDE and Hyprland can do it.

The zoom on what you type needs apps to say where their text cursor is. On
Linux, GTK apps do; browsers and Qt apps do when accessibility is on in your
desktop's settings. On macOS, allow Better Record in System Settings > Privacy
& Security > Accessibility.

The webcam on Linux and macOS has not been tried with a real camera yet.

Recording has not been tried on a computer with an AMD
card yet: [tell us](https://github.com/blasteur1916/better-record/issues) how
it goes.

## Installing

Get the installer for your system from the [latest
version](https://github.com/blasteur1916/better-record/releases/latest), which
says which file to choose. Installers are not signed by Microsoft or Apple, which costs
money every year, so your system warns you the first time. The app then
updates itself; its updates are signed with the project's own key.

## A bug, an idea

In the app: Settings, *Report a bug*. Or [open a report
here](https://github.com/blasteur1916/better-record/issues/new/choose), in
English or in French. The number of downloads is
[public](https://better-record.com/stats/).

## Privacy

In short (the [full policy](https://better-record.com/privacy/) is on the website):

- Recordings are folders on your disk (`.brec`), in your videos folder.
- **What you type is not recorded.** Only shortcuts (Ctrl+S), special keys and
  the place of the text cursor are, to make the zooms.
- No statistics, no account. The app uses the network for three things: looking
  for a new version (can be turned off), downloading the speech model the first
  time you make subtitles, and sending a video when you ask for it. On Linux, it
  also downloads its video codec from Cisco, once (OpenH264 Video Codec provided
  by Cisco Systems, Inc.), and what reads the text of a recording the first time
  you look for private information ([Ocrs models](https://github.com/robertknight/ocrs-models),
  trained on the HierText dataset by Google Research, CC BY-SA 4.0).

## Building it

You need:

- [Rust](https://rustup.rs) (the right version installs itself)
- [Node](https://nodejs.org) 25 and [pnpm](https://pnpm.io)
- CMake and LLVM (libclang), for speech recognition. On Windows, Visual
  Studio's C++ tools include CMake
- On Linux, also `libwebkit2gtk-4.1-dev`, `librsvg2-dev`,
  `libpipewire-0.3-dev` and the Vulkan driver
  of your graphics card

```sh
pnpm --dir apps/desktop install
pnpm --dir apps/desktop tauri dev     # run the app
pnpm --dir apps/desktop run package   # make the Windows installer
```

Before sending a change:

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check                      # cargo install cargo-deny --locked
pnpm --dir apps/desktop check         # types, lint, unit tests
```

Sharing with a link needs free identifiers from Google and Dropbox:
[docs/sharing.md](docs/sharing.md). Without the one from Google, the Google
Drive button opens Drive beside the video, to be dropped in by hand.

## How it is made

Rust does the work: capture, encoding, rendering (wgpu), sound. The interface
is React in [Tauri](https://tauri.app), and never touches a video frame: the
preview is a native surface drawn by the same renderer as the export, which is
why they look the same. The reasons behind each choice are in
[docs/adr](docs/adr).

## Repository layout

| Path | Role |
|---|---|
| `crates/br-core` | Platform-independent types: time, geometry, ids, error codes |
| `crates/br-platform` | Clock, DPI, display/window enumeration, OS permissions |
| `crates/br-project` | `.brec` bundle: `project.json` schema, `input.bin` event log |
| `crates/br-capture` | Screen capture (WGC, ScreenCaptureKit, PipeWire, X11) |
| `crates/br-input` | Pointer and shortcut tracking, cursor shapes |
| `crates/br-codec` | Hardware encode and decode (Media Foundation, VideoToolbox, Vulkan Video) |
| `crates/br-mux` | Fragmented MP4 writer and reader |
| `crates/br-audio` | Sound: system and microphone recording, mix, playback |
| `crates/br-speech` | Subtitles: speech recognition on the computer (Whisper) |
| `crates/br-privacy` | Finds private information in the text of a recording |
| `crates/br-share` | Sends a video to the user's Google Drive or Dropbox |
| `crates/br-gpu` | Shared wgpu device, interop, device-loss recovery |
| `crates/br-render` | WGSL compositor shared by preview and export |
| `crates/br-engine` | Recording, playback and export orchestration |
| `crates/br-cli` | `br`, a headless CLI used by integration tests |
| `apps/desktop` | Desktop app: Tauri shell (`src-tauri`) and React UI (`src`) |
| `assets/windows` | Application manifest shared by Windows executables (DPI, long paths) |
| `site` | The [website](https://better-record.com): `node site/build.mjs`, `node site/serve.mjs` to look at it, `npx wrangler deploy` in `site` to publish |
| `tools/wallpapers` | Generator of the built-in wallpapers |
| `docs/adr` | Architecture decision records |
| `spikes` | Throwaway experiments, outside the workspace |

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option. Unless you explicitly state
otherwise, any contribution you intentionally submit for inclusion in this work,
as defined in the Apache-2.0 license, is dual licensed as above, without any
additional terms or conditions.
