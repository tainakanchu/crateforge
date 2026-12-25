import { test } from "vitest";
import { covers } from "behoove";
import assert from "node:assert/strict";
import {
  ACTIVITY_LIST_MAX,
  ACTIVITY_PAGE_SIZE,
  ACTIVITY_TOAST_GROUP,
  ACTIVITY_TOAST_MAX,
  analysisRefreshIds,
  listNewestActivity,
  markActivityUndone,
  mergeReloadedActivity,
  relocateFallbackToast,
  deleteFallbackToast,
  staleActivityIds,
  activityChangeHead,
  activityChangeValues,
  activityFieldLabel,
  activitySourceLabel,
  activityToastKey,
  activityToastView,
  appendActivityPage,
  canPartialUndo,
  conflictView,
  formatActivityChange,
  formatActivityTime,
  formatActivityValue,
  formatConflict,
  formatItemCount,
  isUndoRecord,
  moreChangesLabel,
  NOTHING_TO_UNDO,
  nextBeforeId,
  previewChanges,
  shouldToastActivity,
  undoResultMessage,
  createUndoLatest,
  undoStateView,
} from "../../src/lib/activity.ts";
import { upsertToastList } from "../../src/lib/toastQueue.ts";
import type { ActivitySummary, UndoResult } from "../../src/types/activity.ts";
import { activityUi } from "./activityUi.test-stories.ts";
import { rating } from "./rating.test-stories.ts";

function summary(id: number, over: Partial<ActivitySummary> = {}): ActivitySummary {
  return {
    id,
    createdAt: "2026-12-08T00:00:00Z",
    updatedAt: "2026-12-08T00:00:00Z",
    source: "desktop",
    kind: "track_edit",
    summary: `#${id}`,
    itemCount: 1,
    undoState: "available",
    undoReason: null,
    undoneAt: null,
    undoActivityId: null,
    undoOf: null,
    ...over,
  };
}

// ---- トースト ----

test("トーストは desktop の記録すべて (戻せないものも成功の知らせとして出す)、API は出さない", () => {
  covers(activityUi.stories.toastOffersUndoOnlyWhenUndoable);
  assert.equal(shouldToastActivity({ source: "desktop" }), true);
  assert.equal(shouldToastActivity({ source: "api" }), false);
  assert.equal(activityToastKey(12), "activity:12");
});

test("activityToastView: 戻せる記録だけ「元に戻す」付き。戻せない記録・記録失敗 (id 0) は成功トースト", () => {
  covers(
    activityUi.stories.toastOffersUndoOnlyWhenUndoable,
    activityUi.stories.toastsCapAtThreeAndCollapse,
  );
  assert.deepEqual(activityToastView({ id: 5, undoable: true, kind: "rating" }), {
    kind: "info",
    withUndo: true,
    key: "activity:5",
    groupKind: "rating",
  });
  // 5000 件超・アートワークなど: 要約だけ。同じ key なので、合流で戻せなくなった記録の
  // 「元に戻す」付きトーストも置き換わる。
  assert.deepEqual(activityToastView({ id: 5, undoable: false, kind: "artwork" }), {
    kind: "success",
    withUndo: false,
    key: "activity:5",
    groupKind: "artwork",
  });
  // 記録に失敗した (id 0): 操作は成功しているので、要約だけ知らせる。
  assert.deepEqual(activityToastView({ id: 0, undoable: false, kind: "track_edit" }), {
    kind: "success",
    withUndo: false,
    key: undefined,
    groupKind: "track_edit",
  });
});

test("analysisRefreshIds: 取り消しで Key の上書きが戻った曲だけ。それ以外は引き直さない", () => {
  covers(activityUi.stories.keyOverrideUndoReloadsThatTrackOnly);
  assert.deepEqual(analysisRefreshIds({ kind: "undo", analysisTrackIds: [3, 4] }), [3, 4]);
  assert.deepEqual(analysisRefreshIds({ kind: "undo", analysisTrackIds: [] }), []);
  assert.deepEqual(analysisRefreshIds({ kind: "undo" }), []);
  assert.deepEqual(analysisRefreshIds({ kind: "track_edit", analysisTrackIds: [3] }), []);
});

