# Tora native UI: roadmap

The plan and its state: a box is ticked in the commit that finishes it.

## Context

`feat/native-ui` holds a throwaway, read-only GPUI prototype (then `native-gpui/`, now `native/`, about 4,000 lines) of three screens: watchlist grid, anime drawer, saga board. It runs at 60 Hz on Windows and 120 Hz on the Mac, and feels right by hand. The goal is to turn it into the real app and retire the React front-end (about 29,700 lines) and WebView2 / WebKit.

**Decisions made (30 Dec 2026)**

| Topic | Decision |
|---|---|
| Go / no-go | **Go.** This replaces the memory condition in `NOTES.md`. The Mac showed no clear saving once settled (lower peak only). Windows is measured at the first usable build, for tuning |
| Platforms | Windows and Mac together, Linux after parity |
| Design | Same identity (themes, layout, shortcuts), improved where the rewrite makes it cheap |
| Rollout | "Tora Preview" with its own data; replaces the Tauri app at parity |

## What exists today

**Reusable as is:** the Rust engine: database, matcher, sync, trackers, torrents, history, saga graph, about 230 tests.

**In the prototype**

| Piece | State | Still missing |
|---|---|---|
| Poster grid | Virtualized, animated reflow, smooth wheel, hover | selection, keyboard, menu, drag, +1, grouping, Compact and Table views |
| Toolbar | Status tabs with counts, 3 sorts, substring filter | all sorts, fuzzy search, custom lists, sync, view modes |
| Drawer | Read-only, spring open / close | every edit, episodes, relations, settings |
| Saga board | Pan, zoom, story / release order | real walk and refresh, formats, hover panel, legend, pinch |
| Covers | HTTP client, bounded cache | disk cache, tuning |
| Motion, frame probe, scripted tour | Done | reuse as is |

**In React only:** Now Playing, anime page, Seasons, Schedule, Search, History, Stats, Torrents, Settings, palette, sidebar, account menu, back / forward, themes, updates, changelog.

**Blocks a real app**
- The engine crate depends on Tauri, and `lib.rs` (2,574 lines) holds logic no other front-end can call: playback polling, scrobbling, sign-in listener, playing files, startup.
- Mac: folders aren't watched, players aren't detected, drive space reads 0.
- GPUI has no tray, single instance, autostart or updater.

## Target structure

```text
crates/tora-core/   engine, no UI dependency (from src-tauri/src, with cpp/, vendor/, fixtures/, match lab)
src-tauri/          current app: thin command wrappers over tora-core, until it is removed
native/             the GPUI app (from native-gpui/), own lockfile and Rust 1.100.1 pin, as now
  src/app/          shell, navigation, actions + keymap, tray, updater
  src/model/        pure logic ported from TypeScript, unit-tested
  src/store/        shared state entities (list, settings, tracker, session) fed by core events
  src/ui/           theme, motion, covers, shared components
  src/features/     one folder per screen, same names as src/features/
```

- **`AppCore`** in `tora-core` takes over `AppState` and the logic behind the 97 commands. Tauri commands become one-line calls, so both apps run the same code.
- **`CoreEvent`**, a typed enum handed to a callback (synchronous and in order, so an event never arrives after the result of the command that caused it), replaces the string events. The Tauri shell maps it to today's event names and payloads.
- **Views:** each region is its own cached view with a definite size (a redraw climbs to every ancestor). Database and network work never runs on the UI thread.
- **Kit first:** use `gpui-component` for table, command list, menus, dialogs, date picker, charts, settings, HTML text and notifications. Hand-build only the poster grid, saga and progress bar.

## Roadmap

Every phase ends in a build you can try on both systems. Sizes are relative.

### Phase 0: Groundwork (S)
- [x] Merge the updated master into `feat/native-ui`.
- [x] This roadmap and `media-detection.md` in the repo; the recommendation in `native-gpui/NOTES.md` updated.
- [x] Spike on the Mac (`native/examples/shell_spike.rs`): `tray-icon` on GPUI's event loop, one instance, custom title bar. GPUI can't hide one window, so "hide to tray" closes it and opens it again from state kept outside it, which should also free its graphics memory.
- [ ] The same spike on Windows, by hand.
- [x] Mac parsing: Anitomy builds with Apple's compiler (`fix/apple-clang` in the fork, merged into `tora`) and passes the same corpus test as on Windows. Minimum macOS 13.3 (`.cargo/config.toml`).
- [x] Mac app identifier: `io.github.laesx.tora`, and `io.github.laesx.tora.preview` for the preview. Windows keeps `Tora`.

