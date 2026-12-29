---
title: Customizing the display
description: Adding / reordering / resizing columns, adjusting row height, covers, and the right rail, plus search syntax and a keyboard shortcut list.
---

You can fine-tune the track table and the right rail to match how you work. Settings are persisted.

> Screenshots to be added

## Customizing columns

- **Resizing columns** — drag the right edge of a header to change the column width (you can widen Genre / tag columns enough to see everything).
- **Reordering columns** — reorder by dragging the header directly, or with the pointer in the column picker (customize menu).
- **Toggling visible columns** — show / hide columns in the column picker.
- **Track number columns** — you can show two kinds: "Track #" (the track number within the album) and "No." (the sequential number in the current display order).
- **Artist column** — shown by default (separate from the artist line under the track name at taller row heights, and sortable).
- **The track-name column never collapses** — when columns or a narrow window leave too little room, the track-name column keeps a minimum width and the list scrolls horizontally instead.
- **BPM column** — shows the tag BPM; tracks without one show the analyzed value in a dimmer color (sorting, `bpm:` search and smart playlists use the same "tag first, then analysis" value).
- **Genre tags** — the genre is shown and edited as space-separated tags (e.g. `House Techno Electronic`). Write multi-word genres without spaces, like `DeepHouse`. `;` and `,` are also accepted as separators. Tags are saved joined with a single space. Adding or removing a tag from the right-click **Genre tags** menu also writes the genre back to the audio file's tags, just like editing it in Get Info (tracks whose file cannot be found are updated in the library only).

## Row height, covers, and the right rail

- **Row height** — adjust within 32–64px with a slider.
- **Artwork (cover) size** — choose from none / small (20px) / medium (28px).
- **List / Albums / Tracks view** — switch with the segment in the toolbar. Albums groups the same album into a single card, and clicking it expands the in-album track list in place (also keyboard-operable; see "Albums view" below). Tracks is an art wall with one card per track.
- **Show / hide the right rail** — hide it with a toggle (drag its left edge to resize, double-click to reset to the default).
  When the window is narrower than 1200px the right rail collapses automatically and comes back when you widen it (you can still open it with the toggle).

Truncated cells (track name / album / album artist) show the full text as a tooltip on hover.

The track list and the Albums, Tracks and Artists views are all scrollable over their full length from the start.
Dragging the scrollbar to the bottom lands on the last track (card). Only the visible range is loaded, so positions
that are not loaded yet show empty rows (cards) until loading finishes. Select all, range selection and
double-click-to-play cover every track in the list, including the ones that are not loaded. The selection is kept
when you change the sort order or edit the library (it is cleared when you search or switch to another list).
Get Info / Edit and adding to the Crate take up to 1,000 tracks at a time.

### Albums / Artists views

- **Albums** — cards are sorted by the toolbar's Sort in every scope: the whole library, search results, and inside a playlist.
  Below each card, the value of the current sort key (Year / Date Added / Rating / Plays) is shown as a secondary line.
  Inside a playlist or search results, albums are built only from the tracks in that scope (the track count on the card
  and the expanded track list cover only those tracks; a track that appears more than once in a playlist counts once).
- **Artists** — the artist list is aggregated on the server side (SQLite) and rendered virtualized.
  Compilations roll up into **Various Artists**; tracks with an empty album artist fall back to the artist name,
  and to "Unknown Artist" when neither is present. Track and album counts match the Albums view.
  Sort in the Artists view offers **"アーティスト名" / "曲数" / "アルバム数"** (artist / tracks / albums).
  The search box and genre filters also apply to the Artists view: only artists with matching tracks are shown (counted by the matching tracks).

## Toolbar