test("isUndoRecord: 取り消しの記録だけ", () => {
  assert.equal(isUndoRecord({ kind: "undo" }), true);
  assert.equal(isUndoRecord({ kind: "track_edit" }), false);
});

test("upsertToastList: 同じ key は同じ位置で置き換え、無ければ末尾に足す", () => {
  const a = { id: 1, key: "activity:1", message: "a" };
  const b = { id: 2, message: "b" };
  const list = [a, b];
  const replaced = upsertToastList(list, { id: 3, key: "activity:1", message: "a2" });
  assert.deepEqual(replaced, [{ id: 3, key: "activity:1", message: "a2" }, b]);
  // 元の配列は変えない
  assert.deepEqual(list, [a, b]);
  const added = upsertToastList(list, { id: 4, key: "activity:9", message: "c" });
  assert.deepEqual(
    added.map((t) => t.id),
    [1, 2, 4],
  );
});

test("upsertToastList: key なしは常に足す・同じ key の重複は 1 つにまとまる", () => {
  const list = [{ id: 1 }, { id: 2 }];
  assert.deepEqual(
    upsertToastList(list, { id: 3 }).map((t) => t.id),
    [1, 2, 3],
  );
  const dup = [
    { id: 1, key: "k" },
    { id: 2 },
    { id: 3, key: "k" },
  ];
  assert.deepEqual(
    upsertToastList(dup, { id: 4, key: "k" }).map((t) => t.id),
    [4, 2],
  );
});

test("upsertToastList: group の直前と同じ種類なら置き換え、上限を超えたら group の古いものから消す", () => {
  covers(activityUi.stories.toastsCapAtThreeAndCollapse);
  const g = { group: ACTIVITY_TOAST_GROUP, groupMax: ACTIVITY_TOAST_MAX };
  const rating = (id: number) => ({ id, key: `activity:${id}`, groupKind: "rating", ...g });
  const edit = (id: number) => ({ id, key: `activity:${id}`, groupKind: "track_edit", ...g });
  const plain = { id: 100 };
  // 評価を続けて変えると 1 枚を置き換える (同じ位置)。
  let list = upsertToastList([rating(1), plain], rating(2));
  assert.deepEqual(
    list.map((t) => t.id),
    [2, 100],
  );
  // 別の種類は足す。その後の評価は直前 (編集) と違うので足す。
  list = upsertToastList(list, edit(3));
  list = upsertToastList(list, rating(4));
  assert.deepEqual(
    list.map((t) => t.id),
    [2, 100, 3, 4],
  );
  // 上限 3 枚: group の古いもの (2) から消す。group 外のトーストは残す。
  list = upsertToastList(list, edit(5));
  assert.deepEqual(
    list.map((t) => t.id),
    [100, 3, 4, 5],
  );
  // 同じ key (合流の再送) は種類によらずその場で置き換える。
  list = upsertToastList(list, { ...rating(6), key: "activity:3" });
  assert.deepEqual(
    list.map((t) => t.id),
    [100, 6, 4, 5],
  );
  // groupKind の無い group のトースト (取り消しの衝突) は置き換えに使わない。
  const conflict = { id: 7, key: "activity:9", ...g };
  list = upsertToastList([rating(1)], conflict);
  list = upsertToastList(list, rating(8));
  assert.deepEqual(
    list.map((t) => t.id),
    [1, 7, 8],
  );
});

// ---- 一覧の読み直し ----

