---
title: DJ analysis
description: Analyzing BPM / Key (Camelot) / Energy / loudness / similarity with a pure-Rust DSP, and how to use it.
---

Crateforge performs DJ-oriented audio analysis with a **pure-Rust DSP**.
Without depending on external tools, it estimates **BPM / Key (Camelot) / Energy / loudness** and a similarity vector.

> Screenshots to be added

## What gets analyzed

| Metric | Description |
|---|---|
| **BPM** | Detects tempo automatically. Lets you find tracks that are easy to mix. |
| **Key (Camelot)** | For harmonic mixing, shows the key in Camelot notation (e.g. `8A`). |
| **Energy** | Quantifies a track's drive. Lets you design the flow of a set. |
| **Loudness** | The volume level. Used for rendering the real waveform and for normalization. |
| **Similarity vector** | An internal representation for pulling in tracks with a similar vibe. |

Of the analysis results, **Key / Energy** can be shown as columns in the track table and are also shown in Now Playing.

### Key notation and manual override

- **Notation** — In **Settings → "一般" (General) → "Key 表記" (Key notation)**, choose how keys are displayed:
  **Camelot** (`8A`) / **Open Key** (`1m`) / **Classic** (`Am` / `F#m`).
  Only the display changes; stored values, compatibility checks and search stay in Camelot. Search accepts any notation: `key:8A`, `key:1m` and `key:Am` all match the same keys.
- **Which key is used** — the first of: your manual override, the key in the file (read from its tags on [import](../import/)),
  and the analysis result. A track that has not been analyzed still shows the key from its file.
- **Manual override** — If the key is wrong, pick the correct one in the **Key** field of the track editor (right-click → "情報を見る / 編集" (Get Info / Edit) / `Ctrl + I`).
  The override is stored separately from the analyzed value and **survives re-analysis**. To clear it, choose "ファイルのキーを使う（上書きなし）" (use the file's key) for a track with a key in its file,
  or "解析値を使う（上書きなし）" (use the analyzed value) otherwise
  (when editing several tracks: "上書きなし（ファイルのキー、無ければ解析値）" — no override).
  When editing one track that has a key in its file, "ファイル: 5A" (file) and "解析値: 8B" (analyzed) are shown next to the field.
  Overridden keys are shown with a `*` in the track table.
- When a track has an override, the **override** is used everywhere: display, search (`key:` / `key:compat:`), smart playlists,
  Similar, Set Lint, Assist, USB export and the file-tag (InitialKey) write-back.
- **Server-to-server sync** ("サーバーから取り寄せ" (fetch from server)) carries the override as an **edited value**, like ratings and titles.
  Fetching and re-syncing bring the main server's overrides to this PC, and overrides you set or clear here are sent with "母艦へ書き戻す" (write back to the main server).
  If both sides set different values, the write-back confirmation lets you choose which one to keep as **Key（手動上書き）** (Key, manual override).
  The override is never sent as an analyzed value, so the other side's analysis stays as it is.
  Overrides are not synced with a main server older than v0.13.0 (overrides on this PC are left as they are).
  The key read from the file is simply copied from the main server and does not appear in the write-back confirmation.

### Key colours

- Keys are shown as **chips in Camelot colours** in the track table, the track editor (file key and analyzed value) and the right rail (Crate / Similar / Now Playing).
  Each number has its own hue; A (minor) is darker and B (major) is brighter. Changing the key notation does not change the colour.
  The colours match the Camelot wheel on this site.
- While a track is playing, the Key column of the track table faintly highlights the chips of **keys that mix well with it**
  (the same key, ±1 on the same ring, and A⇄B on the same number). The check is the same as Similar's key compatibility.

## When analysis runs

Analysis runs in the background only for "the tracks you use often." It is triggered by either of the following.

- When you **play** a track
- When you run **"解析" (Analyze)** via right-click

Analyzed BPM / Key are also **written to the actual file tags** when you edit a track (BPM and InitialKey).
The analyzed key is written only to files without a key; a key already in the file is not overwritten
(see [Library import](../import/) for details).

Progress is shown in the toolbar. Rather than analyzing your entire library at once,
it focuses on the tracks you actually use, so it works without waste.

## Similarity-based curation (Similar Digging)

The **"似た曲" (Similar)** tab in the right rail suggests "next moves" based on analysis values.

- Right-click a track and choose **"似た曲を探す" (Find similar)** (or press `Ctrl/Cmd + Shift + S`) to show candidates that are
  **Camelot-key compatible + close in tempo**.
- The base track can be the selected track or the playing track; unpin it and it follows whatever is playing.

### Digging further (history)

Choosing **"Set as base"** on a candidate row makes that track the new base so you can keep digging.

- **Back / Forward** and the **breadcrumb** move through the base-track history of the session.
  Clicking a breadcrumb jumps back to that point (Clear resets the history).

### Why it is similar (reason chips)

Each candidate carries chips describing its relation to the base track.

- **Key** — the candidate's Camelot key (shown as `8A → 9A` when it differs from the base)
- **BPM** — the difference from the base (`BPM +1.5` / `BPM -2.0%`, etc.)
- **Energy** — the difference from the base (`Energy +0.08`, etc.)
- **Harmonic** — the key is harmonically compatible
- **d=** — the distance in the similarity vector space

### Filters

- **"キー互換" (Harmonic)** — Camelot-compatible keys only (independent of the BPM filter)
- **BPM tolerance** — the allowed difference relative to the base
- **"エネルギー近い" (Energy close)** — only an Energy difference of 0.15 or less
- **Exclude tracks in the Crate** / **exclude the same artist** / **★★★ and above only**

These filters are saved and carried over to the next launch.

### Row actions

Each row offers **Preview / set as the dig base / play next / add to the Crate**.
Candidates can also be dragged and dropped into the Crate, and double-clicking previews them.
"すべて Crate に追加" (add all to Crate) below the list adds every candidate at once; when everything has been added it is disabled and reads "すべて追加済み" (all added).

## Search filter syntax

You can also filter by analysis values in search (AND-combined with text search and other field filters).

```text
bpm:120-128
key:8A
key:compat:8A
energy:60-100
analyzed:no
```

- A single `bpm:` value matches ±2 and prefers the analyzed value (falling back to the track's BPM tag).
- `key:compat:8A` narrows to **every key that mixes harmonically with 8A** (8A / 8B / 7A / 9A).
  The base key can be written in any notation (`key:compat:1m` / `key:compat:Am`). It uses the same logic as the Similar tab, so the two never disagree.
- `energy:` accepts either 0–1 or 0–100.
- `analyzed:yes` / `analyzed:no` separates analyzed from not-yet-analyzed tracks.

For the full syntax, including filters on artist, year, and rating, see [search syntax](../customize/).

## Integration with Smart Playlists and AI curation

- You can use BPM / Key / Energy in [Smart Playlist](../smart-playlists/) rules.
- The [built-in API server](../api-server/) also returns analysis results and similar tracks, so AI curation such as dj-curator can leverage analysis values as a bonus.

:::note
The basic policy is to curate **primarily by metadata** (rating / genre / era),
and to treat BPM / Key / Energy as a "use-it-if-you-have-it bonus."
:::