- The right side holds, from left to right, **"取り込み ▾" (Import)** (files / folders / CD / M3U playlist / fetch from server / migrate from iTunes), the **⋯ menu** ("USB に書き出し…" (Export to USB) first, then export iTunes XML / export the playlist on screen to M3U8 / auto-export status / re-check missing files), and the right-pane toggle (`Ctrl + ]` also shows the pane). Labels are shown in Japanese.
- When the window is narrow, the toolbar collapses step by step. First the view switcher and columns button become icon-only and Sort shows only the field name; narrower still, Sort shows only the arrow. Next Import becomes icon-only, and then it folds into the **⋯ menu** (as an "Import" section; Export to USB is always the first item of that menu). If it still does not fit (e.g. 1024 px wide with the right pane open), the view switcher, Sort and columns move into the ⋯ menu, and finally the playlist search scope does too. They behave exactly the same when collapsed. The search box and the right-pane toggle never collapse (the toolbar never scrolls sideways).
- Settings and the keyboard shortcut list open from the footer at the bottom of the sidebar: the **"設定" (Settings)** button (`Ctrl + ,`, `Cmd + ,` on macOS) and the **`?` button** (same as the `?` key).
- The organize folder and the iTunes XML auto-export are configured under **Settings → "ライブラリ" (Library)**.
- After moving a drive or folder, **Settings → "ライブラリ" (Library) → "パスの付け替え…" (Relocate paths)** rewrites the beginning of the tracks' file paths in one go (see [Relocating file paths](../api-server/#relocating-file-paths)).

## Sorting

- Sort is **remembered per view (per scope)**. The library, Inbox, recently played, Albums, Artists —
  and **each playlist** — keep their own sort, so reopening one shows the same order as before.
- Opening a regular playlist in List view defaults to **"プレイリスト順" (Playlist Order)** (the manual order stored in the playlist).
  Only in that order can you drag rows to reorder tracks, and `Alt` + `↑` / `↓` moves them one step at a time
  (a multiple selection moves as a block). "プレイリスト順" (Playlist Order) appears in the Sort menu only in that situation.
