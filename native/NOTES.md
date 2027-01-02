# GPUI: findings and measurements

What was learned from the prototype (three read-only screens, December 2026) that decided the native app, and how to
measure its memory. The app itself is described in `AGENTS.md` (section 1d) and planned in
`docs/native-ui-roadmap.md`.

**The app has moved on from the prototype**: "prototype" below is that throwaway version, then in `native-gpui/`. Its
scripted tour is gone, so `--tour`, `--open` and `--saga` don't exist any more; the frame probe (`src/dev/probe.rs`) is what
measures frames now.

## Decision: go (30 December 2026)

The port goes ahead, planned in `docs/native-ui-roadmap.md`: for how it feels, the lower memory peaks and running
on every system. The memory condition below no longer decides it; Windows is still to be measured, for tuning.
What follows is the recommendation as it stood before that.

### The recommendation then: conditional go

GPUI can draw these screens well, the hardest one included (the saga board, which pans and zooms), and
nothing met here rules it out. Two things have to be true
before a port starts:

1. **The memory numbers below show a clear gain.** The Windows table is still empty, and RAM is
   half the reason to do this. On the Mac there is no clear gain ("The Tauri build on the Mac").
   limusic, a similar app, measured about 2.5x less than its Tauri version (its D1); that was
   WebKitGTK on Linux, not WebView2.
2. **The engine is split from the Tauri app.** `tora_lib` depends on `tauri`, so this prototype's
   lockfile carries `tauri`, `wry` and, for Linux, `webkit2gtk`. Six of its files use Tauri (`lib.rs`,
   `logging.rs`, `memory.rs`, `tray.rs`, `torrents/mod.rs`, `torrents/client.rs`), and `lib.rs` holds the
   commands and background loops. Any native front-end needs this split, Rune included.

If the gain is small, the answer is **no-go**: the current front-end is about 29,000 lines of TypeScript
in 143 files, all of it to be rewritten. The first two screens here took about 1,700 lines of Rust.

**Linux is not proven by this prototype.** It was only built and run on Windows and macOS. `gpui_platform` has a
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
- 120 Hz was tested on a Mac only (below, "On a Mac").
- GPUI draws a window that isn't the active one at 30 fps (`inactive_frame_interval`). The tour turns that
  off, or a run in the background looks twice as slow as it is.

### Memory

**To be filled in on Windows** from the commands below, with both apps on the same library (private working set, MB):

| Point | Native app | Tauri release build |
|---|---|---|
| After start | 69 | |
| After scrolling the whole list | 612 | |
| After opening 5 anime | 618 | |
| 1 minute idle | 610 | |

**These numbers are from before a leak was fixed (2 January 2027):** a cover that finished loading after it was scrolled
past was never drawn, so `CoverCache` never counted or dropped it. Scrolling with the wheel doesn't show it, dragging
the scrollbar does. Downloads also had no limit. Now `ui/downloads.rs` queues them and only covers on screen are
decoded. Dragging through all 1,931 anime in 4 s, no covers on disk, private working set:

| | Before | After |
|---|---|---|
| After the drag | 688 MB | 81 MB |
| Connections open | 906 | 12 to 13 |
| The covers on screen at the end | among the last | after about 0.25 s |
| Saved to disk | all at once | all, in the background |

With all of them on disk: 120 to 166 MB after one drag. 17 passes over the whole list in a row stay between 138 and 221 MB,
committed memory level at 350 to 400 MB, and 178 MB when idle after that: freed memory the heap keeps, not pictures.
Re-encoding covers would not help memory (a decoded one takes 300 KB whatever the file was), only disk space.

Since phase 2 the native app runs the whole engine (matcher index, library watcher, sync), so the totals can be
compared directly; only player detection is off in it. Video memory is not in these numbers (Task Manager, Details,
"Dedicated GPU memory" shows it).

The native app alone, on a signed-out copy of a real library (1,931 anime, 12,000 files; 1 January 2027, 1320 x 860 at
150%; private working set / committed, MB):

| Point | Private | Committed |
|---|---|---|
| After start | 72 | 207 |
| After scrolling the whole list | 114 | 294 |
| After four seasons as well | 129 | 309 |
| After opening 8 anime as well | 130 | 330 |
| 1 minute idle | 122 | 313 |
| Closed to the tray | 72 | 250 |
| Opened again | 89 | 317 |