### Phase 1: Engine split (L), lands on master by itself
- [x] Move the engine to `crates/tora-core`; remove Tauri from `logging`, `torrents/mod.rs` and `torrents/client.rs`. WebView parts of `memory.rs` and `tray.rs` stay in `src-tauri`.
- [x] Add `AppCore` and `CoreEvent`; reduce `lib.rs` to wrappers.
- [x] Move the 2.5 s player poll from the webview into the engine.
- [x] Update paths in `build.rs`, `scripts/*`, the release workflow, `bump-version.mjs` and `AGENTS.md`.
- [ ] Try the Tauri app on Windows: nothing of the split has been built there yet.
- **Done when** the Tauri app behaves as before and all tests pass.

### Phase 2: App shell (M)
- [ ] Preview identifier (`ToraPreview` on Windows), Cmd shortcuts and Finder wording on Mac, logging, window state, crash panel instead of a blank window.
- [ ] First-run import from an existing Tora folder or a chosen file, read-only on the source. It copies **no sign-in and no queued changes**: MyAnimeList refresh tokens rotate, so sharing one could sign the other app out, and queued edits would be sent twice.
- [ ] Shared stores, delta updates, toasts, dialogs, menus, the activity toast (library scan and sync progress).
- [ ] 6 themes + accents, title language, date / time and score formats.
- [ ] Sidebar, sign-in, account menu and switching, Back / Forward, action-based shortcuts.
- [ ] Port with tests: `fuzzy`, `sort`, `episodes`, `releases`, `scores`, `seasons`, `dates`, `navigation`.

