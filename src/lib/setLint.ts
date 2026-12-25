// Set Lint (#121) — 非破壊のセット構成警告（純関数）。

import type { AnalysisLike, Track } from "../types";
import { ratingToStars } from "./rating";
import type { CrateAnchors, SetMeta } from "../types/setWorkspace";
import {
  camelotCompatible,
  effectiveKeyCamelot,
  formatKey,
  type KeyNotation,
} from "./keyNotation";

export type LintSeverity = "warn" | "info";

export interface LintItem {
  key: string;
  severity: LintSeverity;
  message: string;
  trackIds?: number[];
}

function artistKey(t: Track): string | null {
  const a = t.artist?.trim().toLowerCase();
  return a || null;
}

function nameArtistKey(t: Track): string | null {
  const name = (t.name ?? "").trim().toLowerCase();
  if (!name) return null;
  const artist = (t.artist ?? "").trim().toLowerCase();
  if (artist) return `${name}::${artist}`;
  // アーティスト不明 (タグ無し) 同士は曲名 (ファイル名由来の "Track 01" 等) だけでは
  // 同じ曲と言えない。長さ (秒) も一致するときだけ重複とみなす。
  if (t.totalTimeMs == null || t.totalTimeMs <= 0) return null;
  return `${name}::\u0000${Math.round(t.totalTimeMs / 1000)}`;
}

/**
 * Staging crate の構成を検査し、警告リストを返す。
 * 並べ替えや削除は行わない（UI 表示専用）。
 * Key は実効キー (手動上書き ?? ファイルのキー ?? 解析値) で判定し、メッセージは notation で表示する (#172)。
 */
