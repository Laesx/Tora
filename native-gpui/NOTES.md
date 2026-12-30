# GPUI prototype: findings

Three Tora screens (watchlist poster grid, read-only anime drawer, saga board) in GPUI, to judge it for a native
front-end: Linux support, and less RAM than WebView2. Throwaway code, not a port. December 2026.

## Recommendation: conditional go

GPUI can draw these screens well, the hardest one included (the saga board, which pans and zooms), and
nothing met here rules it out. Two things have to be true
before a port starts:

1. **The memory numbers below show a clear gain.** They are still empty, and RAM is half the reason to
   do this. limusic, a similar app, measured about 2.5x less than its Tauri version (its D1); that was
   WebKitGTK on Linux, not WebView2.
2. **The engine is split from the Tauri app.** `tora_lib` depends on `tauri`, so this prototype's
   lockfile carries `tauri`, `wry` and, for Linux, `webkit2gtk`. Six of its files use Tauri (`lib.rs`,
   `logging.rs`, `memory.rs`, `tray.rs`, `torrents/mod.rs`, `torrents/client.rs`), and `lib.rs` holds the
   commands and background loops. Any native front-end needs this split, Rune included.

If the gain is small, the answer is **no-go**: the current front-end is about 29,000 lines of TypeScript
in 143 files, all of it to be rewritten. The first two screens here took about 1,700 lines of Rust.

**Linux is not proven by this prototype.** It was only built and run on Windows. `gpui_platform` has a
Linux backend (wgpu) and limusic ships on Linux with GPUI, but Tora's player detection and folder watcher
are Win32 code and need Linux versions whichever UI is chosen.

## Numbers

| | |
|---|---|
| Cold release build, dependencies only (541 crates, sources already downloaded, 16 logical cores) | 149 s |
| Then the prototype's own crate | 5 to 30 s |
| `tora-native-gpui.exe` (no LTO, not stripped by us) | 34.6 MB (34,644,992 bytes) |
| Reading a 600-entry list (copy, open, query) | 31 to 56 ms |

The two build times were measured separately; a cold build of the finished prototype was not timed. The
exe includes the whole engine and Tauri's crates as far as the linker keeps them. It was not compared with
Tora's own exe.

### Frame cost

CPU time per frame, from the start of the root's render to the last paint (GPU time not included), in
milliseconds. One run of `--tour` on a match lab snapshot (1,919 list entries, real covers), 1400 x 900
at 150% scaling, RTX 3080 Ti, 60 Hz screen. A frame lasts 16.7 ms at 60 Hz, 8.3 ms at 120 Hz.

| Phase | p50 / p95 / max |
|---|---|
| Hover sweep over cards | 0.92 / 1.38 / 1.98 |
| Scroll, 90 wheel notches (smoothed) | 0.86 / 1.48 / 2.61 |
| Reflow: tab and sort changes | 1.31 / 2.86 / 4.98 |
| Drawer opened and closed 4 times | 0.39 / 0.66 / 2.53 |
| Saga of 40: zoom by wheel | 0.97 / 1.86 / 8.29 |
| Saga of 40: pan | 1.02 / 1.34 / 1.71 |
| Saga of 40: story / release order | 1.12 / 1.55 / 1.98 |
| Saga of 120: fit to window | 3.34 / 5.20 / 5.84 |
| Saga of 120: zoom by wheel | 1.46 / 3.08 / 3.86 |
| Saga of 120: pan | 2.45 / 2.90 / 3.47 |
| Saga of 120: story / release order | 2.64 / 3.08 / 3.88 |

- Frames arrived every 16.7 ms in every phase. Late ones: 5 of 373 in the reflow (one gap of 87 ms) and
  6 over all the saga phases. A gap can also be the pause between two animations, so this is an upper bound.
- One frame of the whole run took over 8.3 ms: 10.8 ms while the first saga opened.
- GPU load stayed at or under about 10% (sampled every 2.5 s).
- **120 Hz is a calculation, not a test**: the CPU cost fits, nobody has seen it on such a screen.
- GPUI draws a window that isn't the active one at 30 fps (`inactive_frame_interval`). The tour turns that
  off, or a run in the background looks twice as slow as it is.

### Memory

To be filled in from the commands below (private working set, MB):

| Point | Prototype | Tauri release build |
|---|---|---|
| After start | | |
| After scrolling the whole list | | |
| After opening 5 anime | | |
| 1 minute idle | | |

**Not a like-for-like total.** The prototype reads the list and closes the database: no matcher index,
library watcher, sync or player detection. Compare it mostly with Tauri's total minus its `core` row, then
add `core` back to estimate a full native app. Video memory is not in these numbers (Task Manager, Details,
"Dedicated GPU memory" shows it).