test("listNewestActivity: 200 件を超えて読んでいたら 200 件ずつ続けて読み、件数を減らさない", async () => {
  covers(activityUi.stories.historyReloadKeepsLoadedRows);
  const all = Array.from({ length: 450 }, (_, i) => summary(450 - i));
  const calls: Array<[number, number | undefined]> = [];
  const fetchPage = async (limit: number, beforeId?: number) => {
    calls.push([limit, beforeId]);
    assert.ok(limit <= ACTIVITY_LIST_MAX);
    const from = beforeId === undefined ? all : all.filter((a) => a.id < beforeId);
    return from.slice(0, limit);
  };
  const r = await listNewestActivity(300, fetchPage);
  assert.equal(r.list.length, 300);
  assert.equal(r.list[0].id, 450);
  assert.equal(r.list[299].id, 151);
  assert.equal(r.hasMore, true, "続きがあるので「さらに表示」を残す");
  assert.deepEqual(calls, [
    [200, undefined],
    [100, 251],
  ]);

  // 表示が少なくても最低 1 ページ。全部読めたら続きなし。
  const short = all.slice(0, 20);
  const r2 = await listNewestActivity(0, async (limit) => short.slice(0, limit));
  assert.equal(r2.list.length, 20);
  assert.equal(r2.hasMore, false);
  const r3 = await listNewestActivity(0, async (limit) => all.slice(0, limit));
  assert.equal(r3.list.length, ACTIVITY_PAGE_SIZE);
  assert.equal(r3.hasMore, true);
});

test("markActivityUndone: 元の行は取り消し済みにしてその場に残し、取り消しの記録を先頭に足す", () => {
  covers(activityUi.stories.historyUndoKeepsRowInPlace);
  const undoRec = summary(9, { kind: "undo", undoState: "unavailable", undoOf: 2, createdAt: "2026-12-09T00:00:00Z" });
  const items = [summary(3), summary(2), summary(1)];
  const next = markActivityUndone(items, 2, undoRec);
  assert.deepEqual(
    next.map((a) => a.id),
    [9, 3, 2, 1],
  );
  assert.equal(next[2].undoState, "undone");
  assert.equal(next[2].undoActivityId, 9);
  assert.equal(next[2].undoneAt, "2026-12-09T00:00:00Z");
  assert.equal(next[2].summary, "#2", "元の記録の要約のまま");
  // 読み直しで先に取り消しの記録が入っていても重ねない。
  assert.deepEqual(
    markActivityUndone([undoRec, ...items], 2, undoRec).map((a) => a.id),
    [9, 3, 2, 1],
  );
});

test("mergeReloadedActivity: 読み直しの間に足した古い行を残す", () => {
  covers(activityUi.stories.historyReloadKeepsLoadedRows);
  const fresh = [summary(9), summary(8)];
  const current = [summary(8), summary(7), summary(6)];
  assert.deepEqual(
    mergeReloadedActivity(fresh, true, current).list.map((a) => a.id),
    [9, 8, 7, 6],
  );
  assert.equal(mergeReloadedActivity(fresh, true, current).hasMore, undefined);
  // 足した行が無い・全部読めた (続きなし) ときは読み直した一覧のまま。
  assert.deepEqual(mergeReloadedActivity(fresh, true, [summary(9)]), { list: fresh, hasMore: true });
  assert.deepEqual(mergeReloadedActivity(fresh, false, current), { list: fresh, hasMore: false });
});

test("staleActivityIds: 合流・取り消しで変わった行だけ (詳細を取り直す)", () => {
  const before = [summary(3), summary(2), summary(1)];
  const after = [
    summary(4),
    summary(3, { updatedAt: "2026-12-08T00:01:00Z" }),
    summary(2),
    summary(1, { undoState: "undone" }),
  ];
  assert.deepEqual([...staleActivityIds(before, after)].sort(), [1, 3]);
});

// ---- 値の表示 ----

test("formatActivityValue: null・空は「—」", () => {
  assert.equal(formatActivityValue("name", null), "—");
  assert.equal(formatActivityValue("name", undefined), "—");
  assert.equal(formatActivityValue("name", "  "), "—");
  assert.equal(formatActivityValue("name", "Song"), "Song");
  assert.equal(formatActivityValue("year", 2020), "2020");
});

test("formatActivityValue: rating は星、0 は「—」", () => {
  covers(rating.stories.starScale);
  assert.equal(formatActivityValue("rating", 20), "★☆☆☆☆");
  assert.equal(formatActivityValue("rating", 70), "★★★½☆");
  assert.equal(formatActivityValue("rating", 100), "★★★★★");
  assert.equal(formatActivityValue("rating", 0), "—");
});

