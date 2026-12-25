---
title: Library import
description: Importing iTunes / Music Library.xml, importing folders and files, importing and exporting M3U / M3U8 playlists, and auto-exporting iTunes-compatible XML.
---

You can import a library into Crateforge from either the **iTunes / Music `Library.xml`** or your **own music files**.

> Screenshots to be added

## Importing the iTunes / Music Library.xml

From **"取り込み ▾" (Import) → "iTunes XML を取り込む…" (Import iTunes XML)** in the toolbar, select an `iTunes Library.xml` (Apple plist format).

- It is read with a streaming SAX parser, so even large libraries import fast.
- The import uses streaming parsing and reproduces tracks, playlists, and the **folder hierarchy** (Persistent ID / Parent Persistent ID).
- The XML has no key, so for newly added tracks the key is read from the file tags in the background after the import.
- The import is performed as a **full replacement of the library** (merging diffs into an existing XML is not supported).

:::note
iTunes Smart Playlists are imported by converting their criteria (`Smart Criteria` / `Smart Info`) into
Crateforge [Smart Playlist](../smart-playlists/) rules (including "Playlist is", nested rule groups, item limits and relative dates "in the last N days / weeks / months").
Rules that cannot be converted, such as "Checked" or "Last Skipped", are dropped; if no rule remains,
the playlist is kept as a static snapshot instead. Exported XML contains the evaluated track list (the criteria themselves are not exported).

For a library you have already imported, **"取り込み ▾" → "スマートプレイリストを復元…" (restore smart playlists)** in the toolbar sets the criteria again
without re-importing the XML (also select an older library XML to resolve references to old IDs by name).
:::

### Where the Library.xml is

- **macOS** — Enabling "Share XML" in the Music app's preferences exports it (on older iTunes, `~/Music/iTunes/iTunes Library.xml`).
- **Windows** — Usually `%USERPROFILE%\Music\iTunes\iTunes Library.xml`.

## Importing music files

With **"取り込み ▾" → "ファイルを追加…" (Add Files)** in the toolbar, you can import your own music files directly (multiple selection supported).

- Supported formats: **FLAC / MP3 / M4A / WAV / Ogg / Opus / AIFF** and more.
- Tags (title / artist / album / album artist / genre / year, etc.) are read with `lofty`.
- A track without an album artist tag uses its artist as the album artist.
- The **compilation flag** (ID3 TCMP / MP4 cpil / Vorbis COMPILATION) is read too, and a flagged track is treated as a compilation
  (one album in the Albums view, and under **Various Artists** in the Artists view).
- All genre values in a file are read (`House` and `Techno` → `House Techno`).
- The **BPM tag** (TBPM / tmpo / Vorbis BPM) is also read on import.
- The **key tag** (ID3 TKEY / MP4 initialkey / Vorbis INITIALKEY or KEY) is read too, in Camelot (`8A`), Open Key (`1m`)
  or musical notation (`Am` / `A minor` / `Amin` and so on). It takes precedence over the [analysis](../dj-analysis/) result.

## Importing whole folders ("フォルダを追加" (Add Folder) / drag and drop)

