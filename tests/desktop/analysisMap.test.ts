// 解析結果マップの部分更新 (#294)。Key 上書きの保存で全曲を取り直さず、編集した曲だけ差し替える。
// 結果は「全件を取り直して setAnalyses した」ときと同じであること。
import { test } from "vitest";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { patchAnalysisMap } from "../../src/lib/analysisMap.ts";
import type { AnalysisSummary } from "../../src/types/analysis.ts";

function summary(trackId: number, keyCamelotUser?: string): AnalysisSummary {
  const a: AnalysisSummary = {
    trackId,
    version: 2,
    analyzedAt: "2026-01-01T00:00:00Z",
    bpm: 120 + trackId,
    keyCamelot: "8A",
    keyName: "A minor",
    energy: 0.5,
    loudnessLufs: null,
    replaygainDb: null,
    hasVector: true,
    peaks: [],
  };
  // サーバーは上書きが無いとき keyCamelotUser を省く。
  if (keyCamelotUser !== undefined) a.keyCamelotUser = keyCamelotUser;
  return a;
}

/** サーバーの全件 (get_all_analyses) を模したもの。曲 4 は解析行が無い。 */
function server(overrides: Record<number, string>): AnalysisSummary[] {
  return [1, 2, 3, 5].map((id) => summary(id, overrides[id]));
}

/** 全件取り直し (従来の setAnalyses) と同じ作り方。 */
function fullReload(list: AnalysisSummary[]): Map<number, AnalysisSummary> {
  return new Map(list.map((a) => [a.trackId, a]));
}

/** サーバーの get_analyses_for_tracks (全件を trackIds で絞ったもの) を模したもの。 */
function forTracks(list: AnalysisSummary[], ids: number[]): AnalysisSummary[] {
  return list.filter((a) => ids.includes(a.trackId));
}

test("1 曲の Key 上書き: その曲だけ変わり、他のエントリは同じ参照のまま", () => {
  const prev = fullReload(server({}));
  const after = server({ 2: "12B" });
  const next = patchAnalysisMap(prev, [2], forTracks(after, [2]));
  assert.notEqual(next, prev, "React が再描画できるよう新しい Map");
  assert.equal(next.get(2)?.keyCamelotUser, "12B");
  for (const id of [1, 3, 5]) assert.equal(next.get(id), prev.get(id), `trackId=${id}`);
  assert.deepEqual([...next.entries()].sort((a, b) => a[0] - b[0]), [...fullReload(after).entries()].sort((a, b) => a[0] - b[0]));
  // 元のマップは書き換えない。
  assert.equal(prev.get(2)?.keyCamelotUser, undefined);
});

test("上書きの解除: keyCamelotUser が無くなる (全件取り直しと同じ)", () => {
  const prev = fullReload(server({ 3: "1A" }));
  const after = server({});
  const next = patchAnalysisMap(prev, [3], forTracks(after, [3]));
  assert.equal(next.get(3)?.keyCamelotUser, undefined);
  assert.equal("keyCamelotUser" in (next.get(3) ?? {}), false);
  assert.deepEqual(next.get(3), fullReload(after).get(3));
});

test("解析行が無い曲に Key 上書きしてもマップに入らない (全件取り直しと同じ)", () => {
  const prev = fullReload(server({}));
  // サーバーは解析行の無い曲 (4) を返さない。
  const after = server({ 4: "5B" });
  const next = patchAnalysisMap(prev, [4], forTracks(after, [4]));
  assert.equal(next.has(4), false);
  assert.equal(fullReload(after).has(4), false);
  assert.equal(next.size, prev.size);
});

test("複数曲の一括編集・マップに無かった曲が返ってきた場合も全件取り直しと同じ", () => {
  const prev = fullReload(server({}).filter((a) => a.trackId !== 5));
  const after = server({ 1: "2A", 5: "3B" });
  const ids = [1, 4, 5];
  const next = patchAnalysisMap(prev, ids, forTracks(after, ids));
  assert.deepEqual(
    [...next.entries()].sort((a, b) => a[0] - b[0]),
    [...fullReload(after).entries()].sort((a, b) => a[0] - b[0]),
  );
  assert.equal(next.get(2), prev.get(2));
  assert.equal(next.get(3), prev.get(3));
});

test("TrackEditor は Key 上書きの保存で全曲を取り直さない", () => {
  const src = readFileSync(new URL("../../src/components/TrackEditor.tsx", import.meta.url), "utf8");
  assert.equal(src.includes("getAllAnalyses"), false);
  assert.match(src, /patchAnalyses\(trackIds, await analysisApi\.getAnalysesForTracks\(trackIds\)\)/);
});
