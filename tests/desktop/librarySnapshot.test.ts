import { test } from "node:test";
import assert from "node:assert/strict";
import { formatSnapshotResult } from "../../src/lib/librarySnapshot.ts";

const base = { skipped: false, filesWritten: 0, filesDeleted: 0, committed: null, pushed: false };

test("変更が無ければ「変更なし」", () => {
  assert.equal(formatSnapshotResult(base), "スナップショット: 変更なし");
});

test("更新・削除・コミットを短くまとめる", () => {
  assert.equal(
    formatSnapshotResult({ ...base, filesWritten: 12, filesDeleted: 3, committed: "abc1234", pushed: true }),
    "スナップショット: 12 件更新・3 件削除・コミット abc1234（push 済み）",
  );
  assert.equal(
    formatSnapshotResult({ ...base, filesWritten: 2, committed: "abc1234" }),
    "スナップショット: 2 件更新・コミット abc1234",
  );
});

test("前回の未 push 分だけ送った場合", () => {
  assert.equal(formatSnapshotResult({ ...base, pushed: true }), "スナップショット: push 済み");
});

test("公開範囲を判定できなかったことを添える", () => {
  assert.equal(
    formatSnapshotResult({ ...base, filesWritten: 1, committed: "abc1234", pushed: true, visibilityUnknown: true }),
    "スナップショット: 1 件更新・コミット abc1234（push 済み）・公開範囲を確認できませんでした",
  );
});

test("スキップ", () => {
  assert.match(formatSnapshotResult({ ...base, skipped: true }), /スキップ/);
});
