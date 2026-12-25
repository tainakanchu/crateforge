---
title: Built-in API server
description: The local HTTP API server (tokens / pairing), AI integration, and a remote web UI for iPad and others.
---

Crateforge has a **built-in local HTTP API server**.
Enabling it lets you integrate with AI agents (such as dj-curator) and play and control from a phone / TV / iPad.

> Screenshots to be added

## Enabling and listen address

Enable the API server under **"モバイル・API" (Mobile / API)** in settings.

- It is **OFF** by default. The default port is **8787**.
- By default it listens on **`127.0.0.1` (loopback only)**.
- Enabling **"Expose on LAN"** lets you access it from a phone / TV / PC browser on the same Wi-Fi.
  The connection URL and a **QR code** are shown in settings.

It has been hardened to restart only after the server has reliably stopped (`SO_REUSEADDR`),
resolving the "can't start because the previous server hasn't fully shut down (address in use)" problem.
If another Crateforge is already listening on the same port, it does not double-bind that port and switches to a free one instead
(the actual port is shown in the connection URL in Settings, along with a note such as "8787 は使用中のため 9797 で起動しました" — 8787 was in use, so it started on 9797).

## Authentication, tokens, and pairing

- Access **requires a token** (the token shown in settings). The token can be regenerated.
- For devices without a camera (such as Android TV), **device pairing** is provided.
  Start with `POST /api/pair/start` → `GET /api/pair/poll` (neither needs a token), and
  approving it in the **"Approve device"** UI in settings lets you connect without typing a long token by hand.

:::caution
Write operations are assumed to come **only from the local machine (the same PC)**. Browsing when exposed on LAN is read-centric.
:::

## Running as a server (tray / headless)

You can also keep the API server running without opening a window. This is meant for leaving it in the background on the PC you use every day, or for a Linux machine without a monitor (a NAS, an Orange Pi, and so on) that holds the library and is used from phones / TVs / AI agents.

```bash
crateforge --server [--headless] [--port N] [--lan | --no-lan] [--data-dir PATH]
```

How it runs depends on whether there is a display.

