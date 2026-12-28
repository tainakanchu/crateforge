---
title: USB export (CDJ / rekordbox-compatible)
description: Export playlists to a USB stick that CDJ / XDJ players read. The external rbx-cli tool, importing Traktor cues/grids, syncing and ejecting, and caveats.
---

You can export playlists and folders to a **rekordbox-compatible USB stick that CDJ / XDJ players read**: audio files, analysis (beat grid / waveforms / key), cue points, playlists and artwork.
An export works as a **sync**: from the second time on, only the tracks that changed are rewritten.

> Screenshots to be added

:::caution[Experimental feature]
rekordbox, CDJ and XDJ are trademarks of AlphaTheta Corporation. Crateforge and rbx-cli are **not affiliated** with or endorsed by AlphaTheta.
This feature has **not yet been tested on real CDJ / XDJ hardware by the developers**. Before relying on it at a gig, check loading, cue positions and grids on your own players.
:::

## Exporting

1. In the sidebar, **right-click a playlist or folder → "USB に書き出し…"** (Export to USB), or use the toolbar's **⋯ menu → "USB に書き出し…"** (the dialog opens with the playlist currently shown preselected).
2. Choose the **playlists to export**. Selecting a folder exports its playlists **with the hierarchy**. Smart playlists are exported with their contents at the time of the export.
3. Choose the **destination**: pick a USB stick or SD card from the list of connected ones, or any folder with "フォルダ…" (Folder…). Internal drives, network shares and Google Drive (Google Drive for desktop) are not listed; pick them with "フォルダ…" to export there. The last destination is remembered.
4. Set the **options** (below).
5. **"計画を確認"** (Review plan) builds a plan without writing anything to the stick: tracks to copy / reuse, where analysis comes from (new / cache / reused from the stick), bytes to copy and free space (checked against the drive holding the destination, whether it is a USB stick or any folder), Traktor matching, tracks whose cues/grids changed on a CDJ and will be kept, missing files (tracks whose existing copy on the stick will be kept) and warnings.
6. **"書き出す"** (Export) starts it. Progress is shown per stage (prepare → analysis & tags → change check → copy to USB → databases → verify → publish).
7. When it finishes, **"取り出し"** (Eject) safely ejects the stick (listed volumes only; never forced).

You can close the dialog while it runs. Progress is shown on a card at the bottom right (above the player bar); click it to return to the dialog.
**"中止"** (Cancel) stops at the next track boundary. Whether cancelled, failed or unplugged, **the stick keeps its previous contents** (the new contents are staged and switched over in one step).
If Crateforge is force-quit or crashes during an export, rbx-cli notices and cancels the export too (it does not keep writing to the stick unattended).

### Options

| Option | Meaning |
|---|---|
| **対象のプレーヤー** (Target players) | **最近の機種** (Recent models, default) / **古い機種** (Older models). See "Using older players" below. Remembered per USB stick |
| **Traktor のキュー/グリッドを使う** (Use Traktor cues/grids) | See "Traktor cues and grids" below. Off by default |
| **アートワークを書き出す** (Export artwork) | Exports the image embedded in each audio file, resized for the players |
| **USB から消す** (Remove from USB) | Removes tracks an earlier export wrote that this export no longer contains (playlists always match this export) |
| **CDJ で変更したキュー/グリッドを優先する** (Prefer cues/grids changed on a CDJ) | Tracks whose cues or grid were changed on a CDJ since the last export keep the stick's cues/grid (see "Cues/grids changed on a CDJ" below). Off by default (cues/grids changed on a CDJ are overwritten with Traktor's) |
| **デバイス名** (Device name) | The name players show. Leave empty to keep the current one |
| **詳細設定** (Advanced) | Location of Traktor's `collection.nml`, MP3 offset (ms) |

### What is written