test("formatActivityValue: bool / 曲数 / 条件数", () => {
  assert.equal(formatActivityValue("compilation", true), "オン");
  assert.equal(formatActivityValue("disabled", false), "オフ");
  assert.equal(formatActivityValue("tag", true), "あり");
  assert.equal(formatActivityValue("tag", false), "なし");
  assert.equal(formatActivityValue("playlistTracks", 12), "12 曲");
  assert.equal(formatActivityValue("smartCriteria", 3), "3 条件");
  assert.equal(formatActivityValue("smartCriteria", null), "—");
});

test("field ラベル: 既知は日本語、未知はそのまま", () => {
  assert.equal(activityFieldLabel("albumArtist"), "アルバムアーティスト");
  assert.equal(activityFieldLabel("keyCamelotUser"), "キー");
  assert.equal(activityFieldLabel("playlistName"), "名前");
  assert.equal(activityFieldLabel("somethingNew"), "somethingNew");
});

test("formatActivityChange: 「対象 · 項目: before → after」", () => {
  assert.equal(
    formatActivityChange({ target: "Song", field: "artist", before: "A", after: null }),
    "Song · アーティスト: A → —",
  );
  assert.equal(
    formatActivityChange({ target: "Song · mood:dreamy", field: "tag", before: false, after: true }),
    "Song · mood:dreamy · タグ: なし → あり",
  );
  assert.equal(
    formatActivityChange({ target: "Set", field: "playlistCreated", before: null, after: "Set" }),
    "Set · 作成: — → Set",
  );
  // 値の無い変更 (アートワーク) は矢印を出さない
  const art = { target: "Song", field: "artwork", before: null, after: null };
  assert.equal(activityChangeValues(art), "");
  assert.equal(formatActivityChange(art), "Song · アートワーク");
  assert.equal(activityChangeHead({ target: "", field: "name" }), "曲名");
});

test("previewChanges: 先頭 N 件と残り", () => {
  const xs = Array.from({ length: 25 }, (_, i) => i);
  const { shown, rest } = previewChanges(xs, 20);
  assert.equal(shown.length, 20);
  assert.equal(rest, 5);
  assert.equal(moreChangesLabel(rest), "他 5 件");
  assert.equal(moreChangesLabel(0), "");
  assert.deepEqual(previewChanges([1, 2], 20), { shown: [1, 2], rest: 0 });
});

test("formatItemCount: 曲の操作は「N 曲」、それ以外は 2 件以上だけ「N 件」", () => {
  assert.equal(formatItemCount("track_edit", 3), "3 曲");
  assert.equal(formatItemCount("rating", 1), "1 曲");
  assert.equal(formatItemCount("playlist_tracks", 8), "8 曲");
  assert.equal(formatItemCount("playlist_rename", 1), null);
  assert.equal(formatItemCount("playlist_folder_delete", 4), "4 件");
  assert.equal(formatItemCount("track_edit", 0), null);
});

test("出所のバッジ", () => {
  assert.equal(activitySourceLabel("desktop"), "デスクトップ");
  assert.equal(activitySourceLabel("api"), "API");
});

// ---- Undo 状態 ----

test("undoStateView: available だけボタン、unavailable は理由をツールチップ、undone は取り消し済み", () => {
  assert.deepEqual(undoStateView(summary(1)), { kind: "button", label: "元に戻す" });
  assert.deepEqual(
    undoStateView(summary(1, { undoState: "unavailable", undoReason: "削除は戻せません" })),
    { kind: "unavailable", label: "戻せません", title: "削除は戻せません" },
  );
  assert.deepEqual(undoStateView(summary(1, { undoState: "unavailable", undoReason: "  " })), {
    kind: "unavailable",
    label: "戻せません",
    title: null,
  });
  const now = Date.parse("2026-12-08T00:05:00Z");
  assert.deepEqual(
    undoStateView(summary(1, { undoState: "undone", undoneAt: "2026-12-08T00:02:00Z" }), now),
    { kind: "undone", label: "取り消し済み", title: "3分前" },
  );
});