On the made-up list the prototype sat at about 31 MB private working set, 83 MB working set and 152 MB
committed a few seconds after start. With 4 distinct covers that says nothing about a real list.

During the tour above (real covers) it went from 39 to 42 MB after start to about 84 MB after scrolling and
reflows, about 115 MB with the saga of 40 and up to 160 MB with the saga of 120, with 69 to 146 MB of video
memory. It ended at 145 MB, just after the board closed. **Whether that is given back when idle was not
checked**, nor how much of it is letters drawn at many zoom sizes.

## Measuring memory

Run these in your own terminal (PowerShell 7), from this worktree's root. Agents must not: their
`%APPDATA%` is redirected. Close Tora first.

1. Make a fresh signed-out copy of the library (reads `%APPDATA%\Tora`, writes
   `%APPDATA%\ToraBenchPristine`):

   ```powershell
   py -I scripts/bench/bench-data.py
   ```

2. Build and start the prototype:

   ```powershell
   cargo +1.100.1 build --release --manifest-path native-gpui/Cargo.toml
   ```

   ```powershell
   Start-Process native-gpui/target/release/tora-native-gpui.exe -ArgumentList '--data', "`"$env:APPDATA\ToraBenchPristine`""
   ```

3. In the same terminal. It waits for Enter at each point: after start, after scrolling **All Anime** to the
   end, after opening and closing 5 anime, after 1 idle minute:

   ```powershell
   'start','scrolled','5 anime','idle 1 min' | % { Read-Host "Press Enter at: $_"; ./scripts/mem-snapshot.ps1 -Name tora-native-gpui -Tag "gpui $_" -Csv native-gpui/mem.csv }
   ```

4. Close the prototype. Build Tora under the benchmark identifier, so it never opens the real library:

   ```powershell
   pnpm tauri build --no-bundle --config native-gpui/bench.conf.json
   ```

5. Reset the benchmark folders and start it. This deletes `%APPDATA%\ToraBench` and
   `%LOCALAPPDATA%\ToraBench`, as `mem-tour.ps1` does before every run; the real `Tora` folders are not
   touched:

   ```powershell
   Remove-Item -Recurse -Force "$env:APPDATA\ToraBench","$env:LOCALAPPDATA\ToraBench" -ErrorAction Ignore; New-Item -ItemType Directory "$env:APPDATA\ToraBench" | Out-Null; Copy-Item "$env:APPDATA\ToraBenchPristine\tora_library.db" "$env:APPDATA\ToraBench"; Start-Process src-tauri/target/release/tora.exe
   ```

6. The same four points. Open the anime in the **drawer** (select a card, press Space), not the full page:

   ```powershell
   'start','scrolled','5 anime','idle 1 min' | % { Read-Host "Press Enter at: $_"; ./scripts/mem-snapshot.ps1 -Tag "tauri $_" -Csv native-gpui/mem.csv }
   ```

Use the same window size for both. `native-gpui/mem.csv` is gitignored.

## What was easy

- **Layout.** Flexbox with Tailwind-like method names (`flex_col`, `gap`, `rounded`, `border_1`). Tora's
  classes translate almost line by line, colors included.
- **Text and CJK.** Japanese titles, a studio name and a mixed Latin / Japanese paragraph drew and wrapped
  correctly with the default Windows fonts and no setup. Only Japanese was tried.
- **DPI.** Sizes are logical pixels and came out sharp at 150%. Other scales, and moving between monitors,
  were not tried.
- **Standard controls.** The kit's segmented tabs, text input, buttons, icons and scrollbar worked once its
  theme was given Tora's colors.
- **Reusing the engine.** `Database::list_anime_entries` was called as it is; `build_saga` only had to be made
  public.
- **Spring animations.** `SpringConfig::step` is public, so `motion.rs` is about 100 lines. A spring can
  change its target at any moment without a jump, which is what makes quick tab changes look right.

## What fought back

- **Compiler version.** gpui 0.3.0 uses `std::mem::DropGuard`, which this machine's default Rust 1.96.1
  does not have as stable. `rust-toolchain.toml` pins 1.100.1 for this folder only.
- **Documentation.** The API was read from the pinned source. Online examples are for other versions, and
  there are several GPUI families on crates.io (`gpui`, `gpui-pre`, `gpui-fast`) that do not mix.
- **Pictures need your own HTTP client.** `img(url)` loads nothing until the app supplies an `HttpClient`;
  `covers.rs` has one over `reqwest`.
- **Decoded covers are kept forever by default** (limusic D51, still true in 0.3.0's source). `covers.rs`
  has a cache of 96 pictures that drops the oldest from RAM and GPU. That it keeps memory flat on a real
  list was **not measured**.
- **Clips are rectangles.** `overflow_hidden` ignores rounded corners, so a picture pokes out of a rounded
  card. `img` has to be rounded itself; plain backgrounds and gradients on top need the same. And
  `object_fit(Cover)` paints outside its box unless the parent clips.
- **Redraws climb.** A hover, animation or blinking text cursor redraws its view and every view above it.
  Toolbar, grid and drawer are separate cached views for that reason, and a cached view needs a definite
  size. This shapes the whole view tree, so it has to be planned from the start.
- **Gradients take two stops.**
- **No transforms.** An element can't be scaled, and a group can't be scaled at all. Cards are moved by
  position and "scale" on hover by zooming the cover inside its frame.
- **The grid had to be virtualized by hand.** `uniform_list` can't show a card between two places, so the
  sliding cards use their own scroll area (`watchlist.rs`).
- **The saga board is painted by hand** in one `canvas` (`saga.rs`): text placed letter by letter, hit tests,
  fades drawn as a veil of the background. It works well, but it is about 1,000 lines, and none of the
  ready-made elements, tooltips or accessibility come with it.
- **Zooming text.** GPUI keeps a picture of each letter per exact font size, so a smooth zoom drew new ones
  on every frame (up to 19 ms). Font sizes now go in steps while the zoom moves (at most 3.9 ms with 120
  anime), and exact ones are drawn when it stops.
- **A closing panel needs one more frame** after its animation ends, or it stays there invisible and takes
  every click. This happened here and only the tour showed it.
- **HTML synopsis.** Tags are stripped by hand here; bold and links are lost.
- **SQLite "read-only" is not write-free.** Opening a WAL database read-only still creates `-wal` / `-shm`
  files beside it. The loader therefore copies the files and only opens the copy.

## Checked, and not checked

Checked: all screens draw on a snapshot of a real library (screenshots, some taken mid-animation), CDN covers
and banners load, the scripted tour runs. On made-up lists: loading leaves the source folder byte for byte
unchanged (a folder, a folder with rows still in its WAL, and a match lab style snapshot).

Not checked: how the new animations feel by hand (wheel, drag, clicking a saga card), a 120 Hz screen, a
**real saga** (the snapshot has no stored relations, so the boards use real anime with invented links),
memory over time, screen readers, Linux.

Simpler than Tora on purpose: the filter is a plain substring search (Tora's is fuzzy), titles are always
Romaji, there are three sorts, and no grouping, selection, context menu or drag. The saga has no format
filter, legend, hover panel or "load more", and never asks the tracker for missing anime.

## On a Mac

Prepared on Windows by reading the code; **not built on a Mac yet**.

```sh
xcode-select --install        # Command Line Tools, if missing; full Xcode should not be needed
cd native-gpui                # rust-toolchain.toml picks Rust 1.100.1, rustup downloads it
cargo build --release
cargo run --release --example fixture -- /tmp/tora-fixture 600 --distinct   # a made-up list
./target/release/tora-native-gpui --data /tmp/tora-fixture
```

- **Data:** a made-up list as above, or a copy of a match lab snapshot (`.match-lab/snapshots/<name>.db`, not
  in git) passed to `--data`. A snapshot can hold the tracker sign-in token: copy it directly between your own
  computers, never commit or share it.
- **No filename parser.** Anitomy uses C++23 views that Apple's C++ library lacks, so `src-tauri/build.rs`
  leaves it out on macOS (with a warning). `TORA_ANITOMY=1` tries it anyway. The prototype never parses a
  filename; a real Mac version of Tora needs this solved.
- **Shortcuts:** Cmd+Q quits, Cmd+G opens the made-up saga of 120 (F2 needs fn).
- **To look at:** a trackpad sends exact scroll distances, so the grid follows it directly and only a mouse wheel
  glides; two fingers up / down on the saga board zoom, and pinching does nothing yet.
- **Memory:** compare with Tauri on the Mac itself (it uses the system WebKit there, not WebView2). Tora's
  player detection and folder watcher do nothing on macOS.

## Running it

```powershell
native-gpui/target/release/tora-native-gpui.exe --data "<folder with tora_library.db, or a snapshot .db>"
```

There is no default data path. Options are listed at the top of `src/main.rs` (`--tour`, `--open <n>`, `--saga <n>`,
`TORA_FRAME_PROBE=1`, `TORA_COVER_CACHE=<n>`). `cargo run --example fixture -- <empty folder> 600` writes a
made-up list.

In the window: **Saga** in the drawer opens that anime's board (invented links when none are stored, and it
says so), **F2** or **Ctrl+G** opens a made-up one of 120 anime, Esc closes. On the board: wheel zooms, drag pans.