- **With a display (Windows / macOS / desktop Linux): it stays in the tray.** No window opens; an icon appears in the tray (notification area / menu bar). Remote playback and casting keep working.
  - Open the window from the tray menu ("ウィンドウを開く" / Open window; on Windows / macOS clicking the icon also works) or by **starting the app again** (a shortcut or the executable). The second start does not create a new process; it opens the window of the running server.
  - Closing the window keeps the server running (the window's memory is released). Quit from the tray menu ("終了" / Quit).
  - Even without a window, the OS media controls (the Windows media overlay, "Now Playing" on macOS, MPRIS on Linux) show the playing track, and the media keys work for play / pause, previous / next track and seeking.
  - When a pairing request arrives, the approval dialog appears if the window is open. Without a window you are told through an OS notification and standard output (approve via "Open window" → Settings → "モバイル・API", or with `crateforge pair approve` below).
  - On desktop Linux the tray needs AppIndicator (`libayatana-appindicator3` or similar). If the icon cannot be shown, the server keeps running (it is logged).
- The desktop app started without `--server` also stays in the tray by default when you close its window (Settings → "一般" (General) → "閉じたときにトレイに残す" (keep running in the tray when closed); see [Customization](../customize/#keep-running-in-the-tray-when-the-window-is-closed)). The difference is that with `--server` the API server always runs regardless of the settings, and the app starts without opening a window.
- **Without a display, or with `--headless`: headless.** The GUI (GTK) is not initialized. On Linux, when neither `DISPLAY` nor `WAYLAND_DISPLAY` is set, it runs headless automatically even without the flag.

Options:

- **`--headless`**: run headless even when there is a display (no tray, no remote playback).
- **`--port N`** / **`--lan`** / **`--no-lan`**: override the listen port and LAN exposure from the settings (the saved settings are used when omitted).
- **`--data-dir PATH`**: puts the library database, cache, and logs under `PATH`. When omitted it uses the same location as the desktop app, so you can use the same library as is.
- It starts even when the API server is turned OFF in the settings.
- A second instance cannot start on the same data folder (prevented by `server.lock`).
- **Running `crateforge --server` while the desktop app (started normally) is running turns the running app into the server** (up to v0.25.0 nothing happened). It restarts the API server with the `--server` options (even when the API server is OFF in the settings) and from then on stays in the tray when you close the window. It does not switch when the data folder (`--data-dir`) differs (this is logged).
- **While a headless server is running, the desktop app cannot be opened on the same library** (it shows "a server (crateforge --server) is running on the same library" and exits). This keeps two processes from writing to the same database and fighting over the API port. Conversely, a headless server does not start while the desktop app (including the tray mode) is running. The tray mode has no such limit, because the window and the server are one process.

On startup (in both tray and headless mode) it prints this line to standard output:

```text
crateforge server listening on http://127.0.0.1:8787 (mode=server, data=/home/you/.local/share/com.tainakanchu.crateforge)
```

When LAN exposure is enabled, a line saying so follows. The port actually in use is also written to `server-port` in the data folder (removed when the server stops; it stays if the process is killed, but `crateforge pair` then falls back to the port in the settings when it cannot connect). Stop it with **Ctrl+C** or **SIGTERM**.

On Windows, when started from Command Prompt / PowerShell, the server shares the console with the shell, so it ignores Ctrl+C to avoid being stopped by a Ctrl+C meant for the shell. Stop it with **Quit** in the tray menu (tray mode), or, when headless, with **Ctrl+Break**, by closing that console, or with `taskkill`.

In tray mode, `GET /api/health` reports `mode` = `server` and `capabilities.remotePlayback` = `true`.

Headless mode differs from the desktop app as follows:

- Remote playback (`/api/remote/*`) returns `503` because there is no playback engine.
- Analysis runs only when you queue it with `POST /api/tracks/analyze` (it never runs automatically).
- In `GET /api/health`, `mode` is `server` and `capabilities.remotePlayback` is `false`.

### Starting automatically at login

Turn on **ログイン時にサーバーとして起動する** (start as a server at login) under Settings → "モバイル・API" to run `crateforge --server` when you log in to the OS (tray mode; off by default). You can also switch it from a terminal:

```bash
crateforge autostart enable     # start crateforge --server at login
crateforge autostart disable    # stop doing so
crateforge autostart status     # prints enabled / disabled
```

- It is registered in the current user's startup entries on Windows (the registry `Run` key), as a LaunchAgent on macOS (`~/Library/LaunchAgents`), and as an XDG autostart entry on Linux (`~/.config/autostart`). The path of the app running at that moment is registered (if you move the app, turn it on again).
- Exit codes: 0 = success, 1 = failure, 64 = usage error.
- XDG autostart on Linux runs when you log in to a desktop session. It has no effect on a server without a monitor; use systemd below instead. The Linux server build (without GTK) has no `autostart` (it exits with 64).

### Pairing without a screen

There is no screen to show an approval dialog, so you approve from a terminal (over SSH, for example).

1. A phone / TV app tries to connect to the server (`POST /api/pair/start`). The code is shown on the device.
2. The server prints a line to standard output saying a request came in:

   ```text
   pairing requested: code=K7QM4D device="Pixel 9" — approve with: crateforge pair approve K7QM4D
   ```

3. In a terminal on this PC (the server machine), approve the code:

   ```bash
   crateforge pair list                    # pending requests (code, age in seconds, device name, OS)
   crateforge pair approve K7QM4D          # approve (the default role is remote)
   crateforge pair approve K7QM4D --role sync
   ```

`crateforge pair` works on a running instance: a headless server or the desktop app with its screen. You can choose the port with `--port`. Without it, `pair` tries the port in the `server-port` file written by `--server` (tray or headless), and if that does not connect (or there is no file), the port in the settings. The desktop app started without `--server` does not write `server-port`, so if its port moved because the configured one was in use, pass `--port`. If you started the server with a different data folder, pass the same `--data-dir` to `pair`.

Exit codes:

| Code | Meaning |
| --- | --- |
| 0 | Success |
| 1 | Other errors (the admin secret cannot be read, the server rejected the request, and so on) |
| 2 | Code not found (including expired or already approved) |
| 3 | Cannot connect to a running server |
| 64 | Usage error (see `crateforge --help`) |

On Windows, `crateforge.exe` is built as a windowed app, so when you type it directly in Command Prompt / PowerShell the next prompt appears without waiting for it to finish (the output still goes to the same window). When you need the exit code, wait for it: `start /wait crateforge pair approve K7QM4D` in Command Prompt, `Start-Process -Wait -NoNewWindow crateforge -ArgumentList 'pair','approve','K7QM4D'` in PowerShell, or call it from a `.cmd` batch file.

### Admin API

`crateforge pair` is a thin wrapper over the admin API, which you can also call directly with curl and the like.

- `GET /api/admin/pair/pending` — pending requests (`code` / `ageSecs` / `deviceName` / `platform`)
- `POST /api/admin/pair/approve` — approve with `{ "code": "...", "role": "remote" | "sync" }` (`role` defaults to `remote`). It returns `{ "approved": true }`, or `404` when the code is not found.

They are accepted only when **both** of these hold:

- The connection comes from this PC itself (`Host` / `Origin` also point to this PC). From the LAN you get `403`.
- The `X-Crateforge-Admin` header contains the contents of `admin-token` in the data folder. Missing or wrong gives `401`.

`admin-token` is created automatically the first time the API server starts (readable only by you on macOS / Linux).

```bash
DATA=~/.local/share/com.tainakanchu.crateforge   # or the folder you passed to --data-dir
curl -H "X-Crateforge-Admin: $(cat $DATA/admin-token)" \
  http://127.0.0.1:8787/api/admin/pair/pending

curl -X POST -H "X-Crateforge-Admin: $(cat $DATA/admin-token)" \
  -H "Content-Type: application/json" \
  -d '{"code":"K7QM4D","role":"remote"}' \
  http://127.0.0.1:8787/api/admin/pair/approve
```

Coming from this PC is not enough on its own, and the secret is required as well, because tunnels that forward outside connections to localhost, such as `tailscale serve` or cloudflared, make outside requests look like connections from this PC itself. Only someone who can read files as a user on this PC can read the secret file.

### Relocating file paths

When you move a library built on a Windows desktop (`D:\Music\...`) to a headless Linux server (`/srv/music/...`), or the drive letter / mount point of your music drive changes, rewrite the beginning of the tracks' file paths in one go. Files are not moved (only the library's references are rewritten).

- Desktop: **Settings → "ライブラリ" (Library) → "パスの付け替え…" (Relocate paths)**. Enter the old and new prefixes, press "プレビュー" (Preview), check the number of matching tracks, how many of them have a file at the new path and some examples, then apply. Folders that hold many missing tracks are offered as suggestions; click one to fill in the old prefix.
- A track matches only when its location equals the old prefix or is inside that folder (`D:\Music` does not match `D:\Musicals`). Trailing separators are ignored.
- Windows paths (`D:\…`, `\\NAS\share`) are matched case-insensitively and accept both `\` and `/`. When relocating between Windows and Linux / macOS, the separators of the rest of the path are converted to the new style.
- A track whose new path is already used by another track is skipped. If the organize folder is under the old prefix, it is rewritten too.
- It is recorded as one entry in the activity history and can be undone (only tracks still at the new paths are moved back).

On a server without a screen, use the CLI or the admin API (they act on the running server; port and `--data-dir` work as for `crateforge pair`).

```bash
crateforge relocate suggest                                   # folders with many missing tracks (old-prefix candidates)
crateforge relocate --from 'D:\Music' --to /srv/music --dry-run # preview (changes nothing)
crateforge relocate --from 'D:\Music' --to /srv/music           # rewrite
```

Exit codes: 0 = ok, 3 = cannot connect to the server, 1 = other errors (e.g. a relative prefix).

- `POST /api/admin/library/relocate` — `{ "from": "...", "to": "...", "dryRun": true }`. Without `dryRun` it is a preview (pass `false` to rewrite). The response has `matched` (matching tracks) / `exists` / `missing` (tracks with / without a file at the new path) / `conflicts` (skipped tracks) / `updated` (rewritten tracks) / `samples` and `conflictSamples` (up to 20 `{trackId, from, to, exists}`) / `libraryRoot` (`{from, to}` when the organize folder is rewritten too). Invalid input gives `400`.
- `GET /api/admin/library/relocate/suggestions` — old-prefix candidates `[{ "prefix": "...", "count": 12 }]`

Because it rewrites the whole library, it sits behind the admin API (the conditions under "Admin API" above), like pairing approval.

### Keeping it running with systemd

`~/.config/systemd/user/crateforge.service`:

```ini
[Unit]
Description=Crateforge API server
After=network-online.target

[Service]
ExecStart=/path/to/crateforge --server --lan
Restart=on-failure

[Install]
WantedBy=default.target
```

```bash
systemctl --user daemon-reload
systemctl --user enable --now crateforge
journalctl --user -u crateforge -f     # pairing request lines show up here too
loginctl enable-linger $USER           # keep it running after logout and across reboots
```

### Using it from outside

:::caution
Do not use anything that forwards outside connections to localhost, such as `tailscale serve` or cloudflared. A forwarded connection is treated as coming from this PC itself (loopback), so even write APIs are reachable without a token.
To use it from outside, listen with `--lan` (LAN exposure) and connect **directly to the LAN-exposed port**, for example by the tailnet IP. That path requires a token.
:::

### Limitations

- The current binary links against the GTK / WebKitGTK shared libraries. It can start without a display, but the libraries themselves must be installed. A lightweight build that does not need GTK (for aarch64 servers such as the Orange Pi) is planned.
- Remote playback is not available in headless mode (see above; it is available in tray mode).

## AI integration (read/write API)

It exposes a REST API for reading and writing the library, analysis data, and playlists. The main endpoints:

### Read

- `GET /api/health` — server identity + current track count. It also returns `mode` (`desktop` / `server`), `pid`, and `capabilities` (`remotePlayback` / `analysis` / `transcode`)
- `GET /api/events` — Server-Sent Events. Streams events such as `library-changed`, `analysis-progress`, `now-playing-changed`, and `rip-progress` with the same names and payloads sent to the desktop window (authentication is the same as other GETs; `pairing-requested` is sent only to connections from this PC itself)
- `GET /api/tracks` (`?q` search, `?album` partial match, `?genre` exact match on a genre tag, offset/limit). Add `?albumExact=true` to match `album` exactly
- `GET /api/tracks/{trackId}` / `POST /api/tracks/by-ids` (IDs → tracks; read-only, so it also works from the LAN with a token)
- `GET /api/tracks/{trackId}/stream` — audio streaming (`?native=true` serves device-playable formats as-is / `?original=true` original bytes / `?fmt=aac&br=192` AAC transcode)
- `GET /api/tracks/{trackId}/analysis` — analysis results (null if not analyzed)
- `GET /api/tracks/{trackId}/similar` — similar tracks
- `GET /api/now-playing` — the DJ assist's current track (source, matched `trackId`, candidates) and this session's history
- `GET /api/stats` / `GET /api/genres` / `GET /api/albums`
- `GET /api/playlists` / `GET /api/playlists/{id}` (includes the smart criteria `smartCriteria`) / `GET /api/playlists/{id}/tracks`
  (for smart playlists, `trackCount` is the live-evaluated count)

Tracks are always addressed by **`trackId`** (in paths and bodies). The `id` field of track JSON is a **deprecated alias of `trackId`** (same value).
Earlier versions returned an internal row number in `id`, which differs from `trackId`. New clients should not use `id`.

The `bpm` of APIs that return tracks (`/api/tracks*`, `/api/tracks/by-ids`, `/api/tracks/lookup`, `/similar`, `/api/playlists/{id}/tracks`,
and the response of `PATCH /api/tracks/{trackId}`) is always the **effective BPM** (the tag BPM, or the analyzed BPM when the tag has none).
To get the raw tag value, ask for it explicitly with `?effectiveBpm=false` (sync-role tokens also always get the tag value).
Sync (provisioning and write-back) always sends `?effectiveBpm=false`, so it never stores an analyzed value as a tag.

Tracks whose tags have no artist / album are kept empty rather than filled in from folder names (the title still falls back to the file name).
`GET /api/artists` groups them into a single `artist: ""` entry, listed last.
`GET /api/albums` splits tracks without an album into `album: ""` entries **per artist** (and, for tracks without an artist either, **per parent folder of the file**), listed last.
Each such entry has an `albumKey` (folder entries also have the parent folder in `folderPath`), and `GET /api/tracks?albumKey=<albumKey>` returns just that entry's tracks
(clients should label them, e.g. "Unknown Artist" / "Unknown Album").
Tracks without an artist can also be fetched with `GET /api/tracks?artist=` (empty), and all tracks without an album with `GET /api/tracks?album=&albumExact=true`.
A track without an album artist tag gets its artist as the album artist on import (in the library only; it is not written to the file).

Boolean query parameters accept `1` / `0` as well as `true` / `false`.
When the client sends `Accept-Encoding: gzip`, large JSON responses (such as the full track list) are gzip-compressed.

### Write (metadata)

- `PATCH /api/tracks/{trackId}` — partially update name / artist / album / genre / year / bpm / rating / composer / comments, etc.
  name / artist / album / genre / year / composer / comments are also reflected in the actual file's tags, while `rating` / `disabled` / `playCount` / `skipCount` are DB-only.
  `rating` is 0–100; a value outside that range returns `400` (nothing is updated). Updating only `rating` does not advance `dateModified`.
  The sort names `sortName` / `sortArtist` / `sortAlbum` / `sortAlbumArtist` can be updated too (`""` clears one) and are written back to the tags.
  For a track without an album artist tag, `albumArtist` is not written to the tags while it equals the artist. A `PATCH` that includes `albumArtist` writes it even then.
- `PATCH /api/tracks` (`{trackIds, edit}` or `{persistentIds, edit}`) — bulk-update multiple tracks. Specify exactly one of `trackIds` / `persistentIds` (both or neither → `400`).
  Tracks that are not found are returned in `notFound` as the values you sent (trackId / persistentId).
- `PATCH /api/tracks/batch` (`[{ trackId, edit, expect? }, ...]`) — apply a different edit to each track in one request. `edit` / `expect` take the same shape as the single-track `PATCH`.
  If any item has invalid input (e.g. an out-of-range `rating`), nothing is written and `400` is returned (`index` is the offending item).
  The response is `{ updated, results }`; `results` lists `{ trackId, status, fileWriteFailed, relocateFailed, error? }` in request order,
  where `status` is what the single-track `PATCH` would return (`200` / `404` / `409` / `500`). A failure on one track does not stop the rest.
- `POST /api/tracks/genre-tags/add` / `/remove` — add or remove genre tags at the end in bulk.

**Guarding against the wrong track (optional)**: `PATCH /api/tracks/{trackId}` accepts an `If-Match: <persistentId>` header
and/or an `expect: { persistentId?, name?, artist?, album? }` body field. If they do not match the target track, **nothing is written** and `409` is returned,
with `track` (`trackId` / `persistentId` / `name` / `artist` / `album`) in the body describing the track the trackId actually points to.
`PUT` / `DELETE /api/tracks/{trackId}/artwork` also honor `If-Match`.
For scripts that rewrite many tracks, prefer the bulk update with `persistentIds`, or single updates with `If-Match` / `expect`.

Metadata writes, in addition to updating the DB, are **written back to the actual file's ID3 / Vorbis / MP4 tags**,
and are reflected in the GUI immediately. The write-back path is shared with editing in the desktop GUI.
A field whose value in the file is already the same is left alone (multiple artists, genres and so on remain unless you change that field).
When an organize folder (auto-organize) is configured, the file is also **moved and renamed** according to the edited metadata, just like editing in the GUI,
and `locationPath` in the response points to the new path (a failed move does not fail the edit; it is reported via `relocateFailed`).

**BPM** and **Key** are part of the write-back too (exactly as when editing on the desktop).

- **BPM** — written as an integer to TBPM (ID3v2) / tmpo (MP4) / `BPM` (Vorbis Comments).
  The track's own BPM takes priority, falling back to the analysis result.
- **Key** — the effective key (the manual override if set, otherwise the analyzed key) is written to **InitialKey** (ID3v2 TKEY / MP4 initialkey / Vorbis INITIALKEY)
  in musical notation (`Am`, etc.) rather than Camelot.

### Running analysis

- `POST /api/tracks/analyze` (`{trackIds, force?}`) — queue BPM / Key / Energy / similarity analysis for the given tracks in the background; responds `202` with `queued` (how many were queued) and more. Already-analyzed tracks are skipped unless `force: true`. Up to 1000 IDs per request. Loopback only (`403` from the LAN).
- `GET /api/analysis/status` — analysis progress (`analyzed` / `total` / remaining queue `pending`). Poll it after queueing.

This is distinct from `POST /api/analysis`, the sync endpoint that imports analysis results computed on another device. Progress still shows up in the desktop GUI as usual.

### Convert and replace

Convert tracks to another format and repoint **the same track** (ID, rating, play count, playlists and edited tags stay) to the new file. Because it moves and deletes files it is **loopback only** (`403` from the LAN, whatever the token or role).

- `POST /api/convert-replace` (`{trackIds, format?, bitrateKbps?, original?}`) — start a background job; responds `202` with `{jobId, total}`. `format` is `mp3` (default) / `aac` / `opus` / `flac` / `alac` / `wav`; `bitrateKbps` applies to lossy formats only (MP3 defaults to 320). `original` decides what happens to the original file: `trash` (default, the OS trash) or `replaced` (kept in `_replaced/<date>/`). Up to 5000 IDs per request. Jobs run one at a time.
- `GET /api/convert-replace/{jobId}` — `state` (`queued` / `running` / `done` / `failed`), `done` / `total`, `counts` (`ok` / `skipped` / `failed`) and per-track `results`.

Each entry of `results` has `trackId`, `status` (`ok` / `skipped` / `failed`), `reason` (`already_target_format` / `no_file` / `encode_failed` / `decode_failed` / `duration_mismatch` …), `warnings` (`lossy_to_lossy` = lossy to lossy, `trash_failed` = could not move to the trash, kept in `_replaced` instead), `sourceCodec` / `sourceLossless` (detected from the file), `newLocationPath` and `original` (`{kind: "trashed" | "moved" | "keptShared" | ...}`).

- Tracks already in the target codec at the same or a lower bitrate (e.g. MP3 320 → MP3 320) are left alone and reported as `skipped`. Lossy to lossy is allowed, with a warning.
- Before repointing, the new file is decoded to the end and its length is checked against the original. A failed track keeps its original file and track info untouched.
- An original file that another track also references is never moved.
- To pick candidates, use the track's `codec` (`ALAC` / `AAC` / `FLAC` / `MP3` …), `bitrateKbps` and `bitDepth` (the job detects the codec from the file itself too, so passing candidates as-is is fine).

### Import (files / folders)

Import audio files and folders on this PC into the library. It runs the same process as the GUI's "Import" and uses the same organize-folder setting (copy and organize / reference in place). Because it reads paths on this PC it is **loopback only** (`403` from the LAN, whatever the token or role).

- `POST /api/import/plan` (`{paths}`) — a dry run. Walks folders recursively, reads each file's tags and matches them against the library (nothing is written). Responds with `{total, counts, items}`; `counts` holds the number of `new` / `duplicate` / `samePath` / `broken` files. Each entry of `items` has `path`, `title` / `artist` / `album` / `durationMs`, `hits` (already imported tracks it matches: `trackId`, `name`, `artist`, `album`, `locationPath`, `kind` = `exact` / `probable` / `weak` …), `alreadyImportedSamePath`, `registeredPath` and `sourceBroken`, plus the default handling `suggestedAction` (`import` / `skip`) and `skipReason` (`same_path` / `broken` / `duplicate` / `null`).
- `POST /api/import` — run the import and respond when it has finished. The body is one of:
  - `{paths, duplicates?, importBroken?}` — plan, then import with the default handling. Files whose path is already registered (`same_path`), files suspected of zero-fill corruption (`broken`) and files that match a track imported from another file as `exact` / `probable` (`duplicate`) are not imported. `duplicates: "import"` imports matching files as separate tracks, and `importBroken: true` imports suspected-corrupt files too. A file with only `weak` matches is imported.
  - `{items}` — per-file instructions `{path, action, replaceTrackId?}`. `action` is `import` / `skip` / `replace` (repoint the track `replaceTrackId` to this file; ID, rating, play count and playlists stay).

The response has the counts `imported` / `skipped` / `replaced` / `failed` and per-file `results` (`path`, `action`, `ok`, `error`, `trackId`, `newPath`, `oldFileMovedTo`). With `paths`, the files the plan decided not to import are listed in `planSkipped` (`path`, `reason`, `trackIds`, `registeredPath`).

- `paths` must be absolute, up to 1000 per request, and a request handles up to 20,000 files. Relative paths, paths that do not exist and an empty array are `400`.
- The same song on a different album (same artist, title and length) is a `probable` match and is not imported by default. To keep whole albums together, check the matches with `/api/import/plan` first, then use `duplicates: "import"` or `items`.
- The request does not respond until the import has finished. Split large imports by folder.
- The loopback-only endpoints (import and "Convert and replace") also respond `403` when `Host` is not `localhost` / `127.0.0.1` / `[::1]`, or when the request carries an `Origin` that is not a loopback origin. Call them as `http://127.0.0.1:<port>` or `http://localhost:<port>`.

### CD ripping

Rip a CD from this PC's (the server's) CD drive without a screen. It uses the same process as the desktop "Rip CD" dialog.

- `GET /api/disc/drives` — list of CD drives: `{ drives, default }`.
- `GET /api/disc?device=` — whether a disc is inserted (`present`) and, if so, its TOC (`toc`: `musicbrainzId`, `trackCount`, `trackLengthsSec`, `offsets`, and so on).
- `GET /api/disc/lookup?device=` — MusicBrainz release candidates: `{ toc, source, candidates }`. It looks the disc up by disc id, and by TOC if nothing is found (`source` is `discId` / `toc` / `null`). `404` if the disc cannot be read, `502` if MusicBrainz cannot be reached.
- `POST /api/rip` (`{device?, format?, tracks?, release?, trackActions?, outputDir?, addToLibrary?}`) — starts ripping and returns `202` with `{jobId, job}`. `format` is `flac` (default) / `mp3` / `alac` / `wav`; `tracks` are 1-based track numbers (empty means every track of the release); `release` is a candidate from `/api/disc/lookup`, passed as is (without it, files are named like "Track 01"). `trackActions` says what to do with tracks already in the library: `{position, action: "import" | "skip" | "replace", replaceTrackId?}`.
- `GET /api/rip` — ripping status: `state` (`idle` / `running` / `done` / `failed` / `cancelled`), `source` (`desktop` / `api`), per-track `tracks` (`position`, `label`, `state`, `percent`, `stage`, `outputPath`), `error`, `addedTracks` / `replacedTracks`, `importedTrackIds` (tracks added to the library), and so on.
- `POST /api/rip/cancel` — asks the rip to stop (`202`). It stops before the next track (on Linux / macOS it also stops the track being read). Tracks already ripped stay in the library. `409` if nothing is being ripped.

- Without `device`, the first drive is used. Drives not listed by `/api/disc/drives` get `400`.
- Without `outputDir`, files are organized under the library root (the organize folder) and added to the library; `400` if no library root is set. `outputDir` (an absolute path) is accepted only from this PC (`403` from the LAN).
- Only one rip runs at a time. While a rip is running, including one started from the desktop window, `POST /api/rip` returns `409` (with the current status in `job`).
- Progress is also sent as `rip-progress` on `GET /api/events` (`start` / `trackStart` / `trackProgress` / `trackDone` / `done`). When a rip started through the API fails or is cancelled, an `error` event is sent.
- From the LAN, only sync-role tokens can start or cancel a rip (remote role gets `403`; status and disc information are readable).
- The server-only build without GTK cannot rip CDs (`/api/disc*` and `POST /api/rip` return `501`).

### Playlists

- `POST /api/playlists` — create a new one
- `POST /api/playlists/{id}/tracks` — add tracks
- `DELETE /api/playlists/{id}/tracks/{trackId}` — remove a single track

Changes made via the API are reflected immediately in the running app's UI through the `library-changed` event.
When many writes arrive back to back, UI refreshes are coalesced to about once every 0.5 seconds.

**Deferring the UI refresh**: add `?notify=false` to a write request to skip notifying the UI for that request; the app only remembers that something changed.
Send `POST /api/library/notify` at the end to apply everything remembered in a single refresh
(response `{ notified, artworkChanged }`; does nothing if nothing was remembered). Useful when a script pushes a large number of writes.

### Activity history and undo

Changes made from the desktop and the API are kept in the activity history (an API request is one entry, with source `api`).

- `GET /api/activity` (`?limit=50` (max 200), `?beforeId=`) — list, newest first: `{ items }`. Each item has `id` / `createdAt` / `source` (`desktop` / `api` / `sync` (writeback, sending to and evicting from the mothership)) / `kind` / `summary` / `itemCount` / `undoState` (`available` / `unavailable` / `undone`) / `undoReason`, and so on. Readable from the LAN with a token.
- `GET /api/activity/{id}` — the same plus `changes: [{ target, field, before, after }]`. `404` if not found. Readable from the LAN.
- `POST /api/activity/{id}/undo` (optional body `{ "partial": true }`) — applies the inverse change to the current state. Success: `200 { status: "undone", activity, reverted, skipped }`.
  If the target has changed since, nothing is written and it returns `409 { error, conflicts: [{ target, field, expected, current, reason }], revertable }` (with `partial: true` only the matching items are reverted).
  Already-undone or non-undoable entries are also `409`; `404` if not found. **Loopback only** (`403` from the LAN).

### AI curation (dj-curator)

This repository is also a Claude Code **plugin marketplace**.

```text
/plugin marketplace add tainakanchu/crateforge
/plugin install dj-curator@crateforge

# Generate a starting point for a set from a concept
/dj-curator:build-set summer-dusk chill house, 90 min, mellow start
```

The policy is that the AI **focuses on selecting the candidate pool**, while **a human finalizes the track order in the GUI**.
For details, see the [dj-curator README](https://github.com/tainakanchu/crateforge/tree/main/plugins/dj-curator).

## Server name

In **"Mobile / API"** settings you can set a **server name**. It is the name shown in the mobile / TV server list; when unset (empty) it is this PC's host name (it is also used for `name` in `/api/health` and in the mDNS TXT record).


## Media URL for Cast

For [Google Cast playback](../playback/), there is an endpoint the cast device uses to fetch the audio: `GET /api/cast/media/{ticket}` (supports `HEAD` and `Range`).

- It is **Cast-only** and is authenticated by a **short-lived Media Ticket** (bound to one track, with an expiry, revocable) rather than the LAN token.
  An invalid, expired or revoked ticket returns `404`.
- Tickets are revoked when you change track, disconnect, or quit the app. The LAN token is never handed to the cast device.
- Requests to this path other than `GET` / `HEAD` still require the normal token.

## Remote web UI for iPad and others

When you enable LAN exposure, you can open a **same-origin remote web UI** (`http://PC-IP:PORT/`) in a browser.
From an iPad and the like, you can switch between "Play on PC (remote)" and "Play on this device."
On iOS, you can make it a full-screen app (**PWA**) with **"Add to Home Screen."**

The remote has **play / pause, previous/next, seek, a volume slider, and shuffle / repeat toggles**,
with state via `GET /api/remote/state` (including volume / shuffle / repeat) and operations via `POST /api/remote/*`
(`play` / `pause` / `resume` / `next` / `prev` / `seek` / `volume` / `shuffle` / `repeat`, etc.).
After a stop, `resume` starts again from the track at the current queue position. To play from any queue position use
`POST /api/remote/play-at` (`{index}`, a position in the `trackIds` of `GET /api/remote/queue`);
to replace the queue and start playing right away, add `play: true` to `POST /api/remote/set-queue`.

The web UI has **keyboard shortcuts** close to the desktop app, and `?` opens the list
(`Space` play / pause, `J` / `K` previous / next, `Shift + ←` / `Shift + →` seek 5 seconds, `S` shuffle, `R` repeat,
`Ctrl + ↑` / `Ctrl + ↓` volume, `/` and `Ctrl + F` search, `Ctrl + L` back to the library, `↑` / `↓` to move the list selection).
Shuffle / repeat / volume can be controlled from the web UI while "Play on this device" is active as well.