test("formatActivityTime: 相対表記", () => {
  const now = Date.parse("2026-12-08T12:00:00Z");
  assert.equal(formatActivityTime("2026-12-08T11:59:30Z", now), "たった今");
  assert.equal(formatActivityTime("2026-12-08T11:45:00Z", now), "15分前");
  assert.equal(formatActivityTime("2026-12-08T09:00:00Z", now), "3時間前");
  assert.equal(formatActivityTime("2026-12-05T12:00:00Z", now), "3日前");
  // 未来 (時計のずれ) はたった今
  assert.equal(formatActivityTime("2026-12-08T12:00:30Z", now), "たった今");
  assert.equal(formatActivityTime("not a date", now), "not a date");
  assert.match(formatActivityTime("2026-01-01T12:00:00Z", now), /^2026\/1\/1$/);
});

// ---- 衝突 / 結果 ----

test("衝突の表示: 記録時と現在、消えた対象は「削除済み」", () => {
  const changed = {
    target: "Song",
    field: "rating",
    expected: 80,
    current: 40,
    reason: "changed" as const,
  };
  assert.deepEqual(conflictView(changed), {
    head: "Song · 評価",
    expected: "★★★★☆",
    current: "★★☆☆☆",
  });
  assert.equal(formatConflict(changed), "Song · 評価: 記録時 ★★★★☆ / 現在 ★★☆☆☆");
  const missing = {
    target: "Set",
    field: "playlistName",
    expected: "Set",
    current: null,
    reason: "missing" as const,
  };
  assert.equal(conflictView(missing).current, "削除済み");
});

test("undo の結果: 文言と部分取り消しの可否", () => {
  covers(activityUi.stories.toastUndoRevertsOrReportsConflict);
  const undone: UndoResult = { status: "undone", activity: summary(1), reverted: 3, skipped: 0 };
  assert.equal(undoResultMessage(undone), "元に戻しました");
  assert.equal(
    undoResultMessage({ ...undone, skipped: 2 }),
    "元に戻しました（2 件はそのまま）",
  );
  const conflict: UndoResult = { status: "conflict", conflicts: [], revertable: 2 };
  assert.equal(undoResultMessage(conflict), "変更があるため戻せません");
  assert.equal(canPartialUndo(conflict), true);
  assert.equal(canPartialUndo({ ...conflict, revertable: 0 }), false);
  assert.equal(canPartialUndo(undone), false);
});

// ---- ページング ----

test("appendActivityPage / nextBeforeId: 重複を除いて末尾に足す", () => {
  covers(activityUi.stories.historyReloadKeepsLoadedRows);
  const cur = [summary(10), summary(9)];
  const next = appendActivityPage(cur, [summary(9, { summary: "dup" }), summary(8), summary(7)]);
  assert.deepEqual(
    next.map((a) => a.id),
    [10, 9, 8, 7],
  );
  assert.equal(next[1].summary, "#9");
  assert.equal(nextBeforeId(next), 7);
  assert.equal(nextBeforeId([]), undefined);
  assert.equal(ACTIVITY_PAGE_SIZE, 50);
});

// ---- 第 2 段: ファイルの場所・同期・削除 ----

test("新しい項目のラベル: 場所・削除・退避・送信、母艦へ送った項目は「母艦の…」", () => {
  assert.equal(activityFieldLabel("location"), "場所");
  assert.equal(activityFieldLabel("deleted"), "ファイルごと削除");
  assert.equal(activityFieldLabel("removed"), "ライブラリから削除");
  assert.equal(activityFieldLabel("evicted"), "退避");
  assert.equal(activityFieldLabel("pushed"), "母艦へ送信");
  assert.equal(activityFieldLabel("master:rating"), "母艦の評価");
  assert.equal(activityFieldLabel("master:playlistName"), "母艦の名前");
  // 母艦の項目も値は元の項目と同じ整形 (評価は星)。
  assert.equal(formatActivityValue("master:rating", 80), formatActivityValue("rating", 80));
  assert.equal(
    formatActivityChange({ target: "Song", field: "location", before: "/a/x.mp3", after: "/b/x.mp3" }),
    "Song · 場所: /a/x.mp3 → /b/x.mp3",
  );
  // 値の無い出来事 (削除・退避) は矢印を出さない。
  assert.equal(formatActivityChange({ target: "Song", field: "evicted", before: null, after: null }), "Song · 退避");
});

