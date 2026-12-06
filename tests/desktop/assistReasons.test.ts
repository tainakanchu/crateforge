import { test } from "vitest";
import assert from "node:assert/strict";
import {
  energyArrow,
  formatAgo,
  formatBpmDiff,
  suggestionReasons,
} from "../../src/lib/assistReasons.ts";
import type { Suggestion } from "../../src/api/nowPlaying.ts";

function sug(over: Partial<Suggestion["sub"]>, rel: Partial<Suggestion["relation"]>): Suggestion {
  return {
    track: {
      trackId: 1,
      title: "T",
      artist: "A",
      album: null,
      genre: null,
      bpm: 124,
      key: "8A",
      energy: 0.5,
      totalTimeMs: null,
      rating: null,
      locationPath: null,
      analyzed: true,
    },
    score: 0,
    distance: 1,
    sub: { timbre: 0.5, key: null, bpm: null, energy: null, sameArtist: 0, sameGenre: 0, ...over },
    relation: { bpmDiff: null, bpmHalfDouble: false, keyRelation: null, energyDelta: null, ...rel },
  };
}

const labels = (s: Suggestion) => suggestionReasons(s).map((r) => r.label);

test("suggestionReasons: 小スコアと関係から理由を作る", () => {
  assert.deepEqual(labels(sug({}, {})), []);
  assert.deepEqual(
    labels(sug({ sameArtist: 1, sameGenre: 1, timbre: 0.9 }, { keyRelation: "same", bpmDiff: 0.5 })),
    ["同じ Key", "BPM ほぼ同じ", "同じアーティスト", "同じジャンル", "音が近い"],
  );
  assert.deepEqual(labels(sug({}, { keyRelation: "relative", bpmDiff: 3 })), ["平行調"]);
  assert.deepEqual(labels(sug({}, { keyRelation: "adjacent" })), ["隣の Key"]);
  assert.deepEqual(labels(sug({}, { keyRelation: "other", bpmDiff: 0, bpmHalfDouble: true })), [
    "倍/半分テンポ",
  ]);
});

test("formatBpmDiff", () => {
  assert.equal(formatBpmDiff(null), "");
  assert.equal(formatBpmDiff(0.04), "±0");
  assert.equal(formatBpmDiff(2), "+2");
  assert.equal(formatBpmDiff(-1.26), "−1.3");
  assert.equal(formatBpmDiff(0.5), "+0.5");
});

test("energyArrow", () => {
  assert.equal(energyArrow(null), "");
  assert.equal(energyArrow(0.1), "↑");
  assert.equal(energyArrow(-0.1), "↓");
  assert.equal(energyArrow(0.05), "→");
});

test("formatAgo", () => {
  assert.equal(formatAgo(0, 12_500), "12秒前");
  assert.equal(formatAgo(0, 3 * 60_000), "3分前");
  assert.equal(formatAgo(0, 2 * 3600_000 + 5), "2時間前");
  assert.equal(formatAgo(10_000, 0), "0秒前");
});
