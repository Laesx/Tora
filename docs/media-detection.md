# Media detection on macOS and Linux

What was found out on 24 December 2026, before any code. It is its own project, separate from the native UI port
(`native-ui-roadmap.md`), which only added the seam (`PlaybackSource`, `detection/source.rs`) and an experimental
open-files source for macOS (`detection/open_files.rs`, off by default in the preview: path only, no position or pause). "Tested" means tried on macOS 27.3 with IINA, VLC and QuickTime; everything about Linux is from reading.

## Sources

Only "what is playing" depends on the system: the matcher, countdown and scrobbling take a file path or a title from
any source. Several sources can describe the same playback; the one that knows the position wins.

| Source | System | Gives | Needs | State |
|---|---|---|---|---|
| Files held open by known players (`libproc`) | macOS | path | nothing, no prompts | Tested: a clip found in IINA, VLC and QuickTime, about 1 ms per scan |
| Files held open by known players (`/proc`) | Linux | path | not readable from inside a Flatpak | Not tried |
| mpv IPC socket | macOS, Linux | path, position, length, pause | the player started with a socket. Tora can do that for files it opens itself, IINA included, without `mpv.conf` edits | Works with IINA |
| Now Playing, through Apple's `osascript` | macOS | title, length, position | undocumented, so only ever an extra | Tested: VLC, and a video in a browser |
| MPRIS | Linux | path, position, pause, change events | nothing | Not tried |

Open files alone match what Tora has on Windows today: a path, no position, no pause.

**Not planned:** AppleScript per player and the Accessibility API. Both ask for permission and add nothing the sources
above don't give.

**Not tested:** Infuse, Stremio, files on network shares, how Now Playing reports a pause.

## Things that must be right around it

- The poll can't run on a webview timer: macOS slows it when a fullscreen player covers the window. It runs in the
  engine since phase 1 of the native UI roadmap.
- On Wayland no app can read another's window titles or which one is focused, so "count only while the player is in
  focus" can't work there.
- Accented file names can arrive decomposed on macOS; paths are compared after normalizing.

## What it makes possible

- Updating at a watched percentage (say 80%) wherever the position is known, instead of a fixed delay. mpv on Windows
  could follow.
- Browser streaming through Now Playing, without code per site. Off by default, and only for titles that match the
  user's list.
- Media servers (Plex, Jellyfin, Kodi), on every system: separate work.

## How others do it

- **[Hachidori](https://github.com/Atelier-Shiori/hachidori)** (macOS, last updated 2022): runs `lsof` for each running
  player, AppleScript for VLC, browsers through AppleScript.
- **[Trackma](https://github.com/z411/trackma)** (Python): `lsof` limited to the library folders on macOS, inotify with
  `/proc` and MPRIS on Linux. Its macOS support needs a library, which Tora's must not.
- **[Kotora](https://github.com/hanami117/kotora)** (Rust, GPL-3, so code can be borrowed with credit): `libproc` and
  `/proc` directly, mpv socket, MPRIS. The closest to this design; its VLC part says it was never checked on a real VLC.