test("新しい種類の件数と、同期の出所バッジ", () => {
  covers(activityUi.stories.toastOffersUndoOnlyWhenUndoable);
  assert.equal(formatItemCount("sync_evict", 24), "24 曲");
  assert.equal(formatItemCount("track_delete", 1), "1 曲");
  assert.equal(formatItemCount("sync_push", 3), "3 曲");
  assert.equal(formatItemCount("track_location", 1), "1 曲");
  assert.equal(formatItemCount("sync_writeback", 9), "9 件");
  assert.equal(activitySourceLabel("sync"), "同期");
  // 同期の記録はトーストを出さない。
  assert.equal(shouldToastActivity({ source: "sync", undoable: true }), false);
});

test("新しい衝突理由の表示: 元の場所が使用中・ファイルが変更済み・母艦へ送信済み", () => {
  assert.equal(
    formatConflict({ target: "Song", field: "location", expected: "/a/x.mp3", current: "/a/x.mp3", reason: "occupied" }),
    "Song · 場所: 記録時 /a/x.mp3 / 現在 別のファイルあり",
  );
  assert.equal(
    conflictView({ target: "Song", field: "location", expected: "/b/x.mp3", current: "/b/x.mp3", reason: "modified" })
      .current,
    "ファイルが変更済み",
  );
  assert.equal(
    formatConflict({ target: "Song", field: "master:rating", expected: 100, current: null, reason: "sent" }),
    `Song · 母艦の評価: 記録時 ${formatActivityValue("rating", 100)} / 現在 母艦へ送信済み`,
  );
});

function undoDeps(latest: ActivitySummary | null, result: UndoResult | Error) {
  const calls: string[] = [];
  return {
    calls,
    deps: {
      latestUndoable: async (exclude: number[]) => {
        calls.push(exclude.length > 0 ? `latest(-${exclude.join(",")})` : "latest");
        return latest;
      },
      undoActivity: async (id: number) => {
        calls.push(`undo(${id})`);
        if (result instanceof Error) throw result;
        return result;
      },
      notify: (kind: string, message: string) => calls.push(`${kind}:${message}`),
      openActivity: (id: number, conflict: UndoResult) => calls.push(`open(${id},${conflict.status})`),
    },
  };
}

test("undoLatestActivity: バックエンドが探した戻せる最新の記録を戻し、要約つきで知らせる", async () => {
  covers(activityUi.stories.undoCommandRevertsLatestDesktop);
  const done: UndoResult = { status: "undone", activity: summary(10, { kind: "undo" }), reverted: 1, skipped: 0 };
  const { calls, deps } = undoDeps(summary(2, { summary: "「A」を編集" }), done);
  assert.equal(await createUndoLatest().run(deps), true);
  assert.deepEqual(calls, ["latest", "undo(2)", "success:元に戻しました: 「A」を編集"]);
});

test("undoLatestActivity: 衝突なら何もせず履歴で衝突を見せる、戻せるものが無ければ知らせる", async () => {
  covers(
    activityUi.stories.undoCommandRevertsLatestDesktop,
    activityUi.stories.undoCommandRetriesThenSkipsConflict,
  );
  const conflict: UndoResult = { status: "conflict", conflicts: [], revertable: 0 };
  const a = undoDeps(summary(3), conflict);
  assert.equal(await createUndoLatest().run(a.deps), false);
  assert.deepEqual(a.calls, ["latest", "undo(3)", "open(3,conflict)"]);

  const b = undoDeps(null, conflict);
  await createUndoLatest().run(b.deps);
  assert.deepEqual(b.calls, ["latest", `info:${NOTHING_TO_UNDO}`]);
  // 念のため: desktop の戻せる記録以外が返っても戻さない。
  const b2 = undoDeps(summary(3, { source: "api" }), conflict);
  await createUndoLatest().run(b2.deps);
  assert.deepEqual(b2.calls, ["latest", `info:${NOTHING_TO_UNDO}`]);

  const c = undoDeps(summary(3), new Error("boom"));
  await createUndoLatest().run(c.deps);
  assert.deepEqual(c.calls, ["latest", "undo(3)", "error:元に戻せませんでした: Error: boom"]);
});

