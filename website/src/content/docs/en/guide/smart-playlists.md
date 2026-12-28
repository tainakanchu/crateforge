---
title: Smart Playlists
description: How to create Smart Playlists whose contents are determined automatically by rules, and folder hierarchy.
---

A **Smart Playlist** is a playlist whose contents are determined automatically by rules (conditions).
Because it evaluates the entire library every time you open it, it is always kept up to date.

> Screenshots to be added

## Creating and editing

- Create a new one with the **＋ button → "新規スマートプレイリスト" (New smart playlist)** in the sidebar playlist header (right-clicking the blank area of the playlist list shows the same menu). To define one in Rules (YAML) instead, open the Rules panel from the same menu's **"Rules でスマートプレイリストを定義…" (Define smart playlists with Rules…)**.
- For an existing Smart Playlist, edit its rules with **right-click → "条件を編集" (Edit rules)**.
- You can also turn a search into a Smart Playlist as is (see "[Creating one from a search](#creating-one-from-a-search)" below).

## Rules

In the editor, you define rules with the following combination.

- **Field / operator / value** — one condition per row.
- **Match all / any** — combine multiple conditions with AND / OR.
- **Groups** — "Add group" creates nested rules (e.g. A and (B or C)), up to 3 levels deep.
- **Sort** — the order of the results.
- **Limit (item cap)** — limit to the first N items.

The fields available for rules include **analysis values** in addition to basic metadata.

- **BPM** / **Key (Camelot)** / **Energy** (Key is the manual override, else the key in the file, else the analysis result)
- **Play count** / **skip count** / **rating** (stars 0–5, in 0.5 steps; counted the same way as `rating:` in search — "is 3" matches 3 and 3.5 stars, "is 3.5" matches only 3.5 stars. To match exactly 3 stars, add a decimal point: "is 3.0". "Is greater than 3" means 4 stars and up, and "is at most 3" means up to 3.5 stars) / **last played**
- name / artist / album / album artist / genre / grouping / year, etc.
- **Playlist** — is / is not in another playlist (a smart target uses its evaluated result, a folder covers all playlists inside it).
  Changing the referenced playlist's rules propagates to the smart playlists that reference it.

- **Any text (same as the search box)** — contained (or not contained) in any of name / artist / album / album artist / genre / comments.
  The same check as a word typed into the search box.
- **Analyzed (1/0)** / **Missing file (1/0)** — the same as `analyzed:` / `missing:` in search (1 = yes, 0 = no).

String conditions support contains / doesn't contain / is / is not / starts with / ends with.
Genre additionally has "**がタグとして次を持つ**" (has the tag), which matches tag by tag like `genre:` in search
(`House` does not match a track whose only tag is `DeepHouse`; `Deep House` means tracks that have both the Deep and House tags).
"Contains", "is" and the others compare against the whole genre string.

### Date conditions (in the last N days)

For **date added** / **date modified** / **last played**, "**が過去…以内**" (is in the last) and
"**が過去…以内でない**" (is not in the last) specify a period relative to today
(e.g. date added is in the last 30 days, last played is not in the last 3 months).
Enter the period as a number and a unit (**日 days / 週 weeks / か月 months**; up to 36500 days / 5200 weeks / 1200 months).

- The period is counted from the moment of evaluation. A playlist is re-evaluated when you open it and when the library or playlists change
  (a result less than a minute old is reused). The track counts in the sidebar are also recounted when you return to the app
  (when the window comes to the front). A list left open is not refreshed just because the date changed; reopen it to bring it up to date.
- Days and weeks mean "24 hours × N" before now; months are calendar months in your computer's local time (on March 31, "the last 1 month" starts at the end of February).
  A date exactly on the boundary counts as "in the last".
- Tracks without the date (e.g. last played of a never-played track) do not match "in the last" but do match "not in the last"
  (the same as "doesn't contain" / "is not"). For example, "last played is not in the last 3 months" includes unplayed tracks.
- Date added is the "Date Added" imported from iTunes as-is.

### Input assistance

- **Date conditions** can be specified with the native date input.
- String conditions such as genre use a plain text input, and benefit from [CJK variant normalization](../customize/) (normalizing Traditional / Simplified Chinese and Japanese kanji / kana).

## Creating one from a search

Try conditions in the search box, and when the result looks right, save it as a **dynamic** Smart Playlist
(it keeps following library changes after you save it).

- While searching (there is text in the search box or a filter chip), click the button at the right end of the search box (slider icon)
  or choose **"検索をスマートプレイリストとして保存…" (Save search as smart playlist…)** in the command palette.
- Choose a name (the search text by default) and save: the Smart Playlist is created and opened (the search text and filter chips are cleared).
  The creation is recorded in the [activity history](../activity/) and can be undone.
- If you were searching inside an open playlist ("このプレイリスト" / this playlist), "is in playlist (that playlist)" is added to the rules.
- The rules use "match all" and are converted so that they match **the same tracks** as the search.

| Search | Smart Playlist rule |
|---|---|
| `daft` (no field) | Any text contains `daft` |
| `artist:` / `album:` / `albumartist:` / `comment:` | Artist / album / album artist / comments contains the value |
| `genre:house` | Genre has the tag `house` |
| `bpm:120-128` (`bpm:128` is 126–130) | BPM ≥ 120 and ≤ 128 |
| `year:2015-2020` / `energy:60-100` | ≥ and ≤ on year / energy (energy converted to 0–1) |
| `rating:4`, `rating:3.5`, `rating:4-5`, `rating:>=3`, … | = / ≥ / ≤ on rating (counted the same way as search). When the range includes 0 stars (`rating:0`, `rating:<=2`), "rating is empty" is added with "match any", because search counts unrated tracks as 0 stars |
| `key:8A` (`key:Am` etc. are converted to Camelot) | Key is 8A |
| `key:compat:8A` | A "match any" group: key is 7A / 8A / 8B / 9A |
| `analyzed:yes` / `missing:no` | Analyzed = 1 / missing file = 0 |

The following search terms cannot be expressed with the same meaning, so a search containing them **cannot be saved**
(the dialog lists the terms and the reasons; it never saves only part of the search and loosens the filter).

- `tag:` (tags are not available as Smart Playlist rules yet)
- Text containing `%` or `_` (search treats them as wildcards)
- `key:` values that can't be read as a key

:::note
Only when [variant normalization](../customize/) is "Off", case handling of full-width letters differs slightly from search
(search ignores case only for ASCII letters, while Smart Playlists ignore it for full-width letters too). With the default setting they are the same.
:::

## Folder hierarchy

Like regular playlists, Smart Playlists can be placed in the **folder hierarchy** in the sidebar.
Folders can be collapsed / expanded by clicking, and that state is saved and kept across restarts.

When you delete a folder (right-click → "削除…" (Delete…)), the confirmation dialog lets you choose between
**"フォルダだけ削除し、中身は残す" (delete only the folder; its playlists move up one level)** and **"中身ごと削除" (delete it with everything inside)**.
Tracks themselves stay in the library either way.

:::note
Smart Playlists in an iTunes XML have their criteria converted on import (see [Library import](../import/)).
For a library you have already imported, **"取り込み ▾" → "スマートプレイリストを復元…" (restore smart playlists)** in the toolbar sets just the criteria again.
:::