Pick a folder with **"取り込み ▾" → "フォルダを追加…" (Add Folder)** in the toolbar and it
**walks subfolders recursively**, importing every supported file it finds. **Dragging and dropping** onto the window
goes through the same path, so you can drop a mix of files and folders ([zip files work too](#dropping-a-zip-file)).

- Only files with a supported extension are imported (everything else is ignored).
- **Hidden files and folders (starting with `.`) are skipped** (`.DS_Store` and friends).
  Files you point at explicitly are imported even if they are hidden.
- The **`_replaced` folder** (where replaced files are moved) **is skipped too**, so backed-up files never show up as candidates.
- If a track is already in the library under another path, or **the file being imported looks corrupted (e.g. its tail is zero-filled)**,
  a confirmation dialog opens before importing. You can choose import / skip / replace per track, or use bulk actions such as "すべて取り込む" (import all).
  Suspected-corrupt files are skipped by default. The dialog does not close on a background click (use "取り込みをキャンセル" (cancel import) to abort). Pressing Esc asks "取り込みをキャンセルしますか？" (cancel the import?) first.
- **Files already in the library (same path) are skipped**, so dropping the same folder again never creates duplicates. The same file reached through a different path or file name (a folder symlink, a differently named file symlink, or a hard link) counts as the same file, even with "すべて取り込む" (import all). When the confirmation dialog opens, such files are listed as "登録済み（同じファイル）" (already registered, same file) and always skipped, so the counts in the dialog (including "ほかの N 曲はそのまま取り込みます" — the other N tracks imported as-is) match what is actually imported.
- Symlink loops are detected and cut off, and unreadable folders are skipped so the rest still imports.
- The result is shown as a toast: how many were imported, how many were skipped as already imported, and how many failed.
- Imported tracks land in the **Inbox** in the sidebar, where you can [rate them and add them to the Crate](../playback/).

### Dropping a zip file

You can **drop a downloaded album's zip file straight onto the window, without unzipping it first**
(mixed with files and folders is fine). The supported files inside are extracted and imported the same way as above.
Zip files cannot be picked in the "ファイルを追加" (Add Files) dialog; this works with drag and drop only.

- **Where the files go**:
  - **No organize folder set**: the zip is extracted into a **`<zip name>` folder next to the zip**, and those files are imported in place.
    If a folder with that name already exists, a new `<zip name> (2)`, `(3)`, … folder is created instead (existing folders are never written to).
  - **Organize folder set**: the zip is extracted into a temporary folder in the app's cache and the files are copied into the organize folder as usual.
    The temporary folder is deleted automatically once the import finishes (or is cancelled).
- **The original zip is kept as is** (never modified or deleted).
- Only supported audio files are extracted. Images, text files, the `__MACOSX` folder and files / folders starting with `.` are left out.
  The folder structure inside the zip is kept.
- Zips with Japanese file names made on Windows (Shift_JIS) are extracted without garbled names.
- These zips are not imported and an error is shown (the other files you dropped with them are still imported):
  password-protected, corrupted, **more than 8 GB once extracted**, or containing paths that try to write outside the extraction folder.
- A zip with no supported files creates no folder and shows "対応フォーマットのファイルがありません" (no supported files).
- **Cover images inside the zip are embedded as artwork** (jpg / png).
  - The image is picked from the track's folder (or, if it has none, the nearest parent folder up to the top of the zip).
    File names are preferred in the order `cover` > `folder` > `front` > `album` > `artwork` (names starting with them, like `cover_front`, count too);
    otherwise, if there is exactly one image, that one is used. If no single image can be chosen, nothing is set.
  - **Tracks that already have artwork are never changed.** Only tracks imported (or replaced) in this run get artwork; tracks skipped in the confirmation dialog do not.
  - Images are shrunk to at most 1400px on the long edge before embedding (small images are not enlarged). Images over 50 MB are not used.
    Even when the zip is extracted next to itself, images are not written into that folder.
  - If any tracks got artwork, the result toast shows "アートワーク N 曲" (artwork: N tracks).

### Organize folder (auto-organize)

If you set an "organize folder (library root)" under **Settings → "ライブラリ" (Library)** (while it is unset, the status row "整理先フォルダ: 未設定" at the end of the "取り込み ▾" menu also opens that page), files are placed under
`<organize folder>/<album artist>/<album>/` with iTunes-style renaming on import and edit.
Compilation tracks go to `<organize folder>/Compilations/<album>/`, even if they have an album artist.
Otherwise, tracks of one album that share an album artist go into one folder even if their artists differ; a track without the tag goes into a folder named after its artist.

Using **"Auto-detect"** on the same page infers the organize folder from the paths of existing tracks and sets it.

:::note
Tracks imported with v0.27.0 or older may have the artist name as their album artist, and may lack the compilation flag and every genre after the first.
After the update, their tags are re-read once in the background and the library is corrected (every track is read, so the first pass takes a while).
The album artist is corrected if the file has the same artist but a different album artist, the flag if the file has it and the library does not,
and the genre if the file has two or more and the library value equals the first (tracks imported from an iTunes XML are included). Only the value in the library is corrected;
files are not rewritten or moved (with an organize folder set, a corrected track moves the next time you edit it).
Files that could not be read (for example, on an unplugged drive) are checked later.
However, values that editing with an older version removed from a file's tags cannot be restored. Enter them again.

This re-read also reads the key in the file. A track whose file holds a key different from the analysis result changes its key in the list and in search.
A file key written exactly as Crateforge writes your manual override or the analysis result (such as `Am`) is taken to be
a value an older version wrote, and is not treated as the file's own key. Tracks fetched from a main server get the key from a sync after the main server is updated.

Analyzed tracks edited with v0.12.0 to v0.27.0 may have the analysis result in place of the file's original key. The original key cannot be restored.
:::

## Writing tags back to files

When you edit a track ("情報を見る / 編集" (Get Info / Edit) / `Ctrl + I`), Crateforge updates the database **and writes the tags back to the
actual file (ID3 / Vorbis / MP4)**. No organize folder is required — **tags are written back even when it is not set**
(when it is set, the file is also moved and renamed into place).
A field whose value in the file already matches the library is left alone, so an unrelated edit keeps multiple artists / album artists / genres / composers
(the library shows only the first artist), the compilation flag, BPM decimals (`128.50`) and other kinds of comments (such as iTunes' gapless-playback data, `iTunSMPB`).
If nothing differs, the file is not rewritten. When you change such a field yourself, only the new value remains in the file.

The write-back includes the following as well.

- **BPM** — written as an integer to TBPM (ID3v2) / tmpo (MP4) / `BPM` (Vorbis Comments).
  The track's own BPM takes priority, falling back to the [analysis](../dj-analysis/) result.
- **Key** — written to **InitialKey** (ID3v2 TKEY / MP4 initialkey / Vorbis INITIALKEY) in musical notation
  (`Am` / `F#m` / `C`), not Camelot, because that is what rekordbox / Serato / Traktor read.
  - A [manually overridden](../dj-analysis/) key is written.
  - The analysis result is written only to files without a key. A key that was already there, or written by another app
    such as Mixed In Key, is not overwritten (values Crateforge cannot read, like `8A/9A`, are kept too).
  - A key that differs only in notation (`8A` and `Am`) is not rewritten.
  - A value Crateforge wrote earlier is rewritten. When you clear or undo an override, it goes back to the file's key,
    or else the analysis result, and is removed if there is neither. A key changed by re-analysis is updated on the next edit.
  - If a FLAC / Ogg file has `KEY` (the name VirtualDJ and Engine DJ read), it is updated to the same value as `INITIALKEY`.
  - When a track is given a different file ("replace" on import, re-ripping a CD), the manual override or the file's key
    is written to the new file. With only an analysis result, the new file's own key is kept and read.
  - [Convert and replace](../convert/) copies the key in the original file as it is (a manual override is written if there is one).
- **Sort names** — the sort names for title / artist / album / album artist are written to ID3v2 TSOT / TSOP / TSOA / TSO2,
  MP4 sonm / soar / soal / soaa, and Vorbis Comments TITLESORT / ARTISTSORT / ALBUMSORT / ALBUMARTISTSORT.
  Saving a sort name as empty removes that tag too (sort names that exist only in the tags of tracks imported by an older version
  are not removed when you edit other fields).

:::note
Key is not written to the iTunes-compatible XML (Apple's plist schema has no standard element for it).
It reaches other software through the InitialKey file tag instead. BPM is included in the XML as well.
:::

## Deleting tracks / revealing files

Right-click a track for the following actions.

- **"Finder で表示" / "エクスプローラーで表示" / "ファイルマネージャで表示" (Reveal in file manager; the label follows your OS)** — opens the track's file in your OS file manager
  (selected in Finder on macOS, selected in Explorer on Windows, and the parent folder on Linux).
- **"ライブラリから削除…" (Delete from library…)** — removes the selected tracks from the library (the database).
  In the confirmation dialog you can also check **"delete the files too"** to remove the actual files.
  If a deleted track was playing or queued, playback stops and it is removed from the queue.

:::caution
Deleting actual files is **limited to files inside the organize folder (library root)**. Files are removed directly, not sent to the trash.

- When no organize folder is set, "delete the files too" cannot be selected (only the database entries are removed).
- If even one selected track lives outside the organize folder, the operation fails **without deleting any file**.
  Uncheck the box in that case and remove the tracks from the library (database) only.
:::

## Fixing missing files (broken links)

Tracks whose files can no longer be found — because an external drive or NAS was disconnected, or the files were
moved in Finder — are shown as missing ("見つかりません").

- **"リンク切れを再チェック" (Re-check missing files)** (in the toolbar's **⋯** menu) — checks again whether every track's file still exists. Tracks whose files have
  disappeared become missing, and tracks whose files are back (for example after reconnecting the drive) return
  to normal. Progress and the result ("N 曲のファイルが見つかりません" — N files not found) are shown below the toolbar; the completion message also tells you that missing tracks can be listed by searching `missing:yes`.
- Type **`missing:yes`** in the search box to list only the missing tracks (`missing:no` lists tracks whose files exist).
- Right-click a track → **"ファイルの場所を指定…" (Locate file…)** (single selection) — pick the file at its new
  location in the file dialog and the track is repointed to it. Play counts, ratings, playlists and analysis
  results are kept. You can repoint tracks that are not missing, too.

## Exporting iTunes-compatible XML

With **"iTunes XML に書き出し" (Export iTunes XML)** in the toolbar's **⋯** menu, you can export an `iTunes Library.xml` (Apple plist format).
You can hand it to DJ software that reads iTunes XML, such as rekordbox / Serato / Traktor.

The exported XML includes the following.

- `Major/Minor Version` / `Date` / `Application Version` / `Library Persistent ID` headers
- A `Tracks` dictionary (Track ID keys, all fields; sort names as `Sort Name` / `Sort Artist` / `Sort Album` / `Sort Album Artist`)
- A `Playlists` array (folder hierarchy via Persistent ID / Parent Persistent ID, with `Playlist Items` referencing trackId)
- Strings escape `&` `<` `>` as numeric character references, and file paths are percent-encoded into `file://` URLs

### Auto-export

Turning on the iTunes-compatible XML auto-export under **Settings → "ライブラリ" (Library)** automatically exports the Library XML, only when the library has changed, at these moments:

- **after 1 minute of inactivity** (60 seconds since the last change and the last key / mouse input)
- **when you switch to another app** (the window loses focus or is minimised)
- **at most 10 minutes after the first change**, even if you keep working
- **on exit**

This is handy when you always want to keep your DJ software fed with the latest library.

When an auto-export succeeds, `library.db` is backed up along with it
(toggle it under [library backups](../install/) in **Settings → "ライブラリ"**). The current state (on / off / output location not set) is also shown in the ⋯ menu, and clicking it opens the same settings.

## M3U / M3U8 playlists

You can import and export playlist files (`.m3u` / `.m3u8`) to exchange playlists with other players and DJ software.

### Importing

Choose **"取り込み ▾" (Import) → "M3U プレイリストを取り込む…" (Import M3U playlist)** in the toolbar and pick a file. Crateforge creates a **new playlist** from it and opens it
(named after `#PLAYLIST:` in the file, or the file name).

- Tracks are matched to the library **by file path**. On Windows / macOS differences in upper/lower case, and on macOS the two Unicode
  forms of accented / Japanese file names (NFC / NFD), are treated as the same, and the same file reached through a link or hard link counts as the same track.
- **Tracks not in the library** are imported first (like "ファイルを追加…" (Add Files); copied into the organize folder if one is set) when the file exists.
- **Tracks whose file cannot be found** are not imported, and URLs (`http://` …) are skipped. When there are any, a list is shown after the import.
  Connect the external drive and import again to include them.
- Relative paths, absolute paths, `file://` URLs and Windows `\` separators are all read. Besides UTF-8, Shift_JIS `.m3u` files made on Japanese Windows are read too.
- The import is recorded in the activity history as "create playlist"; undoing it removes the playlist (imported tracks stay in the library).

### Exporting

**Right-click** a playlist in the sidebar → **"M3U8 に書き出し…" (Export to M3U8)** (or use the **⋯ menu** for the playlist on screen) to write an `.m3u8` (UTF-8)
in the playlist order. Smart playlists export the tracks their rules match right now (folders cannot be exported).

- **Relative paths (default)** — paths from the folder of the exported file to each track. It keeps working when moved together with the music folders
  (tracks on another drive are written with absolute paths).
- **Absolute paths** — the track locations as they are, for reading the file in another app without moving anything.

The audio files are not copied. For CDJ USB sticks use [Export to USB](../usb-export/) (it does not write an M3U8).

## Importing from a CD (ripping)

From **"取り込み ▾" → "CD を取り込む…" (Rip CD)** in the toolbar, you can import a physical CD (track info is fetched automatically from MusicBrainz, and cover art from the Cover Art Archive).

1. Choose the **"ドライブ" (Drive)** and click "🔍 ディスクを検出" (Detect Disc). Connected CD drives (e.g. `E:` on Windows, `/dev/sr0` / `/dev/cdrom` on Linux) are listed automatically, and the drive that was last read successfully is remembered as the next default. If yours isn't listed, pick "その他…" (Other) to type it manually (fallback defaults when nothing is detected: Linux: `/dev/cdrom`, macOS: `disk1`, Windows: `D:`)

   While the app is running, CD drives are watched automatically: inserting a disc shows a "CD を検出しました" (CD detected) dialog, and clicking "取り込む" (Import) opens Rip CD with that drive selected.
2. The TOC is read and candidate albums from MusicBrainz are displayed automatically
3. Re-pick the release if needed, and select the tracks
4. Specify the **"形式" (Format)** (FLAC / ALAC / MP3 / WAV) and the **"出力先" (Output)** folder, then click "▶ 取り込み開始" (Start Ripping)
5. While ripping, a progress card appears at the bottom right (above the player bar), showing an overall progress bar, "track n / total", the current track, and the stage (reading / encoding). Click it (or press Enter) to open the log
6. When done, it is added to the library automatically (when the option is on; a disc whose album artist is Various Artists is added as a compilation). A short chime plays on completion (a lower tone on failure); you can turn it off in **Settings → General → "CD rip completion sound"** (labeled 「CD 取り込みの完了音」 in the UI)

:::caution
Under WSL2, a physical CD isn't visible directly, so you need to attach the drive to WSL2 with `usbipd-win`.
The Windows build does not bundle `discid` (libdiscid), but "ディスクを検出" (Detect Disc) still works because it reads the TOC directly via the OS IOCTL and computes the MusicBrainz Disc ID in-house. Entering the TOC manually is a fallback for environments where neither libdiscid nor IOCTL is available.
:::

## Using your tracks on a CDJ

Playlists of the tracks you imported can be exported to a USB stick for CDJ / XDJ players, optionally with your Traktor cues and grids. See [USB export (CDJ / rekordbox-compatible)](../usb-export/).
