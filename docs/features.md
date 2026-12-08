# Amberol Plus Features

Amberol Plus is a fork of [GNOME Amberol](https://gitlab.gnome.org/World/amberol) focused on fast startup, large music library usability, and lightweight native packaging.

## 1. Instant Playlist Persistence & Auto-Restore

- **Metadata Snapshot (`~/.cache/amberol/playlists/state.json`)**: Saves the full playlist metadata (`uri`, `artist`, `title`, `album`, `duration`, `uuid`, `cover_uuid`), deduplicated cover color palettes, current track, repeat mode, shuffle state, and selected library folder.
- **Zero Re-Scanning on Restart**: Restores thousands of tracks in milliseconds without re-parsing audio files or decoding cover art at startup.
- **Background Atomic Writes**: Runtime changes (adding/removing songs, switching tracks, toggling repeat/shuffle) are serialized and atomically written (`state.json.tmp` → `state.json`) on a background thread with a generation guard to prevent race conditions; window close and application shutdown flush synchronously.
- **Backward Compatible**: Falls back to legacy `current.pls` if `state.json` is not present yet. Clearing the queue removes the cached playlist state.

## 2. On-Demand Cover Art Lazy Loading

- Cover textures and color palettes are loaded lazily only when a song scrolls into view or becomes the active track.
- Lookup order: in-memory `CoverCache` → cached PNG on disk (`~/.cache/amberol/covers/<cover_uuid>.png`) → on-demand extraction from the audio file (cached immediately for the entire album).

## 3. Direct Main Player View

- Skips the initial "Select a file or folder / Restore Playlist" landing page and opens directly into the main player interface regardless of whether the playlist is empty or populated.
- Keeps the playlist sidebar accessible even when the queue is empty so a library folder can be selected immediately.
- Removes the redundant `Playlist` heading from the playlist header bar to keep the top bar clean and uncluttered, retaining the remaining-duration caption.

## 4. Library Folder Selector & Incremental Refresh

- **Select Library Folder (`queue.select-folder`)**: Available in the primary menu (bottom-right menu button) to pick and remember the active music library directory.
- **Refresh Library (`queue.refresh-folder`, `F5`)**: Available in the primary menu to re-scan the current library folder (disabled when no folder is set).
- **Incremental Sync**: Existing tracks in the queue are reused without re-reading tags; deleted files are removed and only newly added audio files are parsed, without interrupting current playback.

## 5. Multi-Threaded Parallel Scanning

- Replaces single-threaded main-loop loading with a multi-threaded work-stealing scanner (`std::thread` + `async_channel`, scaled to CPU core count) that parses audio tags in parallel while preserving directory sort order.
- Defers cover image decoding and `color-thief` palette extraction until needed, dramatically speeding up initial library imports.
- Deduplication uses `HashSet` lookups (`O(1)`) instead of linear queue scans (`O(n²)`).
- **Instant Shuffle & List Updates**: When the search bar is empty, `FuzzyFilter` reports `FilterMatch::All` and `FuzzySorter` reports `SorterOrder::None` so GTK4 bypasses redundant `O(N log N)` fuzzy matching and sorting on shuffle/add/restore.

## 6. Native Fedora 44 RPM & Multi-Arch CI

- Automated GitHub Actions workflow (`.github/workflows/ci.yml`) building for both **`aarch64`** and **`x86_64`**:
  - **Fedora 44 Native RPM** (`build-aux/amberol-plus.spec`, `amberol-plus-*.rpm`) with release profile (`-Dprofile=default`, no `.devel` headerbar stripes).
  - **Flatpak Bundle** (`build-aux/io.bassi.Amberol.Plus.json`, `Amberol_Plus-*.flatpak`) using `org.gnome.Platform//50`.