- Title, artist, album, genre, comment, year, track number, disc number, play count, date added and rating (0–5 stars; half stars round up) come **from the Crateforge library**.
- The **key** is Crateforge's effective key (your manual override, else the key in the file, else the analysed key), written in rekordbox notation (`Am`, `F#m`, …). Tracks without one use the key analysed during the export.
- **BPM, beat grid and waveforms** are analysed during the export (or taken from Traktor's grid when that option is on). The displayed BPM matches the grid's tempo.
- **Tracks whose file is missing** (an external drive or NAS not connected, for example) are listed in the plan with a count and examples. They are still handed to rbx-cli and stay in their playlists:
  - a track never exported to this stick before is skipped;
  - if the stick **already holds** such a track from an earlier export, **its existing copy on the stick (audio, analysis, cues and playlist entries) is kept as it is** and the rest of the export carries on. The plan and the result list these tracks as "USB 上の既存のファイルを残す（残した）曲" (existing files on the stick kept). Connect the drive (or fix the track's location) and export again to update them. Even with "USB から消す" (Remove from USB) on, a track whose file is merely missing is never deleted from the stick.
- **Tracks whose audio cannot be read, converted or copied** are left out, and the rest of the export carries on. The result lists them as "書き出せなかった曲" (tracks that could not be exported) with the reason; check the source files and export again.

## Using older players

Older players such as the CDJ-350, XDJ-RX (1st gen), CDJ-900/2000 and XDJ-700 cannot play FLAC or ALAC and cannot read exFAT / NTFS sticks.

- Set **対象のプレーヤー** (Target players) to **古い機種** (Older models). Tracks those players may not play as they are (FLAC, ALAC, AAC and so on) are **converted to AIFF** on the stick (MP3, WAV and AIFF are copied as they are; your original files are never changed). The choice is remembered per stick (by volume name).
- Format the stick as **FAT32 (MBR partition)**.
- The plan screen shows these lines only when they apply (they never block the export): an exFAT / NTFS stick, how many tracks will be converted to AIFF and roughly how much space that adds (a warning if it may not fit), and more than 10,000 tracks (the XDJ-RX limit).
- Switching the target and exporting to the same stick again re-converts, or copies in the original format, only the affected tracks.

## Traktor cues and grids

Crateforge itself does not store cues or beat grids. With **"Traktor のキュー/グリッドを使う"** on, every export reads Traktor's **`collection.nml`**, matches tracks by **file path**, and writes Traktor's cues and grids to the stick (nothing is saved to the Crateforge library).

- `collection.nml` is **auto-detected** as the newest `Documents/Native Instruments/Traktor <version>/collection.nml`. If yours is elsewhere, set it under Advanced (or **Settings → USB 書き出し**).
- Tracks whose path differs are matched only when **file name and file size** match exactly one Traktor track. The plan shows matched / unmatched counts with examples.
- On macOS, a clone or backup volume holding **the same path** can make it unclear which Traktor track is meant. Then the one on the startup volume is used; if none is on the startup volume, **that track gets no Traktor cues or grid** (the plan lists it under "候補が複数" — several candidates).
- Mapping:
  - Grid markers → beat grid (constant tempo at Traktor's BPM; several markers become several anchors)
  - Cue / fade-in / fade-out / load → cue points; loops → loops
  - Hot cues 1–8 → hot cues A–H; cues not on a hot cue → memory cues
  - Cue names → cue comments
- For **tracks not found in Traktor**, or when the option is **off**, no cues or grids are sent: cues already on the stick are kept, and the grid comes from analysis.
- Tracks that match **follow Traktor**: if a track has no cues in Traktor, its cues on the stick are removed.

### MP3 offset

Traktor and rekordbox / CDJ treat the start of MP3 decoding differently, so **MP3 cues and grids can be off by tens of milliseconds**.
**"MP3 オフセット (ms)"** (MP3 offset) under Advanced shifts the cues/grids imported from Traktor for MP3 files (positive = later, negative = earlier). The default is **0 ms**.
Because the shift can depend on the file and encoder, **calibrate the value on real hardware**; Crateforge does not ship a guessed value.

### Cues/grids changed on a CDJ

When you save cues to the stick or change a beat grid on a CDJ, the analysis files on the stick change. What the next export does with them depends on the option **"CDJ で変更したキュー/グリッドを優先する"** (Prefer cues/grids changed on a CDJ):

- **Off (default)**: tracks that get Traktor's cues/grids are **overwritten with Traktor's cues/grids**, including tracks changed on the CDJ (the export does not stop). The changes made on the CDJ are lost from the stick.
- **On**: **only the tracks changed on the CDJ keep the stick's cues and grid**; the other tracks get Traktor's cues/grids. The plan shows how many tracks will be kept, and the result shows "CDJ で変更されたキュー/グリッドを保持した曲: N" (tracks whose CDJ cues/grid were kept) and lists them.

:::caution[CDJ changes are kept for that one export only]
Preferring the CDJ changes keeps them **for that export only**. On the next export, unless the tracks are changed on the CDJ again, **Traktor's cues/grids are written again**. To keep the CDJ changes for good, make the same edits in Traktor (or import them from the stick with rekordbox or similar).
:::

With "Traktor のキュー/グリッドを使う" off, cues saved on a CDJ are always kept.

### When an export stops for other reasons

So that nothing on the stick is lost, an export also **stops without changing the stick** in cases like these, and shows the reason (and the tracks concerned when known):

- track information, playlists or My Tags on the stick were changed or deleted in rekordbox or on a CDJ since the last export;
- the stick holds tracks or playlists exported by something other than Crateforge (rekordbox, for example), or belongs to another library;
- a track that "USB から消す" (Remove from USB) would delete is still in the stick's play history (turn "USB から消す" off and export again);
- a track whose cues were added or changed on a CDJ would be removed from the stick by this export (also select a playlist that contains it, or delete the track from the stick in rekordbox);
- another app changed the stick during the export (export again);
- a track (or its conversion) of 4 GiB or more would go to a FAT32 stick (the stick's library is not changed; format the stick as exFAT, or leave the track out);
- a track's tags, a playlist name, a My Tag name or the like is too long for the stick's databases;
- analysis files of a track already on the stick are missing or unreadable.

## Speed and caching

- **The first export is slow**: every track has to be analysed and written to the stick.
- When an rbx-cli update changes the analysis, the first export after the update is slow too: every track is analysed again (only once; audio files already on the stick are not copied again).
- Later exports reuse the **analysis cache** (on your computer; reused while a track's content and the analysis settings are unchanged) and the files already on the stick, and only copy / analyse what changed.
- Whether a track is unchanged is judged from the source file's size and modification time against the previous export, so unchanged audio files are not read again.
- **You cannot export while rekordbox is running** (it may write the same stick).

## About rbx-cli

The export itself is done by the external tool **[rbx-cli](https://github.com/tainakanchu/rbx-cli)** (built on [rbxport](https://github.com/chrisle/rbxport)).

- Crateforge only **starts rbx-cli as a separate process and talks to it in JSON**. It is not built into Crateforge and not bundled with it.
- If rbx-cli is not installed yet, **download** it from the export dialog (or **Settings → USB 書き出し (rbx-cli)**). It is fetched from the upstream GitHub release, its SHA-256 checksum is verified, and it is saved in the app's data folder.
- **rbx-cli 0.2.0 or newer** is required (if you downloaded 0.1.x before, download it again when the dialog asks).
- rbx-cli is looked up as "path set in Settings → downloaded copy", and only a version speaking a supported protocol with the required features is used (for safety, an `rbx-cli` on PATH is never picked up on its own). To use your own build, set it via **"パスを指定…"** (Set path…) in Settings.
- Release binaries exist for Windows (x86-64 / ARM64), macOS (Apple silicon / Intel) and Linux (x86-64, glibc 2.39 or newer).

:::note
rbx-cli is GPL-2.0-or-later software (its release binaries include an LGPL-3.0 component, so they are effectively GPL-3.0). Crateforge (MIT) does not link it; it only runs it as an external command.
:::
