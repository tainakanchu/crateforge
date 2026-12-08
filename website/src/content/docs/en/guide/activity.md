---
title: Activity History and Undo
description: See the history of changes to tracks and playlists, and undo them.
---

Crateforge keeps changes to tracks and playlists in an **activity history**. A mistaken change can be reverted with **Undo**.

## Undo

After an operation that can be undone, a toast "{summary} **[Undo]**" appears for 8 seconds. Click it to revert the change. Operations that cannot be undone show only the summary.
Changes made in one go, such as saving in Get Info, are grouped into one entry.
Up to 3 of these toasts are shown at once; repeating the same kind of operation (such as changing ratings one after another) replaces a single toast. Earlier operations can still be undone from the history.

## Viewing the history

Open it with **History** (clock icon) at the bottom of the sidebar. Each row shows the summary, time, count and source (desktop / API).
Expand a row to see what changed (target · field: before → after). Changes made through the API are recorded too (without a toast).

The history keeps the latest 1000 entries per source (desktop / API) or 90 days.

## What can and cannot be undone

- **Undoable**: editing track info (including Key override), ratings, adding / removing genre tags and Tags, adding / removing / reordering playlist tracks, renaming / creating / deleting playlists (not folders), changing smart playlist criteria.
- **Recorded only**: setting / removing artwork, deleting folders, undo operations themselves, and operations on more than 5000 items. These show "Can't undo", with the reason in a tooltip.
- Deleting tracks, moving files and sync are not recorded yet.

## When things have changed

Undo **applies the inverse change again** to the current state (for tracks, file tags are written back too; files are not moved).
If the same item was changed in another way since, or the target is gone, nothing is changed and you see "Can't undo because of changes".
**Details** shows which items differ (the recorded value and the current one).
Choose **Undo the non-conflicting items** to revert only the items that still match.

An undo is recorded as a new entry, and the original becomes "Undone" (it cannot be undone again).

## From the API

You can list the history and undo from the API too. See [Built-in API server](../api-server/#activity-history-and-undo).