In use on the user's own PC, the app settles at about 130 MB after running for a while and a hibernation (2 January 2027).
Settings → Diagnostics → Memory shows what it is made of (`model/memory.rs`), "Live graph" follows it over time.

More scrolling and two more seasons ended at 129 MB again, so it doesn't pile up. What is freed goes back to the system: the
Mac's own allocator (`app/alloc.rs`) isn't needed here. Scrolling that list drew 60 frames per second, none late, about
1 ms of CPU each.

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

2. Build the native app and start it on its own copy (it writes to its data folder):

   ```powershell
   cargo +1.100.1 build --release --manifest-path native/Cargo.toml
   ```

   ```powershell
   Remove-Item -Recurse -Force "$env:APPDATA\ToraBenchNative" -ErrorAction Ignore; Copy-Item -Recurse "$env:APPDATA\ToraBenchPristine" "$env:APPDATA\ToraBenchNative"; Start-Process native/target/release/tora-native.exe -ArgumentList '--data', "`"$env:APPDATA\ToraBenchNative`""
   ```

3. In the same terminal. It waits for Enter at each point: after start, after scrolling **All Anime** to the
   end, after opening and closing 5 anime, after 1 idle minute:

   ```powershell
   'start','scrolled','5 anime','idle 1 min' | % { Read-Host "Press Enter at: $_"; ./scripts/mem-snapshot.ps1 -Name tora-native -Tag "native $_" -Csv native/mem.csv }
   ```

4. Close it. Build Tora under the benchmark identifier, so it never opens the real library:

   ```powershell
   pnpm tauri build --no-bundle --config native/bench.conf.json
   ```

5. Reset the benchmark folders and start it. This deletes `%APPDATA%\ToraBench` and
   `%LOCALAPPDATA%\ToraBench`, as `mem-tour.ps1` does before every run; the real `Tora` folders are not
   touched:

   ```powershell
   Remove-Item -Recurse -Force "$env:APPDATA\ToraBench","$env:LOCALAPPDATA\ToraBench" -ErrorAction Ignore; New-Item -ItemType Directory "$env:APPDATA\ToraBench" | Out-Null; Copy-Item "$env:APPDATA\ToraBenchPristine\tora_library.db" "$env:APPDATA\ToraBench"; Start-Process src-tauri/target/release/tora.exe
   ```

6. The same four points. Open the anime in the **drawer** (select a card, press Space), not the full page:

   ```powershell
   'start','scrolled','5 anime','idle 1 min' | % { Read-Host "Press Enter at: $_"; ./scripts/mem-snapshot.ps1 -Tag "tauri $_" -Csv native/mem.csv }
   ```

Use the same window size for both. `native/mem.csv` is gitignored.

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
  has one bounded cache that drops the oldest from RAM and GPU. That it keeps memory flat on a real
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

Not checked: how the new animations feel by hand on Windows (wheel, drag, clicking a saga card), a 120 Hz
screen on Windows, screen readers, Linux.

Simpler than Tora on purpose: the filter is a plain substring search (Tora's is fuzzy), titles are always
Romaji, there are three sorts, and no grouping, selection, context menu or drag. The saga has no format
filter, legend, hover panel or "load more", and never asks the tracker for missing anime.

## On a Mac

Built and run on 30 December 2026: MacBook Pro, M1 Max, 32 GB, macOS 27.3.1, built-in 120 Hz screen, on battery.
**It compiled and ran with no source changes.**

```sh
xcode-select --install        # Command Line Tools, if missing; full Xcode should not be needed
cd native                     # rust-toolchain.toml picks Rust 1.100.1, rustup downloads it
cargo build --release
cargo run --release --example fixture -- /tmp/tora-fixture 600 --distinct   # a made-up list
./target/release/tora-native --data /tmp/tora-fixture
```

- **Data:** a made-up list as above, or a copy of a match lab snapshot (`.match-lab/snapshots/<name>.db`, not
  in git) passed to `--data`. A snapshot can hold the tracker sign-in token: copy it directly between your own
  computers, never commit or share it.
- **Filename parser:** builds and passes its corpus test here since 31 December 2026 (it was left out of the
  measurements below; the prototype never parses a filename).
- **To look at:** a trackpad sends exact scroll distances, so the grid follows it directly and only a mouse wheel
  glides; two fingers up / down on the saga board zoom, and pinching does nothing yet.
- **Memory:** compare with Tauri on the Mac itself (it uses the system WebKit there, not WebView2). Tora's
  player detection and folder watcher do nothing on macOS.

### Build on the Mac

- `cargo build --release` from nothing (sources downloaded too): 160 s. The binary is 36.4 MB (36,396,240 bytes).
- Rust 1.100.1 through rustup's minimal profile and the Command Line Tools were enough. The Metal compiler was
  not installed, so `runtime_shaders` is doing its job.
- Warnings only: one about Anitomy (gone since), two in Anisthesia, and unused code in the engine whose callers
  are Windows only (`scanner.rs`, `memory.rs`, `db/mod.rs`).
- At startup GPUI warns that `gpui-kit-font-that-is-not-installed` has no font. Text draws correctly, Japanese in
  the drawer included.

### On screen

- Text, covers, icons, the drawer and the saga board all draw, sharp at 2x. Reading the 1,919 entries took 156 to
  189 ms.
- **A window started behind others shows an empty grid until it is uncovered.** Cards fade in from nothing, and
  GPUI stops drawing frames while macOS says the window is covered. It is right again once visible. Keep the tour's
  window uncovered, or it measures nothing.
- Started from a terminal the binary has no app identity (no bundle), so macOS may leave it behind other windows.

### Frame times at 120 Hz

`--tour --tour-quit` on the match lab snapshot (1,919 entries, real covers), 1400 x 900 at 2x, one run, CPU
milliseconds as above. The window was in front throughout.

| Phase | p50 / p95 / max | Over 8.3 ms | Frame to frame p50 / p95 | Late |
|---|---|---|---|---|
| Hover sweep over cards | 1.98 / 2.94 / 4.55 | 0 of 372 | 8.34 / 10.32 | 6 |
| Scroll, 90 wheel notches (smoothed) | 1.84 / 3.49 / 7.41 | 0 of 598 | 8.38 / 10.71 | 6 |
| Reflow: tab and sort changes | 2.20 / 3.60 / 10.09 | 5 of 755 | 8.32 / 10.15 | 3 |
| Drawer opened and closed 4 times | 1.48 / 2.80 / 7.66 | 0 of 596 | 8.38 / 10.24 | 10 |
| Saga of 40: zoom by wheel | 2.06 / 7.05 / 30.48 | 13 of 434 | 8.29 / 12.02 | 21 |
| Saga of 40: pan | 2.17 / 3.16 / 7.23 | 0 of 160 | 8.33 / 16.91 | 12 |
| Saga of 40: story / release order | 2.12 / 3.72 / 6.32 | 0 of 303 | 8.31 / 9.93 | 1 |
| Saga of 120: fit to window | 4.12 / 10.58 / 17.02 | 5 of 52 | 8.27 / 14.60 | 5 |
| Saga of 120: zoom by wheel | 2.93 / 4.98 / 17.08 | 9 of 464 | 8.32 / 10.38 | 11 |
| Saga of 120: pan | 3.49 / 4.16 / 10.68 | 1 of 160 | 8.33 / 16.72 | 16 |
| Saga of 120: story / release order | 3.19 / 3.96 / 4.53 | 0 of 321 | 8.32 / 8.53 | 2 |

- **It runs at 120 Hz**: the median gap was 8.24 to 8.38 ms in every phase, startup included.
- A median frame costs 1.2 to 2.2 times the CPU time measured on the Windows PC, and nearly 4 times in the drawer.
- What misses frames is mostly zooming and fitting the saga. The worst, 30 ms, came while zooming the saga of 40 and
  was there again in a second run; drawing letters at new sizes is the likely cause (see "Zooming text" above), not
  confirmed.
- The tour moves the pointer every 8 ms or a little more, so some late frames in the pans may be the script, not GPUI.

### Memory on the Mac

`footprint`, which reports the number Activity Monitor shows as Memory. It includes graphics memory (shared with the
RAM here), so it can't be compared with the Windows figures above. This table is the prototype alone.

| Point | MB |
|---|---|
| After start, Watching tab | 130 to 150 |
| All Anime scrolled to the end (1,919 entries) | 259 |
| Then the saga of 120 open, fitted, zoomed | 358 |
| Tour: saga of 120 open | 352 to 376 (peak) |
| Tour: one minute after closing it, untouched | 286 |
| Used by hand for a few minutes, then untouched for a minute | 307 (peak 415) |
| The same window after three more rounds of opening and closing the saga | 284 |

- **It goes back down, but only part of the way**: the tour's window fell from 342 to 289 MB within seconds of the
  saga closing, then stayed flat at 286 with no CPU used. It does not return to the start value.
- **No sign of a leak**: opening the saga again and again did not raise the settled value.
- In the tour's window at 286 MB, 100 MB was live heap (the grid's cache of 96 covers and up to 48 MB of downloads are
  the big bounded ones), 76 MB was free memory the allocator had not given back, and 59 MB was the window's own
  surfaces, there from the start.

**A long session (1 January 2027).** The app in use had grown to 512 MB: about 300 decoded covers (100 MB) and 23
banners (69 MB), because every screen had its own cache and none was ever emptied; the same pictures again as textures
(86 MB); up to 48 MB of downloaded files; the window's three screen buffers (81 MB); the rest freed memory macOS's
allocator kept. Now there is one cache of 32 MB, downloads are on disk, and big blocks bypass the allocator
(`malloc_zone_pressure_relief` gave nothing back). The same scripted session, release build, 1700 x 1000 at 2x:

| Step | Before | After |
|---|---|---|
| Started | 223 MB | 214 MB |
| Four seasons scrolled | 411 MB | 209 MB |
| Eight anime opened | 475 MB | 220 MB |
| Back on the list | 596 MB | 241 MB |

"Before" had allocation logging on, which adds some. The screen buffers (79 to 81 MB here) depend only on the window's
size. A decoded picture is in memory twice, as bytes and as a texture: GPUI needs the bytes for its size, so they can't
be dropped after the upload.

### The Tauri build on the Mac

Tora 0.9.0, release build from this branch with the `ToraBench` identifier, on a signed-out copy of the same snapshot,
in the same 1400x900 window. `footprint` of the core plus the three WebKit processes macOS attributes to it
(WebContent, GPU, Networking), in MB. One run.

| Point | Core | WebKit | Total | Prototype |
|---|---|---|---|---|
| Start, settled (after 36 s) | 73 | 139 | 212 | 130 to 150 |
| All Anime scrolled to the end, right after | 78 | 577 | 656 | 259 |
| The same, 8 s later | 78 | 241 | 319 | not read |
| 5 anime opened in the drawer, then a minute untouched | 80 | 244 | 324 | no like-for-like reading |

- **No clear gain once settled.** By the rule above (compare with the total minus the core), the prototype's 130 to 150
  and 259 MB stand against WebKit's 139 and 241 MB. The totals are lower by 60 to 80 MB, about the size of the core,
  whose work (matcher index, library watcher, sync, player detection) the prototype does not do.
- **Adding the core back overstates a full native app** by an unknown amount: both processes carry a window, the list
  and the system frameworks.
- **WebKit's peak is much higher**: 656 MB just after a fast scroll, back to 319 within 8 s. The prototype read 259 MB
  within seconds of the same scroll, but its own peak during the scroll was not sampled.
- Not measured: the saga in Tora (the screen locked first), and a second run of either.
- WebKit is not WebView2, so this does not settle the Windows question.
- To build it here: `tauri build --no-bundle --ignore-version-mismatches`, because the npm-installed `@tauri-apps`
  packages are a minor version ahead of the Rust crates.

### Trackpad

Tried by hand by the project's owner: **"all felt amazing"**, scrolling the grid and zooming and panning the saga board
included. How it works, from the code:

- Grid: exact trackpad distances go straight to GPUI's scroll container, without the wheel's glide.
- Saga board: each event zooms when it is more vertical than horizontal and pans sideways otherwise, so a diagonal
  swipe can switch between the two. macOS keeps sending scroll events after a flick, so the zoom should coast on.
- Pinch: GPUI already delivers it on macOS (`PinchEvent`, `on_pinch`); only a handler in `saga.rs` is missing.
- Esc closes the drawer and the saga, Cmd+G opens the saga. Esc did not close the saga after "Fit to window" was
  pressed through the accessibility API (twice); no such problem was reported with real clicks.
- The one flaw seen: the gray on-disk strip of the cards had hairline breaks, one box per episode, each rounded to
  whole pixels on its own. Fixed by drawing one box per run of episodes.

## Running it

Without options it uses its own data folder ("Tora Preview") and offers to import the list of an installed Tora, which
it only reads. Options are at the top of `src/main.rs` (`--data <folder>`, `TORA_FRAME_PROBE=1`, `TORA_LOG=<level>`).
`cargo run --example fixture -- <new folder> 600` writes a made-up list.
