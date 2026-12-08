// get_all_analyses が vector の代わりに hasVector を返すようになった (#213) ことで、
// 「未解析」の判定 (Gig Readiness / Set History のスナップショット) が変わらないことを固定する。
import { test } from "vitest";
import assert from "node:assert/strict";
import { hasAnalysisVector } from "../../src/types/analysis.ts";
import type {
  AnalysisFields,
  AnalysisLike,
  AnalysisSummary,
  TrackAnalysis,
} from "../../src/types/analysis.ts";
import type { Track } from "../../src/types/track.ts";
import { runGigReadiness } from "../../src/lib/gigReadiness.ts";
import { buildGigSnapshot } from "../../src/lib/gigSnapshot.ts";

test("hasAnalysisVector: hasVector があればそれ、無ければ vector の長さ", () => {
  assert.equal(hasAnalysisVector({ hasVector: true }), true);
  assert.equal(hasAnalysisVector({ hasVector: false }), false);
  assert.equal(hasAnalysisVector({ vector: [0.1, 0.2] }), true);
  assert.equal(hasAnalysisVector({ vector: [] }), false);
  assert.equal(hasAnalysisVector({}), false);
  // 両方あるとき (通常は無い) は一覧の hasVector を優先する。
  assert.equal(hasAnalysisVector({ hasVector: false, vector: [1] }), false);
  assert.equal(hasAnalysisVector({ hasVector: true, vector: [] }), true);
});

function track(trackId: number): Track {
  return {
    id: trackId,
    trackId,
    persistentId: `P${trackId}`,
    name: `Track ${trackId}`,
    artist: `Artist ${trackId}`,
    albumArtist: null,
    composer: null,
    album: null,
    genre: null,
    year: null,
    rating: null,
    playCount: null,
    skipCount: null,
    totalTimeMs: 300_000,
    dateAdded: null,
    dateModified: null,
    bpm: null,
    comments: null,
    locationRaw: null,
    locationPath: `/music/${trackId}.flac`,
    trackType: null,
    disabled: false,
    compilation: false,
    discNumber: null,
    discCount: null,
    trackNumber: null,
    trackCount: null,
    fileExists: true,
    lastPlayed: null,
  } as Track;
}

/** 解析行のケース: 行なし / vector 空 + bpm なし / vector 空 + bpm あり / vector あり + bpm なし /
 * 両方あり / bpm 0。 */
const CASES: { trackId: number; analysis: { vector: number[]; bpm: number | null } | null }[] = [
  { trackId: 1, analysis: null },
  { trackId: 2, analysis: { vector: [], bpm: null } },
  { trackId: 3, analysis: { vector: [], bpm: 128 } },
  { trackId: 4, analysis: { vector: [0.1, 0.2], bpm: null } },
  { trackId: 5, analysis: { vector: [0.3, 0.4], bpm: 124 } },
  { trackId: 6, analysis: { vector: [], bpm: 0 } },
  { trackId: 7, analysis: { vector: [0.5], bpm: 0 } },
];

function base(trackId: number, bpm: number | null): AnalysisFields {
  return {
    trackId,
    version: 2,
    analyzedAt: "2026-01-01T00:00:00Z",
    bpm,
    keyCamelot: "8A",
    keyName: null,
    energy: 0.5,
    loudnessLufs: null,
    replaygainDb: null,
    peaks: [],
  };
}

/** 導入前の形 (get_all_analyses が vector を送っていた頃)。 */
function oldShape(): Map<number, TrackAnalysis> {
  const m = new Map<number, TrackAnalysis>();
  for (const c of CASES) {
    if (c.analysis) m.set(c.trackId, { ...base(c.trackId, c.analysis.bpm), vector: c.analysis.vector });
  }
  return m;
}

/** 導入後の形 (hasVector のみ、vector なし)。 */
function newShape(): Map<number, AnalysisSummary> {
  const m = new Map<number, AnalysisSummary>();
  for (const c of CASES) {
    if (c.analysis) {
      m.set(c.trackId, {
        ...base(c.trackId, c.analysis.bpm),
        hasVector: c.analysis.vector.length > 0,
      });
    }
  }
  return m;
}

/** 導入前の判定式そのもの (参照)。 */
function oldUnanalyzed(tracks: Track[], m: Map<number, AnalysisLike>): number[] {
  return tracks
    .filter((t) => {
      const a = m.get(t.trackId) as (AnalysisLike & { vector?: number[] }) | undefined;
      return !a || ((!a.vector || a.vector.length === 0) && (a.bpm == null || a.bpm <= 0));
    })
    .map((t) => t.trackId);
}

const tracks = CASES.map((c) => track(c.trackId));
// 期待値: 行なし (1)・vector 空 + bpm なし (2)・vector 空 + bpm 0 (6)。
const EXPECTED_UNANALYZED = [1, 2, 6];

test("Gig Readiness: 未解析の件数・チェック結果は旧形と新形で同じ", () => {
  assert.deepEqual(oldUnanalyzed(tracks, oldShape()), EXPECTED_UNANALYZED);
  const oldResult = runGigReadiness({ tracks, analysisByTrack: oldShape() });
  const newResult = runGigReadiness({ tracks, analysisByTrack: newShape() });
  assert.deepEqual(newResult, oldResult);
  assert.equal(oldResult.summary.unanalyzed, EXPECTED_UNANALYZED.length);
  const item = newResult.items.find((i) => i.id === "unanalyzed");
  assert.ok(item);
  assert.deepEqual(item.trackIds, EXPECTED_UNANALYZED);
  // 1 曲ずつでも同じ (曲ごとの判定が一致する)。
  for (const t of tracks) {
    const o = runGigReadiness({ tracks: [t], analysisByTrack: oldShape(), includeLint: false });
    const n = runGigReadiness({ tracks: [t], analysisByTrack: newShape(), includeLint: false });
    assert.deepEqual(n, o, `trackId=${t.trackId}`);
  }
});

test("Set History (gigSnapshot): 未解析の件数は旧形と新形で同じ", () => {
  const input = { name: "set", source: "crate" as const, sourceName: "Crate", tracks };
  const o = buildGigSnapshot({ ...input, analysisByTrack: oldShape() });
  const n = buildGigSnapshot({ ...input, analysisByTrack: newShape() });
  assert.deepEqual(n.summary, o.summary);
  assert.equal(n.summary.unanalyzed, EXPECTED_UNANALYZED.length);
  for (const t of tracks) {
    const os = buildGigSnapshot({ ...input, tracks: [t], analysisByTrack: oldShape() });
    const ns = buildGigSnapshot({ ...input, tracks: [t], analysisByTrack: newShape() });
    assert.equal(
      ns.summary.unanalyzed,
      EXPECTED_UNANALYZED.includes(t.trackId) ? 1 : 0,
      `trackId=${t.trackId}`,
    );
    assert.equal(ns.summary.unanalyzed, os.summary.unanalyzed);
  }
});