export function lintSet(
  crate: Track[],
  analysis: Map<number, AnalysisLike> | ReadonlyMap<number, AnalysisLike>,
  meta: SetMeta,
  anchors: CrateAnchors,
  notation: KeyNotation = "camelot",
): LintItem[] {
  const items: LintItem[] = [];
  if (crate.length === 0) return items;

  // 同一アーティストが 2 ポジション以内
  for (let i = 0; i < crate.length; i++) {
    const aKey = artistKey(crate[i]);
    if (!aKey) continue;
    for (let j = i + 1; j <= i + 2 && j < crate.length; j++) {
      const bKey = artistKey(crate[j]);
      if (bKey && bKey === aKey) {
        items.push({
          key: `artist-near-${crate[i].trackId}-${crate[j].trackId}`,
          severity: "warn",
          message: `同一アーティストが ${j - i} 曲差: ${crate[i].artist}`,
          trackIds: [crate[i].trackId, crate[j].trackId],
        });
      }
    }
  }

  // 重複 trackId / 同名+同アーティスト
  const seenIds = new Set<number>();
  const seenNameArtist = new Map<string, number>();
  for (const t of crate) {
    if (seenIds.has(t.trackId)) {
      items.push({
        key: `dup-id-${t.trackId}`,
        severity: "warn",
        message: `同一トラックが重複: ${t.name || `#${t.trackId}`}`,
        trackIds: [t.trackId],
      });
    }
    seenIds.add(t.trackId);

    const nak = nameArtistKey(t);
    if (nak !== null) {
      const prev = seenNameArtist.get(nak);
      if (prev != null) {
        items.push({
          key: `dup-name-${prev}-${t.trackId}`,
          severity: "warn",
          message: `同名曲の重複: ${[t.name || "(unknown)", t.artist].filter(Boolean).join(" — ")}`,
          trackIds: [prev, t.trackId],
        });
      } else {
        seenNameArtist.set(nak, t.trackId);
      }
    }
  }

  // 隣接トラックの BPM / Energy / Key
  for (let i = 0; i < crate.length - 1; i++) {
    const a = crate[i];
    const b = crate[i + 1];
    const aa = analysis.get(a.trackId);
    const ba = analysis.get(b.trackId);

    const bpmA = aa?.bpm ?? a.bpm;
    const bpmB = ba?.bpm ?? b.bpm;
    if (bpmA != null && bpmB != null && bpmA > 0 && bpmB > 0) {
      const pct = Math.abs(bpmB - bpmA) / bpmA;
      if (pct > 0.08) {
        items.push({
          key: `bpm-jump-${a.trackId}-${b.trackId}`,
          severity: "warn",
          message: `BPM ジャンプ ${Math.round(bpmA)}→${Math.round(bpmB)} (${(pct * 100).toFixed(1)}%)`,
          trackIds: [a.trackId, b.trackId],
        });
      }
    }

    if (aa?.energy != null && ba?.energy != null) {
      const d = Math.abs(ba.energy - aa.energy);
      if (d > 0.25) {
        const dir = ba.energy > aa.energy ? "上昇" : "下降";
        items.push({
          key: `energy-jump-${a.trackId}-${b.trackId}`,
          severity: "warn",
          message: `Energy ${dir} ${d.toFixed(2)} (${a.name || "?"} → ${b.name || "?"})`,
          trackIds: [a.trackId, b.trackId],
        });
      }
    }

    const keyA = effectiveKeyCamelot(a, aa);
    const keyB = effectiveKeyCamelot(b, ba);
    if (keyA && keyB && !camelotCompatible(keyA, keyB)) {
      items.push({
        key: `key-incompat-${a.trackId}-${b.trackId}`,
        severity: "warn",
        message: `ハーモニック非互換: ${formatKey(keyA, notation)} → ${formatKey(keyB, notation)}`,
        trackIds: [a.trackId, b.trackId],
      });
    }
  }

  // missing file / unanalyzed / low rating
  for (const t of crate) {
    if (!t.fileExists) {
      items.push({
        key: `missing-${t.trackId}`,
        severity: "warn",
        message: `ファイルなし: ${t.name || `#${t.trackId}`}`,
        trackIds: [t.trackId],
      });
    }
    if (!analysis.has(t.trackId)) {
      items.push({
        key: `unanalyzed-${t.trackId}`,
        severity: "info",
        message: `未解析: ${t.name || `#${t.trackId}`}`,
        trackIds: [t.trackId],
      });
    }
    if (t.rating != null && t.rating > 0 && t.rating < 40) {
      items.push({
        key: `low-rating-${t.trackId}`,
        severity: "info",
        message: `低レーティング (${ratingToStars(t.rating)}★): ${t.name || `#${t.trackId}`}`,
        trackIds: [t.trackId],
      });
    }
  }

  // 目標尺 ±10%
  if (meta.targetDurationMin != null && meta.targetDurationMin > 0) {
    const totalMs = crate.reduce((s, t) => s + (t.totalTimeMs ?? 0), 0);
    const actualMin = totalMs / 60_000;
    const target = meta.targetDurationMin;
    const ratio = actualMin / target;
    if (ratio > 1.1) {
      items.push({
        key: "duration-over",
        severity: "warn",
        message: `目標尺超過: ${actualMin.toFixed(1)} / ${target} 分 (+${((ratio - 1) * 100).toFixed(0)}%)`,
      });
    } else if (ratio < 0.9) {
      items.push({
        key: "duration-under",
        severity: "info",
        message: `目標尺不足: ${actualMin.toFixed(1)} / ${target} 分 (${((1 - ratio) * 100).toFixed(0)}% 短い)`,
      });
    }
  }

  // Anchor 矛盾（crate 内に存在する track のみ対象）
  const indexById = new Map(crate.map((t, i) => [t.trackId, i]));
  const openings: number[] = [];
  const closings: number[] = [];
  for (const [k, kind] of Object.entries(anchors)) {
    const id = Number(k);
    if (!Number.isFinite(id) || !indexById.has(id)) continue;
    if (kind === "opening") openings.push(id);
    else if (kind === "closing") closings.push(id);
  }
  if (openings.length > 1) {
    items.push({
      key: "anchor-multi-opening",
      severity: "warn",
      message: `Opening が複数あります (${openings.length})`,
      trackIds: openings,
    });
  }
  if (closings.length > 1) {
    items.push({
      key: "anchor-multi-closing",
      severity: "warn",
      message: `Closing が複数あります (${closings.length})`,
      trackIds: closings,
    });
  }
  if (openings.length > 0 && closings.length > 0) {
    const minOpen = Math.min(...openings.map((id) => indexById.get(id)!));
    const hasClosingBefore = closings.some(
      (id) => indexById.get(id)! < minOpen,
    );
    if (hasClosingBefore) {
      items.push({
        key: "anchor-closing-before-opening",
        severity: "warn",
        message: "Closing が Opening より前にあります",
        trackIds: [...closings, ...openings],
      });
    }
  }

  return items;
}
