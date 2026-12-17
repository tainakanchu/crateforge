---
title: Installation
description: Downloading Crateforge, first launch, in-app auto-update, and creating shortcuts.
---

Crateforge supports Windows / macOS / Linux. The latest version is available from
[Releases](https://github.com/tainakanchu/crateforge/releases/latest) on GitHub.

> Screenshots to be added

## Download and distribution formats

| OS | Distribution format | Notes |
|---|---|---|
| **Windows** | standalone `.exe` / portable `.zip` / `.msi` / setup `.exe` | Supports in-app auto-update |
| **macOS** | `.dmg` (Apple Silicon native) | Supports in-app auto-update. Signed (self-signed or ad-hoc) but **not notarized**, so the first launch requires bypassing Gatekeeper |
| **Linux** | `.AppImage` (single file) / `.deb` | `.AppImage` supports in-app auto-update |

### Windows

- **Installer (setup `.exe` / `.msi`)** — a standard installation.
  Creating a **desktop shortcut from the installer is off by default** (enable it during installation if you want one).
- **Portable (`.zip`)** — just unzip and launch `crateforge.exe`. No installation required.

With either version, in-app updates normally just **swap the exe in place and restart**, so they are fast and
do not trigger SmartScreen warnings (v0.6.3 and later).

:::caution
**Updating to v0.12.0 goes through the installer.** This release changes things outside the exe itself
(the app's permission set, its capabilities), so an in-place swap is not enough. The in-app updater downloads and
launches the installer for you — just follow the prompts. (Portable installs keep updating by replacing the zip as before.)
:::

### macOS

The app is signed (self-signed or ad-hoc) but not notarized by Apple, so Gatekeeper shows a warning on first launch.
Bypass it in one of the following ways. This is needed only once; versions installed by the in-app updater do not need it.

- In Finder, **right-click** the `.app` and choose **"Open"** (on macOS 15 and later, close the warning and use **System Settings → Privacy & Security → "Open Anyway"**)
- Or, in a terminal, run `xattr -cr /Applications/Crateforge.app`

The in-app updater replaces the `.app` in place, so the folder that contains it (usually `/Applications`) must be writable.
When the app runs from the mounted dmg, runs straight from Downloads without being moved (App Translocation: it runs
quarantined from another location), or the folder is not writable, the updater opens the release page instead.

### Linux

- For `.AppImage`, make it executable and launch it (`chmod +x ./Crateforge*.AppImage && ./Crateforge*.AppImage`).
- Install `.deb` with your package manager.

When running as an `.AppImage`, the in-app updater replaces the AppImage file in place (the folder that contains it must be writable).
The file name is kept, so shortcuts and launcher entries keep working (the version number in the file name stays the old one).
The `.deb` is not updated in-app.

## First launch

1. Launching the app opens an empty library.
2. If you already have an `iTunes Library.xml`, import it with **"取り込み ▾" (Import) → "iTunes XML を取り込む…" (Import iTunes XML)** in the toolbar ([Library import](../import/)).
3. If you don't have an XML, you can import your own music files directly with **"ファイルを追加" (Add Files)**.

The source of truth for the library lives in SQLite (WAL), so after the first import it opens instantly every time after that.

## In-app auto-update

When a new GitHub Release is published, you are notified by a **non-blocking banner** at the top of the window.
The release notes (bilingual, Japanese + English) can be reviewed in a collapsible view.

You have the following options for applying an update.

- **Update now** — download and apply it on the spot, then restart.
- **Update when closing** — keep using the current version, and **apply automatically when you close the window** (so your work isn't interrupted at startup).

:::note
- **Windows** — swaps the exe in place (versions that require the installer launch the installer).
- **macOS** — swaps the `.app` in place.
- **Linux** — swaps the AppImage in place, only when running as an `.AppImage`. The `.deb` is updated manually.

When an in-place update is not possible (the `.deb`, a folder that is not writable, etc.), the button becomes "Download" and
opens [Releases](https://github.com/tainakanchu/crateforge/releases/latest); download the new version manually and replace it.
:::

:::caution
In-app updates on macOS / Linux arrived after v0.25.0. If you are on v0.25.0 or earlier on macOS / Linux, update manually from
[Releases](https://github.com/tainakanchu/crateforge/releases/latest) once; after that the app updates itself.
:::

## Library backups

Analysis results, skip counts, Smart Playlist criteria, and sync state are not part of the iTunes-compatible XML.
The library itself (`library.db`), which holds all of that, is managed under
the backup section of **Settings → "ライブラリ" (Library)**.

- **今すぐバックアップ (Back up now)** — saves the whole `library.db` (you can choose the destination).
- **バックアップから復元… (Restore from a backup…)** — replaces the current library with the backup you pick.
  An integrity check runs first, so a corrupted file never overwrites your library.
- **整合性チェック (Integrity check)** — checks `library.db` for corruption (`PRAGMA integrity_check`).
- **最適化 (VACUUM) (Optimize)** — reclaims space from deleted rows and reorganizes the file.
  With many tracks this can take a few seconds to a few tens of seconds.
- **技術情報を再読み取り (Re-read technical info)** — re-reads bitrate, sample rate, file size and codec from the
  files, only for tracks that don't have them yet (e.g. imported by an older version). Your edited metadata is not changed.
- **自動エクスポート時にあわせてバックアップ (Back up alongside auto-export)** (on by default) — backs up
  `library.db` whenever the iTunes-compatible XML [auto-export](../import/) succeeds.
  Automatic backups keep the **5 most recent** and are skipped if the last one is less than 30 minutes old.

:::caution
Restoring replaces your library and cannot be undone (a confirmation dialog is shown).
Some state — tokens, for instance — is only read at startup, so **you must restart the app after restoring**.
:::

## Library text snapshot

You can write the library's contents (tracks, albums, playlists, analysis values, tags) to a folder as JSON files split for easy searching.
The format is easy to read with `grep`, `jq` or an AI agent, and changes show up as small diffs.

:::note
The text snapshot **does not replace the `library.db` backup**. It is a readable copy you can search, with history,
and it cannot be restored from. To get your library back, use the `library.db` backup above.
:::

Turn on **テキストスナップショット (Text snapshot)** under **Settings → ライブラリ (Library)** and pick an output folder;
the snapshot is written whenever the iTunes-compatible XML [auto-export](../import/) succeeds and when the app starts
(skipped if the last attempt was less than 30 minutes ago; after a failure it is not retried for 30 minutes either).
**今すぐ書き出す (Write now)** writes it manually at any time.

- The folder gets `index.json` (the catalogue), `README.md` (how to read it), `artists/` and `playlists/`.
  The app manages the contents of `artists/` and `playlists/`, so files for things removed from the library are removed too. Other files are left alone.
- File paths (which can include your user name) are not written. The values of smart playlist "location" conditions are hidden too.
- Play counts, skip counts, last played dates and file sizes are not written (they would change the files every time you listen).
- Choose an empty folder or one used only for the snapshot. If the folder holds other JSON files (from another app, for example) you get an error and nothing is written.
- With the sync method **なし (None)** the app only writes to the folder. Pick a OneDrive / Google Drive sync folder to get it into the cloud.

### Saving to a private GitHub repository

With the sync method **git**, the app commits the changes after writing and pushes if the branch has an upstream.

1. Create a **private** repository on GitHub (for example `my-library-snapshot`).
2. Clone it locally (for example `gh repo clone <you>/my-library-snapshot`). Pushing uses your git credentials,
   so set them up with `gh auth setup-git` or similar (the app does not hold any token).
3. Choose the cloned folder (the top folder of the repository) as the output folder and set the sync method to **git**.

- Only `README.md`, `index.json`, `artists/` and `playlists/` are committed. A subfolder of a repository cannot be the output folder.
- Write to one repository from **one PC only**. If another PC also writes to it, pushes are rejected
  (bring the changes in with `git pull --rebase` in that case).

:::caution
If the output folder is not a git repository you get an error (the app does not create repositories).
Before pushing, the app checks the GitHub repository's visibility (with the `gh` command, or the GitHub API if `gh` is not available) and **never pushes to a public repository**.
If the check fails (a network error or an API rate limit, for example), it commits without pushing and shows an error; the commits are pushed the next time the check succeeds. When `gh` is not available and the API cannot see the repository (it is private), it pushes and shows "公開範囲を確認できませんでした" (could not check the visibility).
:::

## Shortcuts (desktop)

The Windows installer **does not create a desktop shortcut by default**.
If you want one, enable the option during installation.