- You can also **drag and drop rows onto a playlist in the sidebar** to add them (dropping onto the Crate works the same way).
- Sorting by title, artist, album or album artist (the list, Albums, Artists and smart playlists) uses the
  **sort name** (iTunes' Sort Name / Sort Artist / Sort Album / Sort Album Artist) when one is set, and the displayed name otherwise.
  Katakana and hiragana, full-width and half-width, and upper and lower case are treated alike, and kana names come out
  close to gojūon (Japanese syllabary) order (letters and digits → kana → kanji). Numbers compare by value ("Track 2" before "Track 10").
- **Kanji names have no known reading, so on their own they sort by character code.** To place one by its reading,
  enter the reading (e.g. 「海」 → 「うみ」) under **"並べ替え用の読み（Sort）"** (sort names) in Get Info / Edit (`Ctrl + I`);
  you can also set it for several selected tracks at once. Sort names are imported from the file tags (ID3 TSOT / TSOP / TSOA / TSO2, etc.)
  and the iTunes XML Sort fields, and edits are written back to the tags. A leading "The" is not skipped
  (to file "The Beatles" under B, enter `Beatles` as its sort name).

## CJK variant-normalizing search

In the search box, the built-in API, and Smart Playlists, **Traditional / Simplified Chinese, Japanese kanji and kana (hiragana ↔ katakana), full-width / half-width, and upper / lowercase** are normalized,
so whichever variant you type matches across the board. The strength can be set to **off / light / standard** in settings.

## Search syntax

Focus the search with `/` (or `Ctrl + F`). The query is split on spaces and each token is combined with **AND**.
`key:value` is a field filter; anything else is a partial match against name / artist / album / album artist / genre / comments.
To include spaces in a value, wrap it in double quotes, as in `artist:"daft punk"`.

| Syntax | Meaning |
|---|---|
| `daft punk` | Free text (contains both) |
| `artist:daft` / `artist:"daft punk"` | Partial match on the artist name |
| `album:discovery` | Partial match on the album |
| `albumartist:aphex` (`album_artist:` also works) | Partial match on the album artist |
| `genre:house` / `genre:"house techno"` | Exact match on a genre tag (tracks that have the `House` tag; a track tagged only `DeepHouse` does not match). Several tags separated by spaces match tracks that have all of them. Case-insensitive |
| `comment:classic` | Partial match on the comments |
| `year:2018` / `year:2015-2020` | Release year (single / range) |
| `rating:5` / `rating:4-5` / `rating:0` | Stars 0–5 (`rating:0` is unrated; a whole number `n` covers n to n.5 stars) |
| `rating:3.5` / `rating:3.0` / `rating:3.5-5` / `rating:>=3.5` / `rating:<3` | Half stars (0.5 steps) and the comparison operators `>=` `>` `<=` `<`. A value with a decimal point means exactly that rating (`rating:3.0` is 3 stars only, `rating:3.5` is 3.5 stars only). With a whole number, comparisons treat n to n.5 stars as one group (`rating:>3` is 4 stars and up, `rating:<=3` is up to 3.5 stars, `rating:>3.0` is 3.5 stars and up) |
| `bpm:128` / `bpm:120-128` | BPM (a single value means ±2; analysis values take priority) |
| `key:8A` / `key:1m` / `key:Am` | Exact match on the key; Camelot, Open Key and Classic (`F#m`, `Db`; enharmonics like `G#m` = `Abm`) are all accepted, case-insensitive (uses the manual override if set) |
| `key:compat:8A` | Keys that mix harmonically with 8A (8A / 8B / 7A / 9A) |
| `energy:60-100` | Energy (0–1 or 0–100 both accepted) |
| `analyzed:yes` / `analyzed:no` | Analyzed / not analyzed |
| `missing:yes` / `missing:no` | File not found (broken link) / file exists |

Example: `artist:"daft punk" year:2001 key:compat:8A analyzed:yes`

Text field filters get the same variant normalization as free-text search.
Values that can't be parsed (such as `key:compat:99Z`) simply fall back to free text.
`bpm:` / `key:` / `energy:` / `analyzed:` refer to [analysis](../dj-analysis/) data.
`missing:` reflects whether the file existed at import time or at the last "re-check missing files" run (see [Fixing missing files](../import/)).

A search can be saved as a Smart Playlist as is with the button at the right end of the search box
(or "Save search as smart playlist…" in the command palette). See [Creating one from a search](../smart-playlists/#creating-one-from-a-search).

### Searching inside a playlist

While a playlist is open, a scope toggle appears next to the search box:
**"This playlist" / "Whole library"** (the default is this playlist). Typing a search no longer throws you back
to the library view, and the syntax above works exactly the same inside a playlist (including Smart Playlists).

## Restoring the window and view state

- The window's **size / position / maximized state** are saved on exit and restored on the next launch.
  The minimum window width is **1024px**.
- The **previous view state** is restored too: the view (library / playlist / Inbox and so on), the selected playlist,
  filter tags, whether the right rail's Set tools are open, and the per-scope sort.
  If a restored playlist can no longer be found, it falls back to the library view.
- Triage / Preview / Audition are session-only modes and are not carried over to the next launch.

## Title bar on Windows and macOS

On Windows and macOS, **the toolbar doubles as the title bar** in place of the OS title bar (Linux keeps the OS title bar).

- Drag any empty space (the toolbar, the logo at the top left, the strip above the right rail) to move the window. Double-click it to maximize / restore.
- Windows: the Minimize, Maximize / Restore and Close buttons at the top right work like the OS buttons. Close follows the "Keep running in the tray when closed" setting.
- macOS: the red, yellow and green buttons at the top left work as before. While the window is full screen (green button) they are hidden and the logo moves to the left edge.
- You can resize the window from its edges, and snapping on Windows (`Win` + arrow keys) still works.

## Keep running in the tray when the window is closed

While **閉じたときにトレイに残す** (keep running in the tray when closed; on by default) under Settings → "一般" (General) is on,
closing the window does not quit the app: it stays in the tray (the notification area on Windows, the menu bar on macOS, the panel on Linux).
Playback and the API server keep running (the window's memory is released).

- An icon appears in the tray at startup. Its menu has "ウィンドウを開く" (Open window) and "終了" (Quit); on Windows / macOS clicking the icon also opens the window.
  **Starting the app again** (on macOS, clicking its Dock icon) also brings the closed window back.
- The icon's menu also shows the current track and has "再生" / "一時停止" (Play / Pause), "前の曲" (Previous track) and "次の曲" (Next track), so you can control playback without opening the window.
- The first time you close the window, an OS notification says "トレイで動いています。終了はトレイのメニューから。" (running in the tray; quit from the tray menu).
- To quit, choose **"終了" (Quit)** in the tray menu (on macOS, Quit in the app menu / `⌘Q` also quits).
- Turn it off to quit when the window is closed, as before.
- On desktop Linux the tray needs AppIndicator (`libayatana-appindicator3` or similar). If the icon cannot be shown, closing the window quits even with the setting on (a note appears under the toggle).
- When running as `crateforge --server`, closing the window always keeps it in the tray regardless of this setting ([API server](../api-server/#running-as-a-server-tray--headless)).

:::note[Changed after v0.25.0]
Up to v0.25.0, closing the window quit the app. Turn this setting off to get the old behavior back.
:::

## Keyboard shortcuts

Press `?` (or the `?` button at the bottom of the sidebar) to show the shortcut list overlay.

### Command palette

Press `Ctrl + K` (`Cmd + K` on macOS) to open the command palette and run a feature by searching for its name (it opens even while a text field has focus; press it again to close).

- Search by the Japanese label or by the English name (e.g. `sim` → Find Similar). Pick with `↑` `↓`, run with `Enter`, close with `Esc`.
- Features that have a shortcut show its keys next to the name.
- Commands that need selected tracks are greyed out when nothing is selected (hover for the reason).
- "Add to playlist…", "Open playlist…" and "Rating…" continue with a second list to pick from (`Backspace` on an empty field or `Esc` goes back).
- "Delete from library…" does not delete right away: it opens the confirmation dialog.
- "Save search as smart playlist…" is available only while searching.
- It does not open while another dialog is open.

### Playback

| Key | Action |
|---|---|
| `Space` | Play / pause |
| `Enter` | Play the selected track |
| `J` | Previous track |
| `K` | Next track |
| `Shift` + `←` | Seek back 5 seconds |
| `Shift` + `→` | Seek forward 5 seconds |
| `S` | Toggle shuffle |
| `R` | Toggle repeat |
| `Ctrl` + `↑` | Volume up |
| `Ctrl` + `↓` | Volume down |

### Audition / Preview

| Key | Action |
|---|---|
| `A` | Toggle Audition mode |
| `1` | Jump to 25% (in Audition) |
| `2` | Jump to 50% (in Audition) |
| `3` | Jump to 75% (in Audition) |
| `Home` | Jump to the start of the track (in Audition) |
| `End` | Jump to the outro (end − 3s) (in Audition) |
| `Alt` + `←` | Back 15 seconds (in Audition) |
| `Alt` + `→` | Forward 15 seconds (in Audition) |
| `Esc` | End Preview and return to the original track |

### Navigation & search

| Key | Action |
|---|---|
| `/` | Focus search |
| `Ctrl` + `F` | Focus search |
| `Ctrl` + `L` | Return to library (clear search) |
| `Esc` | Exit search / input, close dialog |

### List operations

| Key | Action |
|---|---|
| `↑` / `↓` | Move the selection up / down |
| `PageUp` / `PageDown` | Move the selection up / down by one screen |
| `Home` / `End` | Select the first / last track of the list |
| `Shift` + `↑` / `↓` / `PageUp` / `PageDown` / `Home` / `End` | Extend the selection |
| `Ctrl` + `A` | Select all (every track in the list) |
| `Ctrl` + `I` | Edit the selected track ("情報を見る / 編集" — Get Info / Edit) |
| `Delete` | Delete the selected tracks from the library (opens a confirmation dialog) |
| `Alt` + `↑` | Move the selected tracks up one (while a playlist is shown in Playlist Order) |
| `Alt` + `↓` | Move the selected tracks down one (while a playlist is shown in Playlist Order) |
| Drag and drop | Drag rows: reorder within a playlist / add to a sidebar playlist or the Crate |
| `≣` (application key) | Context menu (shown relative to the focused row) |
| `F2` | Edit the title of the cursor track in place (`Enter` saves / `Esc` cancels / clicking elsewhere saves) |
| `Tab` / `Shift` + `Tab` | While editing: save and move to the next / previous editable column in the row (stays at the last one) |
| `Ctrl` + `C` | Copy the titles of the selected tracks (list order, one per line; normal copy when text is selected) |

**Columns you can edit in place** are title, artist, album, album artist, year, track number and BPM (only the visible ones;
rating, genre, time, plays, dates etc. are skipped by `Tab`). You can also start from right-click → "曲名を編集" (Edit title, single track).
Saving writes both the library and the audio file's tags, the same as Get Info. Nothing is saved when the value is unchanged or the
title is left empty. Year, track number and BPM take whole numbers (empty clears them).

### Albums view

| Key | Action |
|---|---|
| `←` / `→` / `↑` / `↓` | Move between album cards (`Home` / `End` for the first / last) |
| `Enter` | Card: expand / collapse its track list. Track: play from that track |
| `↓` (on the row of the expanded card) | Enter the track list. `↑` / `↓` select a track, `Shift` extends the range |
| `Esc` | Return from the track list to the card (`↑` on the first track too) |
| `Ctrl` + `A` | Select every track of the expanded album (in the track list) |
| `F2` | Edit the title in place (in the track list) |
| `Ctrl` + `C` | Copy the titles of the selected tracks (in the track list) |
| `Delete` | Delete the selected tracks from the library (in the track list; asks first) |
| `≣` (application key) | Context menu (track / card) |

### Context menu

While the right-click menu is open, press the key shown at the right of an item to run it (case-insensitive).
`0`–`5` (`Shift` + `1`–`5` for half stars) still set the rating.

| Key | Action | Key | Action |
|---|---|---|---|
| `P` | Play | `I` | Get Info / Edit |
| `C` | Add to Crate | `E` | Edit title |
| `L` | Add to playlist… (submenu) | `Y` | Copy title |
| `N` | Play next | `F` | Show in Finder / Explorer / file manager |
| `Q` | Add to queue | `R` | Remove from this playlist (while a playlist is shown) |
| `A` | Analyze | `Delete` | Delete from library… |
| `S` | Find similar | `T` | Add genre tag… |
| `V` | Convert format… | | |

### Curation workbench (right rail)

| Key | Action |
|---|---|
| `Ctrl` + `]` | Show the right rail |
| `Ctrl` + `1` | Now Playing tab |
| `Ctrl` + `2` | Up Next tab |
| `Ctrl` + `3` | Crate tab |
| `Ctrl` + `4` | Similar tab |
| `Ctrl` + `Shift` + `S` | Use the selected track as the Similar base |
| `Ctrl` + `Shift` + `C` | Add the selected tracks to the Crate |

### Inbox / Triage

| Key | Action |
|---|---|
| `T` | Start Triage from the Inbox |
| `Space` | Preview play / pause (in Triage) |
| `J` / `↓` | Next track (in Triage) |
| `K` / `↑` | Previous track (in Triage) |
| `1`–`5` | Rating (in Triage) |
| `Shift`+`1`–`5` | Half-star rating 0.5–4.5 (in Triage) |
| `C` | Add to the Crate (in Triage) |
| `D` / `Enter` | Mark done and go to the next (in Triage) |
| `S` | Later (skip) (in Triage) |
| `Esc` | Exit Triage → Inbox list |

### Help

| Key | Action |
|---|---|
| `?` | Show this shortcut list |