### Phase 3: Anime list, daily-usable (L)
- [ ] Grid, Compact and Table (column resize, reorder, hide, sort).
- [ ] Every sort, grouping, fuzzy search with type-to-search, custom lists (create, rename, delete).
- [ ] Selection, keyboard navigation, quick menu, drag to status / list, debounced +1 / −1, middle-click play.
- [ ] Full drawer: status, progress, score, dates, notes, aliases, folder, episodes and releases, relations.
- [ ] Command palette with anime actions.
- [ ] Basic settings: Appearance, Tracker, Library folders.
- [ ] Mac library: shared path helpers (today some code looks for `\` and would leave a removed folder's episodes listed; decomposed accented names don't match; three scanner tests with `C:\` paths fail on the Mac until then), then the folder watcher (`notify` crate, reusing the offline-folder logic), drive space and hidden files.
- **Checkpoint:** the Windows memory table in `native-gpui/NOTES.md` gets filled in by hand; tune covers and caches from it.

### Phase 4: Anime page, saga, Now Playing (L)
- [ ] Anime page: hero, info, synopsis, characters, staff, recommendations, following, history, collapsible sections.
- [ ] Saga on real data: walk, expand, load more, formats, hover panel, legend, pinch zoom.
- [ ] Now Playing: hero, countdown, manual update, link unmatched file, idle dashboard, banner.
- [ ] Tray, close / minimize to tray, autostart, Discord, notifications.
- [ ] Mac player detection, **prototype only**: see "Mac / Linux media detection" below.
- Detection is off by default in the preview, so two running apps never both scrobble.

### Phase 5: Discovery and records (L)
- [ ] Seasons: grid, extended cards, tag filters, triage keys, not interested. Search.
- [ ] Schedule: columns, agenda, filters, breaks, ready to play.
- [ ] History: sources, periods, timeline, AniList import. Stats: heatmap, streaks, charts, backlog.

### Phase 6: Torrents and remaining settings (M)
- [ ] Releases board, release menu, feeds, filter editor, priority tiers, fansubs.
- [ ] Local app and remote qBittorrent, path mappings.
- [ ] Playback, Torrents, System, Diagnostics (parser, memory, logs), backups, About.
- [ ] Switches that turn Library and Torrents off and hide their tabs and hints, for laptops without a library.

### Phase 7: Release and switch (M)
- [ ] Windows installer and signed Mac app, built in CI. Mac signing needs an Apple Developer account.
- [ ] Updater that keeps reading `latest.json` with the current signing key, plus changelog and update prompt.
- [ ] Upgrade path from the Tauri app: same `Tora` data folder, installer replaces the old one. Test on a copy first.
- [ ] Parity list fully checked, then remove `src/`, `src-tauri/` and the Node toolchain; rewrite `AGENTS.md`.

### Phase 8: Linux (M)
- [ ] Folder watcher, packaging, tray and Wayland checks. Detection comes from its own project (below).

## Mac / Linux media detection: its own project

The real feature stays **out of this roadmap** and follows `media-detection.md`, whose macOS assumptions were tested in December 2026. This port only builds what lets it slot in later:

- **Phase 1, the seam:** a `PlaybackSource` trait in `tora-core` that reports player, file path or title, and optionally position, length and pause. Windows Anisthesia becomes its first source. Countdown, matching and scrobbling don't know which source is behind it.
- **Phase 4, the prototype:** one Mac source that finds video files held open by known players through `libproc`. The tests found a clip in IINA, VLC and QuickTime this way, with no permission prompts and about 1 ms per scan. It has no position or pause, and is labelled experimental in Settings.

**Left for that project:** the IINA / mpv socket (exact position), macOS Now Playing through `osascript`, updating by watched percentage, browser streaming, Linux `/proc` and MPRIS, media servers. Still untested there: Infuse, Stremio, files on network shares, pause reporting.

## Upgrades, built with their screen

| Upgrade | Phase |
|---|---|
| Playback detection that doesn't depend on a visible window | 1 |
| Rebindable shortcuts, follow system light / dark, reopen where you left off | 2 |
| Drawer can dock as a side panel on wide windows and follow the arrow keys | 3 |
| Undo for list edits, bulk ones included | 3 |
| Combined filters (genre, year, format, score, on disk) saved as smart lists; poster size slider | 3 |
| Palette edits directly ("score 8", "episode 5") and searches settings | 3, 6 |
| Cover glides from the list into the anime page | 4 |
| Small always-on-top Now Playing window; "new episode ready" notifications | 4 |
| Screen reader support through the kit's AccessKit roles | every phase |

**Not carried over:** browser guards, WebView2 crash recovery, accelerator key handling and the low-memory target. They only exist because of the webview.

## Rules during the port

- New features go to the native app; the Tauri app gets fixes only, after Phase 1.
- GPUI stays pinned at 0.3.0 and the kit at 1.0.0; upgrades are separate commits.
- The preview never writes to the real `Tora` folder. Agents never touch app data folders.
- No subagents. One commit or small series per checkbox group.

## Main risks

| Risk | Handling |
|---|---|
| Phase 1 touches everything and conflicts with work on master | Do it first, in one go, with no feature work beside it |
| Tray and GPUI may not share an event loop | They do on the Mac (phase 0 spike); Windows still to try |
| Text at many zoom sizes caused 17 to 30 ms saga frames on the Mac | Tune in Phase 4 with the existing `--tour` |
| Memory ends up no better than now | Known and accepted; measured in Phase 3 |

## Critical files

- **Split:** `src-tauri/src/lib.rs`, `logging.rs`, `tray.rs`, `memory.rs`, `torrents/{mod,client}.rs`, `sync/mod.rs` (`SyncEmitter`), `build.rs`, `Cargo.toml`
- **Mac backends:** `library/scanner.rs` (`LibraryMonitorHandle`, `query_drive_space`, drive-letter path helpers), `detection/anisthesia.rs`
- **Reuse from the prototype:** `motion.rs`, `covers.rs`, `saga.rs`, `saga_layout.rs`, `probe.rs`, `tour.rs`, the grid in `watchlist.rs`
- **Behavior reference:** `src/lib/*`, `src/app/*`, `src/features/*` and `AGENTS.md`

## Verification

- **Each change:** `cargo test` for `tora-core` and `native`, release build of `native`; `pnpm build` and the Tauri `cargo test` while that app exists.
- **Ported logic:** unit tests with cases taken from the TypeScript behavior (there are no front-end tests today).
- **Navigation, shortcuts, selection:** GPUI headless tests.
- **Anitomy and matcher:** corpus test and match lab, with no new wrong-anime or unexpected matches.
- **By hand:** each phase is tried on Windows and the Mac, from a list of what to try and what wasn't run.
