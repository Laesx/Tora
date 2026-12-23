# GPUI prototype: findings

Two Tora screens (watchlist poster grid, read-only anime drawer) in GPUI, to judge it for a native
front-end: Linux support, and less RAM than WebView2. Throwaway code, not a port. December 2026.

## Recommendation: conditional go

GPUI can draw these two screens well, and nothing met here rules it out. Two things have to be true
before a port starts:

1. **The memory numbers below show a clear gain.** They are still empty, and RAM is half the reason to
   do this. limusic, a similar app, measured about 2.5x less than its Tauri version (its D1); that was
   WebKitGTK on Linux, not WebView2.
2. **The engine is split from the Tauri app.** `tora_lib` depends on `tauri`, so this prototype's
   lockfile carries `tauri`, `wry` and, for Linux, `webkit2gtk`. Six of its files use Tauri (`lib.rs`,
   `logging.rs`, `memory.rs`, `tray.rs`, `torrents/mod.rs`, `torrents/client.rs`), and `lib.rs` holds the
   commands and background loops. Any native front-end needs this split, Rune included.

If the gain is small, the answer is **no-go**: the current front-end is about 29,000 lines of TypeScript
in 143 files, all of it to be rewritten. The two screens here took about 1,700 lines of Rust.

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
milliseconds. One run of `--tour` each: 600 made-up entries, only 4 distinct covers, 150% scaling,
RTX 3080 Ti. A 60 Hz frame is 16.7 ms.

| Phase | Cached views p50 / p95 / max | Without view caching p50 / p95 / max |
|---|---|---|
| Hover sweep over cards | 0.95 / 1.23 / 2.05 | 1.31 / 1.68 / 3.36 |
| Scroll, 225 cards to the end | 1.20 / 1.89 / 2.02 | 1.00 / 1.75 / 2.10 |
| Drawer opened and closed 5 times | 0.53 / 0.97 / 2.19 | 1.72 / 2.71 / 11.32 |

- **Hover** redraws the whole grid view on every change (311 frames, 311 grid renders), about 1 ms each.
  The rows on screen are all that is built, so list length does not matter.
- **The drawer's slide** is where caching pays: 0 grid renders with cached views, 87 without.
- Scroll gains nothing from caching, as limusic found (D42). An earlier cached run had maxima of 25 ms
  (scroll) and 37 ms (drawer); the cause was not found, so treat the maxima as unsettled.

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
- **Virtualized grid.** `uniform_list` over rows of cards; only the column rules had to be ported.
- **Text and CJK.** Japanese titles, a studio name and a mixed Latin / Japanese paragraph drew and wrapped
  correctly with the default Windows fonts and no setup. Only Japanese was tried.
- **DPI.** Sizes are logical pixels and came out sharp at 150%. Other scales, and moving between monitors,
  were not tried.
- **Standard controls.** The kit's segmented tabs, text input, buttons, icons and scrollbar worked once its
  theme was given Tora's colors.
- **Reusing the engine.** `Database::list_anime_entries` was called as it is.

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
- **Gradients take two stops**, and only layout and opacity animate (no transforms). The slide animates the
  panel's `right`.
- **HTML synopsis.** Tags are stripped by hand here; bold and links are lost.
- **SQLite "read-only" is not write-free.** Opening a WAL database read-only still creates `-wal` / `-shm`
  files beside it. The loader therefore copies the files and only opens the copy.

## Checked, and not checked

Checked on made-up lists only: both screens draw (screenshots), CDN covers load, the scripted tour runs, and
loading leaves the source folder byte for byte unchanged (a folder, a folder with rows still in its WAL, and
a match lab style snapshot).

Not checked: a real library, a banner picture (the made-up list has none), how the slide and hover feel by
eye, clicking / Esc / tabs / typing in the filter by hand, screen readers, Linux.

Simpler than Tora on purpose: the filter is a plain substring search (Tora's is fuzzy), titles are always
Romaji, and there is no sorting, grouping, selection, context menu or drag.

## Running it

```powershell
native-gpui/target/release/tora-native-gpui.exe --data "<folder with tora_library.db, or a snapshot .db>"
```

There is no default data path. Options are listed at the top of `src/main.rs` (`--tour`, `--open <n>`,
`TORA_FRAME_PROBE=1`, `TORA_COVER_CACHE=<n>`). `cargo run --example fixture -- <empty folder> 600` writes a
made-up list.
