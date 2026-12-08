---
title: Activity History and Undo
description: See the history of changes to tracks and playlists, and undo them.
---

Crateforge keeps changes to tracks and playlists in an **activity history**. A mistaken change can be reverted with **Undo**.

## Undo

After an operation that can be undone, a toast "{summary} **[Undo]**" appears for 8 seconds. Click it to revert the change. Operations that cannot be undone show only the summary.
Changes made in one go, such as saving in Get Info, are grouped into one entry.
Up to 3 of these toasts are shown at once; repeating the same kind of operation (such as changing ratings one after another) replaces a single toast. Earlier operations can still be undone from the history.

**Undo** in the command palette, or `Ctrl+Z` (`Cmd+Z` on macOS), also reverts the latest operation that can be undone. Press it again to go back one more.
While you are editing text in a field, `Ctrl+Z` still undoes the typing.

## Viewing the history

Open it with **History** (clock icon) at the bottom of the sidebar. Each row shows the summary, time, count and source (desktop / API / sync). Writeback, sending to and evicting from the mothership show as "sync".
Expand a row to see what changed (target · field: before → after). Changes made through the API are recorded too (without a toast).

The history keeps the latest 1000 entries per source (desktop / API / sync) or 90 days.

## What can and cannot be undone

- **Undoable**: editing track info (including Key override), ratings, adding / removing genre tags and Tags, adding / removing / reordering playlist tracks, renaming / creating / deleting playlists (not folders), changing smart playlist criteria.
- **Undoable with conditions**:
  - Organizing (moving) a file after an edit: moved back to the original path if the moved file is unchanged and the original path is free.
  - "Locate file…": the link is restored if the original file still exists.
  - Writeback to the mothership: only the values pulled from the mothership can be undone. Values sent to the mothership are not reverted (edit them locally and write back again).
- **Recorded only**: setting / removing artwork, deleting folders, undo operations themselves, operations on more than 5000 items, deleting tracks, sending tracks / analyses to the mothership, and evicting. These show "Can't undo", with the reason in a tooltip.

## When things have changed

Undo **applies the inverse change again** to the current state (for tracks, file tags are written back too; files are not re-organized).
If the same item was changed in another way since, or the target is gone, nothing is changed and you see "Can't undo because of changes".
**Details** shows which items differ (the recorded value and the current one).
A moved file is not moved back if another file now sits at the original path or the moved file was changed outside Crateforge (editing its tags in Crateforge afterwards is fine).
Choose **Undo the non-conflicting items** to revert only the items that still match.

An undo is recorded as a new entry, and the original becomes "Undone" (it cannot be undone again).

## From the API

You can list the history and undo from the API too. See [Built-in API server](../api-server/#activity-history-and-undo).
