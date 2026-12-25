import { test } from "vitest";
import { covers } from "behoove";
import assert from "node:assert/strict";
import {
  DEFAULT_NAME_MAX,
  NO_ACTIVE_SEARCH,
  defaultSmartName,
  saveSearchTarget,
  withSearchScope,
} from "../../src/lib/saveSearch.ts";
import { resolveTrackListQuery, type TrackListState } from "../../src/lib/trackListQuery.ts";
import { COMMAND_SPECS, commandEnabled, type CommandContext } from "../../src/commands/actions.ts";
import type { SmartCriteria } from "../../src/types/smart.ts";
import { commandPalette } from "./commandPalette.test-stories.ts";
import { search } from "./search.test-stories.ts";

const base: TrackListState = {
  viewMode: "library",
  selectedPlaylistId: null,
  playlistIsSmart: false,
  searchQuery: "",
  searchScope: "playlist",
  filterTags: [],
  sortField: "artist",
  sortOrder: "asc",
};

const playlists = [
  { playlistId: 1, name: "Warmup", persistentId: "PID1" },
  { playlistId: 2, name: "No PID", persistentId: null },
];

const q = (over: Partial<TrackListState>) => resolveTrackListQuery({ ...base, ...over });

test("ライブラリ検索は検索欄 + 絞り込みチップのクエリだけを保存する", () => {
  covers(search.stories.savedSearchMatchesSameTracks);
  assert.deepEqual(
    saveSearchTarget(q({ searchQuery: " bpm:120-128 ", filterTags: ["genre:House"] }), playlists),
    { query: "bpm:120-128 genre:House", scope: null },
  );
  // プレイリスト表示中でも検索範囲が「ライブラリ全体」ならライブラリ検索。
  assert.deepEqual(
    saveSearchTarget(
      q({ viewMode: "playlist", selectedPlaylistId: 1, searchQuery: "house", searchScope: "library" }),
      playlists,
    ),
    { query: "house", scope: null },
  );
});

test("プレイリスト内の検索はそのプレイリストを範囲として持つ", () => {
  covers(search.stories.savedSearchMatchesSameTracks);
  assert.deepEqual(
    saveSearchTarget(q({ viewMode: "playlist", selectedPlaylistId: 1, searchQuery: "house" }), playlists),
    { query: "house", scope: { playlistId: 1, persistentId: "PID1", name: "Warmup" } },
  );
  assert.equal(
    typeof saveSearchTarget(
      q({ viewMode: "playlist", selectedPlaylistId: 2, searchQuery: "house" }),
      playlists,
    ),
    "string",
  );
});

test("検索していない・曲の一覧が無いビューでは保存できない", () => {
  assert.equal(saveSearchTarget(q({}), playlists), NO_ACTIVE_SEARCH);
  assert.equal(saveSearchTarget(q({ searchQuery: "   " }), playlists), NO_ACTIVE_SEARCH);
  for (const viewMode of ["inbox", "recent", "history"] as const) {
    assert.equal(saveSearchTarget(q({ viewMode, searchQuery: "house" }), playlists), NO_ACTIVE_SEARCH);
  }
  assert.equal(saveSearchTarget(undefined, playlists), NO_ACTIVE_SEARCH);
});

test("名前の初期値はクエリ (プレイリスト内なら名前付き、長ければ切り詰める)", () => {
  assert.equal(defaultSmartName({ query: "rating:4-5  bpm:90-120", scope: null }), "rating:4-5 bpm:90-120");
  assert.equal(
    defaultSmartName({ query: "house", scope: { playlistId: 1, persistentId: "P", name: "Warmup" } }),
    "Warmup: house",
  );
  const long = defaultSmartName({ query: "x".repeat(200), scope: null });
  assert.equal(long.length, DEFAULT_NAME_MAX);
  assert.ok(long.endsWith("…"));
});

test("プレイリスト内の検索は「プレイリストに含まれる」を先頭に足す", () => {
  covers(search.stories.savedSearchMatchesSameTracks);
  const criteria: SmartCriteria = {
    matchAll: true,
    rules: [{ field: "anyText", op: "contains", value: "house" }],
    groups: [],
    limit: null,
    sortBy: null,
    sortDesc: false,
  };
  assert.deepEqual(withSearchScope(criteria, { query: "house", scope: null }), criteria);
  assert.deepEqual(
    withSearchScope(criteria, {
      query: "house",
      scope: { playlistId: 1, persistentId: "PID1", name: "Warmup" },
    }).rules,
    [
      { field: "playlist", op: "is", value: "PID1" },
      { field: "anyText", op: "contains", value: "house" },
    ],
  );
});

test("コマンド saveSearchAsSmart は検索中だけ有効で、ダイアログを開く", () => {
  covers(commandPalette.stories.unavailableCommandsDoNotRun);
  const opened: unknown[] = [];
  const ctx = {
    playlists: [{ playlistId: 1, name: "Warmup", isFolder: false, isSmart: false, persistentId: "PID1" }],
    trackListQuery: q({ searchQuery: "house" }),
    ui: { openSaveSearch: (t: unknown) => opened.push(t) },
  } as unknown as CommandContext;
  assert.equal(commandEnabled("saveSearchAsSmart", ctx), true);
  COMMAND_SPECS.saveSearchAsSmart!.run!(ctx);
  assert.deepEqual(opened, [{ query: "house", scope: null }]);

  const idle = { ...ctx, trackListQuery: q({}) } as CommandContext;
  assert.equal(commandEnabled("saveSearchAsSmart", idle), NO_ACTIVE_SEARCH);
});