/** 記録 20 (新) と 19 (古)。20 は `blocked` の間は衝突する。 */
function conflictWorld() {
  const state = { blocked: true };
  const undone = new Set<number>();
  const calls: string[] = [];
  const records = [summary(20, { summary: "新" }), summary(19, { summary: "古" })];
  const deps = {
    latestUndoable: async (exclude: number[]) =>
      records.find((r) => !exclude.includes(r.id) && !undone.has(r.id)) ?? null,
    undoActivity: async (id: number): Promise<UndoResult> => {
      calls.push(`undo(${id})`);
      if (id === 20 && state.blocked) return { status: "conflict", conflicts: [], revertable: 0 };
      undone.add(id);
      return { status: "undone", activity: summary(30 + id, { kind: "undo" }), reverted: 1, skipped: 0 };
    },
    notify: (kind: string, message: string) => calls.push(`${kind}:${message}`),
    openActivity: (id: number) => calls.push(`open(${id})`),
  };
  return { state, calls, deps };
}

test("undoLatestActivity: 衝突した記録は、今も衝突していれば飛ばしてその前の記録を戻す (Ctrl+Z が止まらない)", async () => {
  covers(activityUi.stories.undoCommandRetriesThenSkipsConflict);
  const runner = createUndoLatest();
  const w = conflictWorld();
  assert.equal(await runner.run(w.deps), false);
  assert.equal(await runner.run(w.deps), true);
  // 2 回目: 20 はまた衝突するので黙って飛ばし、19 を戻す。
  assert.deepEqual(w.calls, ["undo(20)", "open(20)", "undo(20)", "undo(19)", "success:元に戻しました: 古"]);
});

test("undoLatestActivity: 衝突が解消したら、飛ばしていた記録を次の Ctrl+Z で戻す (順番を崩さない)", async () => {
  covers(activityUi.stories.undoCommandRetriesThenSkipsConflict);
  const runner = createUndoLatest();
  const w = conflictWorld();
  await runner.run(w.deps); // 20 が衝突
  w.state.blocked = false; // 例: ドライブをつなぎ直した
  assert.equal(await runner.run(w.deps), true);
  assert.deepEqual(w.calls, ["undo(20)", "open(20)", "undo(20)", "success:元に戻しました: 新"]);
});

test("undoLatestActivity: 取り消しの途中に呼ばれたら何もしない (連打で 2 件戻さない)", async () => {
  covers(activityUi.stories.undoShortcutOncePerPress);
  const runner = createUndoLatest();
  let release!: (r: UndoResult) => void;
  const calls: string[] = [];
  const deps = {
    latestUndoable: async () => summary(5),
    undoActivity: (id: number) => {
      calls.push(`undo(${id})`);
      return new Promise<UndoResult>((r) => (release = r));
    },
    notify: (kind: string, message: string) => calls.push(`${kind}:${message}`),
    openActivity: () => {},
  };
  const first = runner.run(deps);
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(await runner.run(deps), false);
  release({ status: "undone", activity: summary(6, { kind: "undo" }), reverted: 1, skipped: 0 });
  assert.equal(await first, true);
  assert.deepEqual(calls, ["undo(5)", "success:元に戻しました: #5"]);
  // 終わったらまた呼べる。
  await runner.run({ ...deps, undoActivity: async () => ({ status: "undone", activity: summary(7), reverted: 1, skipped: 0 }) });
  assert.equal(calls.length, 3);
});
