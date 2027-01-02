# Tora native UI: roadmap

The plan and its state: a box is ticked in the commit that finishes it. **Blocked** marks what is left for a
person: it needs Windows, a signed-in account, or trying by hand.

**State (1 January 2027):** phases 1 to 6 are built and run on the Mac: every screen of the Tauri app is there.
**You tried a real account in it (at phase 3) and it works.** Phases 4 to 6 were only run on made-up data and
public AniList pages. On Windows both apps build, pass their tests and start, and the native one was gone through on a
signed-out copy of a real library ([On Windows](#on-windows)). Next is phase 7, the installers and the switch.
[Decisions to review](#decisions-to-review) and [What to try](#what-to-try), the one queue of what waits for you,
are at the end.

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
- [x] This roadmap and `media-detection.md` in the repo; the recommendation in `native/NOTES.md` updated.
- [x] Spike on the Mac: `tray-icon` on GPUI's event loop, one instance, custom title bar. GPUI can't hide one window, so "hide to tray" closes it and opens it again from state kept outside it, which should also free its graphics memory.
- [x] The same on Windows, in the app itself: title bar, tray, one instance. Dragging and snapping with a real mouse are left to try by hand.
- [x] Mac parsing: Anitomy builds with Apple's compiler (`fix/apple-clang` in the fork, merged into `tora`) and passes the same corpus test as on Windows. Minimum macOS 13.3 (`.cargo/config.toml`).
- [x] Mac app identifier: `io.github.laesx.tora`, and `io.github.laesx.tora.preview` for the preview. Windows keeps `Tora`.

### Phase 1: Engine split (L), lands on master by itself
- [x] Move the engine to `crates/tora-core`; remove Tauri from `logging`, `torrents/mod.rs` and `torrents/client.rs`. WebView parts of `memory.rs` and `tray.rs` stay in `src-tauri`.
- [x] Add `AppCore` and `CoreEvent`; reduce `lib.rs` to wrappers.
- [x] Move the 2.5 s player poll from the webview into the engine.
- [x] Update paths in `build.rs`, `scripts/*`, the release workflow, `bump-version.mjs` and `AGENTS.md`.
- [ ] Try the Tauri app on Windows. It builds, passes its tests and starts. **Blocked: needs you by hand** for playback detection, scrobbling, the library watcher (its worker was changed again in phase 3), sign-in, the tray and a torrent.
- **Done when** the Tauri app behaves as before and all tests pass.

### Phase 2: App shell (M)
- [x] Preview identifier (`ToraPreview` on Windows), Cmd shortcuts and Finder wording on Mac, logging, window state, crash panel instead of a blank window.
- [x] First-run import from an existing Tora folder or a chosen file, read-only on the source. It copies everything, sign-ins included, but **no queued changes**: the other Tora sends those.
- [x] Shared stores, delta updates, toasts, dialogs, menus, the activity toast (library scan and sync progress).
- [x] 6 themes + accents, title language, date / time and score formats.
- [x] Sidebar, sign-in, account menu and switching, Back / Forward, action-based shortcuts.
- [x] Port with tests: `fuzzy`, `sort`, `episodes`, `releases`, `scores`, `seasons`, `dates`, `navigation`.
- [x] A real sign-in and sync: you tried a real account and it works.
- [ ] Switching between two accounts, AniList and MyAnimeList included. **Blocked: needs your accounts.** Seen with made-up accounts and no network.

### Phase 3: Anime list, daily-usable (L)
- [x] Grid, Compact and Table (column resize, reorder, hide, sort).
- [x] Every sort, grouping, fuzzy search with type-to-search, custom lists (create, rename, delete).
- [x] Selection, keyboard navigation, quick menu, drag to status / list, debounced +1 / −1, middle-click play.
- [x] Full drawer: status, progress, score, dates, notes, aliases, folder, episodes and releases, relations.
- [x] Command palette with anime actions.
- [x] Basic settings: Appearance, Tracker, Library folders (and Shortcuts).
- [x] Mac library: shared path helpers, accented names in either Unicode form, the folder watcher (`library/unix_monitor.rs`, `notify` crate, same offline-folder logic), drive space and hidden files. The three scanner tests that failed on the Mac pass.
- [ ] **Checkpoint:** the Windows memory table in `native/NOTES.md`. The native app is measured and gives its memory back, so nothing needs tuning. **Blocked: needs you by hand** for the comparison with the Tauri app on the same library; the commands are in that file.

### Phase 4: Anime page, saga, Now Playing (L)
- [x] Anime page: hero, info, synopsis, characters, staff, recommendations, history, collapsible sections. The cover glides in from the list.
- [ ] Following on that page, with real people you follow. **Blocked: needs your account.** It is built, but signed out it is hidden, so it was never seen with data.
- [x] Saga on real data: walk, expand, load more, formats, hover panel, legend, zoom.
- [x] Now Playing: hero, countdown, manual update, link unmatched file, idle dashboard, banner, and a popup from the menu bar icon (Mac).
- [x] Tray, minimize to tray, start with the computer, Discord, "new episode ready" notifications: built, and their settings and in-app parts were seen on the Mac.
- [x] The tray and notifications outside Tora on Windows.
- [ ] Starting with Windows, Discord, and notifications on the Mac. **Blocked: needs the app's own data folder, a running Discord and a bundled Mac app** (phase 7).
- [x] Mac player detection, **prototype only**, off by default and labelled experimental: see "Mac / Linux media detection" below.
- Detection is off in a new, empty library. An import keeps what the other Tora had.

### Phase 5: Discovery and records (L)
- [x] Seasons: grid, large cards, tag filters, triage keys, not interested. Search.
- [x] Schedule: columns, agenda, filters, breaks, ready to play.
- [x] History: sources, periods, timeline. Stats: heatmap, streaks, charts, backlog.
- [ ] A real import of the AniList activity. **Blocked: needs your account.** The import card, its settings and imported episodes were seen with made-up data only.

### Phase 6: Torrents and remaining settings (M)
- [x] Releases board, release menu, feeds, filter editor, priority tiers, fansubs.
- [x] This computer's torrent app and a remote qBittorrent, path mappings.
- [ ] Both for real. **Blocked: needs you by hand.** Only a stand-in program and a pretend server were used, never a real torrent app or qBittorrent.
- [x] Playback, Torrents, System, Diagnostics (parser, memory, logs), backups, About; the library's files with manual linking.
- [x] Switches that turn Library and Torrents off and hide their tabs and hints, for laptops without a library.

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
- **Phase 4, the prototype** (done, `detection/open_files.rs`): one Mac source that finds video files held open by known players through `libproc`. The tests found a clip in IINA, VLC and QuickTime this way, with no permission prompts and about 1 ms per scan. It has no position or pause, and is labelled experimental in Settings.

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
| Menu bar popup on the Mac (it replaced a small always-on-top window); "new episode ready" notifications | 4 |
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
| Tray and GPUI may not share an event loop | They do, on the Mac and on Windows |
| Text at many zoom sizes caused 17 to 30 ms saga frames on the Mac | Tuned in phase 4: text sizes go in steps while the zoom moves. With the frame probe (`native/src/dev/probe.rs`), 95% of the frames while zooming take 3.6 to 11 ms on the Mac |
| Memory ends up no better than now | Known and accepted. On Windows it stays around 130 MB at most on a real library |

## Critical files

- **Split:** `src-tauri/src/lib.rs`, `logging.rs`, `tray.rs`, `memory.rs`, `torrents/{mod,client}.rs`, `sync/mod.rs` (`SyncEmitter`), `build.rs`, `Cargo.toml`
- **Mac backends:** `library/scanner.rs` (`LibraryMonitorHandle`, `query_drive_space`, drive-letter path helpers), `detection/anisthesia.rs`
- **Reuse from the prototype:** `motion.rs`, `covers.rs`, `saga.rs`, `saga_layout.rs`, `probe.rs`, the grid in `watchlist.rs` (all moved into `native/src` by now)
- **Behavior reference:** `src/lib/*`, `src/app/*`, `src/features/*` and `AGENTS.md`

## Verification

- **Each change:** `cargo test` for `tora-core` and `native`, release build of `native`; `pnpm build` and the Tauri `cargo test` while that app exists.
- **Ported logic:** unit tests with cases taken from the TypeScript behavior (there are no front-end tests today).
- **Navigation, shortcuts, selection:** unit tests of the logic in `native/src/model`. GPUI's headless tests need crates that weren't available offline.
- **Anitomy and matcher:** corpus test and match lab, with no new wrong-anime or unexpected matches.
- **By hand:** each phase is tried on Windows and the Mac, from a list of what to try and what wasn't run.

## Decisions to review

Made without asking while phases 2 to 6 were built. Each one is cheap to change now.

**App and data**
- The crate folder is `native/`, the crate `tora-native` 0.4.0, the app "Tora Preview".
- `--data` refuses the installed Tora's folder.
- The import is only offered on the first run. It copies every account with its sign-in, the remote qBittorrent connection, and player detection and torrent auto-download as they were (your choice, 1 January 2027). Only queued changes and starting with the computer stay behind. So close the other Tora while using this one: both would update the list and download. MyAnimeList's refresh tokens rotate, so once one app renews its sign-in, the other has to sign in again within a month. "Start empty" still starts with both off.
- After a crash the app restarts once and shows a panel; a second crash within 30 s doesn't restart it again.
- View preferences of this computer are in `ui.json`, not in the engine's settings.
- On the Mac closing the window keeps the app running. On Windows and Linux closing quits, unless "close to the tray" is on.

**Look**
- Dates are formatted by the app from the chosen region, with English month names, not by the system.
- Dark text on the accent only for very light accents; hovering darkens the accent.
- Picking a theme uses its own accent. When following the system, light has its own theme and accent, and picking a light theme sets that one.
- Toasts are bottom right, with an Undo button for list edits. A lost connection is told as "AniList can't be reached".
- Back / Forward are in the title bar.
- The list's toolbar takes two lines when narrow, then shortens names and drops counts.
- The poster size slider replaces the fixed column breakpoints; Compact gets more columns on wide windows.

**List**
- One click selects, a double-click opens. With several selected, a bar with "Actions" shows.
- Searching covers every list and keeps the filters. Genres: an anime needs all of the picked ones; formats and airing states: any of them. Picking a smart list switches to All Anime.
- Undo puts entries back exactly as they were, custom lists included (30 steps), and adds a correction to the history. Deleting still asks first.
- The menu closes after +1 / −1.
- A new custom list, a rename or a delete goes to AniList at once and can't be undone.

**Details panel**
- It doesn't dim or block the list, and saves by itself: there is no Save button. It docks only in windows of at least 1300 px.
- A genre there shows every anime of that genre on your list. Related anime open like any other.

**Palette, settings, shortcuts**
- Palette actions are one list that can be filtered, not submenus. "score 8" and "episode 5" edit the picked anime.
- Settings is a sheet with one search over every section.
- A shortcut given to another action is taken from the one that had it, with a notice; Backspace clears one. The defaults are in `native/src/app/keymap.rs`.
- The score format is shown, not changed: it belongs to the tracker account.

**Library on the Mac and Linux** (`tora-core`, so the Tauri app has it too)
- Names are compared in composed Unicode form on every system. `LIBRARY_MATCH_VERSION` wasn't raised, so names with split accents that are already indexed need a Rescan. The match lab gives the same result for every one of its 11,595 files before and after, and, with the snapshot's paths written the Mac way, the same as the last Windows report. (Run on a Mac with the Windows paths as they are, 11 files differ: `Path` doesn't split `G:\…` there.)
- Dot-files and folders hidden in Finder are skipped.
- A library folder that disappears is offline at once and keeps its files; so does an empty one under `/Volumes`, `/mnt` or `/media`, where a disk that isn't mounted leaves its folder behind.
- A renamed folder is recognized by the files in it. Drives are the mounted disk, or "This Mac".
- New dependencies: `notify`, `libc` (not on Windows), `icu_normalizer`; `jiff` in `native` for the calendar.

**Menus and opening an anime**
- The right-click menu's icons are colored, with each status in its own color, like the palette's.
- Enter opens an anime the way Settings says, Space the other way. Space also closes the details or the page.
- Closing an anime's page sends its cover back to its card, if the card is in sight and the page isn't scrolled past its cover.
- Anime that aren't on your list have their own menu.

**Saga**
- A mouse wheel zooms, two fingers on a trackpad pan, a pinch or Cmd + scroll zooms.
- The prototype's `--tour` script is gone; the frame probe replaces it.

**Now Playing, tray, notifications**
- The banner's X hides it for that file only.
- On the Mac a left click on the menu bar icon opens a popup (what plays, its update, three to continue), a right click its menu. On Windows a left click still shows Tora.
- A playing file without an episode number says so instead of counting down.
- Something new playing doesn't switch the tab while Settings or the palette is open.
- When macOS doesn't say which window is in front, the countdown goes on.
- Tora tells things with a toast while it is in front, with a system notification otherwise.
- The mode that never counts down is called "Ask me".
- On the Mac closing the window keeps Tora in the Dock, so there is no "close to the tray" there; "Minimize to the tray" is only on Windows. Hiding to the tray closes the window and opens it again as it was.
- Only a release build with the app's own data folder adds itself to what starts with the computer.

**Seasons, Search, Schedule**
- A click selects and a double-click opens, in Search too. P, W and X work as before. Every group can be collapsed; "Not interested" starts collapsed.
- Seasons and Search share the posters / large cards setting.
- Large cards are two in a row, three only where each gets 640 points.
- A narrow window always shows the schedule as an agenda. ← / → change the week. Country chips only show with more than one country. Aired episodes are dimmed unless your next one is ready.

**History, Stats**
- A click on a row opens that anime's timeline, a click on its cover the details. The newest watch-through comes first. Esc goes back through timeline, search and period.
- The sources are called All, AniList and Tora. The import is a card over the history, and in Settings → Tracker.
- In a narrow window the heatmap shows the newest weeks that fit instead of the whole year.

**Torrents**
- Once a release of an episode was sent, no other release of it is ticked or downloaded by itself. This is in the engine, so the Tauri app changes too: before, automatic downloads could fetch the same episode again from another group.
- Feeds, rules and filters are saved as soon as they change, and edited in dialogs. The third part is called "Rules". Rows are dragged into another order. A filter without a name is named after what it does.
- On the Mac qBittorrent is found by itself; another app has to be chosen.
- The remote address and password leave their fields once saved. Only the server's name is shown after that, since a qui address holds a key. Up to 8 folder mappings.

**Library and Torrents switched off**
- Turning Torrents off also stops automatic downloads.
- Turning the library off only hides files: folders are kept and come back with it. Continue watching then shows what has aired.

**Settings**
- Anime relations keep their name ("Anime relations"). Zoom (80 to 160%, 110% at first) scales the whole interface; Ctrl + plus, minus and 0 do the same. In a window too narrow for it everything gets smaller instead.
- Settings have no subtitles: an explanation waits behind the small (i) beside the name, only a state (a path, a count, what was found) is always visible.
- Dragging an anime only moves it once it was held for a quarter of a second and the board has been on screen for a moment.
- Diagnostics shows memory by part. Its "Live graph" is a window of its own, above the others: memory and frames per second. Frames only count while something moves, and a window in the background draws at most 30 per second.
- The changelog and app updates wait for phase 7; About links to the releases page.

## What to try

Everything that waits for you, old and new, in this order.

### On the Mac

`cd native && cargo run --release`. Start with the first three: they touch your real list or real programs.

1. **Torrents.** Settings → Torrents: pick your torrent app, add your feeds, refresh, send one release and see that it lands in the right folder. Then your remote qBittorrent, if you use one: Test it, the folder mappings, one release. Leave automatic downloads off until that works.
2. **Now Playing.** Turn on player detection (experimental) with the Tauri app closed, play a file in IINA or VLC and let the countdown finish. Check the episode on AniList. Then a file Tora doesn't know, and link it.
3. **Edits against the tracker**: +1, the menu, dragging onto the board, several at once, Undo (Cmd+Z), a new custom list, adding an anime from Seasons. Check them on the site.
4. **With your account**: Following on an anime page; History → import from AniList; pause and resume it. Switching between two accounts, and back.
5. **Feel**: saga of a long series (wheel, trackpad, pinch, + Links), the cover gliding into the anime page, scrolling your real list, the size slider, the three views, dragging table columns.
6. **Seasons and Schedule** on real data: P / W / X, tag filters, "All anime", the week arrows.
7. **Details panel**: dates, notes, other names, folder, episodes of a long series, playing a file, middle-click play.
8. **Palette** (Cmd+S): arrows to both ends of an anime's actions, "score 8", a setting's name.
9. **Settings → Library**: add a real folder, copy a video in, rename a folder, eject an external disk or a network share, link an unknown file. Then turn the library off and on.
10. **Settings → System**: the menu bar icon (left click: the popup, closing it with a second click, Esc or a click elsewhere, also with Tora in the background and on a second display; right click: the menu), start with the computer. Discord. Settings → Shortcuts: change one. Appearance: follow the system and switch macOS to light. About: restore a backup.

### On Windows

Done on 1 January 2027, at 150% on a 4K screen, on a signed-out copy of a real library (1,931 anime, 12,000 files) and
on made-up data: all tests, no console window, maximize and restore, the title bar's areas, a second start (window
minimized, or closed to the tray), the tray's clicks and menu, close and minimize to it, the bar over the list from 860
to 2200 px with a custom list and Alt held, every screen and Settings page, the light theme, season cards, toasts with
Undo (5 seconds), covers gliding in and back, the saga, Open Folder, a notification, added / renamed / deleted files and
a renamed folder, 100% scaling, 60 frames per second while scrolling, memory.

Clicks, keys and the wheel were sent to the window as messages, not with a real mouse and keyboard. So, by hand:

1. **The Tauri app from this branch**, because its engine was moved: playback detection, an episode counted, the library noticing a new file, sign-in, the tray, a torrent.
2. **The native app's window**: drag it, snap it (edges, Win + arrows, the menu over the maximize button), 200% scaling, hold Alt and use Alt+1 to 6: no beep, no window menu.
3. **With your account**: player detection, an episode reaching AniList, a real torrent, starting with Windows (hidden too), Discord.
4. The commands in `native/NOTES.md` for the memory of both apps on the same library.
5. Then the Mac list above.

`fix/apple-clang` and `tora` of the Anitomy fork are still only on the Mac (`~/Code/anitomy`), which the build doesn't need.

### Never tried, by anyone

- Anything on Linux.
- A real torrent app or qBittorrent, Discord, system notifications on the Mac, a real player running for a whole episode.
- Following, a real activity import, switching real accounts, MyAnimeList in the native app.
- Real network shares and ejected disks, the folder choosing dialogs, covers loading again after the connection was lost, screen readers.
- Seen by nobody although built: a saga's "+N more", picking a range of months in the History, relinking a file that was matched wrongly while it plays, "recently aired" on the Now Playing page, the "Ask me" button.
