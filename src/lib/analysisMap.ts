// 解析結果マップ (useStore.analysisByTrack) の部分更新 (#294)。純粋関数。

import type { AnalysisSummary } from "../types/analysis";

/**
 * `trackIds` の曲だけを `fresh` (サーバーが返した、その曲たちの一覧用の解析結果) で差し替えた
 * 新しいマップを返す。`fresh` に無い曲 (解析行が無い) はマップから外す。全件を取り直して
 * `setAnalyses` したときと同じ内容になる (同じ trackId の行が複数あれば後勝ち = `new Map(list)` と同じ)。
 * 対象外の曲のエントリは同じ参照のまま。対象が無ければ元のマップをそのまま返す。
 */
export function patchAnalysisMap(
  prev: ReadonlyMap<number, AnalysisSummary>,
  trackIds: readonly number[],
  fresh: readonly AnalysisSummary[],
): Map<number, AnalysisSummary> {
  if (trackIds.length === 0 && fresh.length === 0) return prev as Map<number, AnalysisSummary>;
  const next = new Map(prev);
  for (const id of trackIds) next.delete(id);
  for (const a of fresh) next.set(a.trackId, a);
  return next;
}
