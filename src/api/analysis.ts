import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AnalysisSummary,
  TrackAnalysis,
  AnalysisStatus,
  AnalysisProgress,
  SimilarHit,
} from "../types";

export interface SimilarOpts {
  limit?: number;
  /// BPM 許容差（base 比の割合, 例 0.08）。
  bpmTol?: number;
  /// Camelot 互換キーのみに絞るか。
  keyCompatible?: boolean;
  /// エネルギー許容差（0..1 の絶対差）。
  energyTol?: number;
}

/// crate 等の track_id 列を貪欲最近傍で「滑らかな並び」に並べ替えて返す。
export async function buildSmoothOrder(trackIds: number[]): Promise<number[]> {
  return invoke("build_smooth_order", { trackIds });
}

/// track_id に似た曲を距離昇順で取得する。
export async function getSimilar(
  trackId: number,
  opts: SimilarOpts = {},
): Promise<SimilarHit[]> {
  return invoke("get_similar", {
    trackId,
    limit: opts.limit ?? null,
    bpmTol: opts.bpmTol ?? null,
    keyCompatible: opts.keyCompatible ?? null,
    energyTol: opts.energyTol ?? null,
  });
}

/// 指定トラックをバックグラウンド解析キューへ投入する。force で再解析を強制。
export async function analyzeTracks(trackIds: number[], force = false): Promise<void> {
  return invoke("analyze_tracks", { trackIds, force });
}

export async function getAnalysis(trackId: number): Promise<TrackAnalysis | null> {
  return invoke("get_analysis", { trackId });
}

export async function getAnalysisStatus(): Promise<AnalysisStatus> {
  return invoke("get_analysis_status");
}

/// 解析済みの全曲 (一覧用。特徴ベクトルは送らず hasVector のみ)。
export async function getAllAnalyses(): Promise<AnalysisSummary[]> {
  return invoke("get_all_analyses");
}

/// 指定した曲だけの一覧用の解析結果 (getAllAnalyses を絞ったものと同じ。解析行が無い曲は含まない)。
/// 1 曲の Key 上書きなど、少数の曲が変わったときにマップを部分更新するのに使う (#294)。
export async function getAnalysesForTracks(trackIds: number[]): Promise<AnalysisSummary[]> {
  return invoke("get_analyses_for_tracks", { trackIds });
}

export async function onAnalysisProgress(
  handler: (p: AnalysisProgress) => void,
): Promise<UnlistenFn> {
  return listen<AnalysisProgress>("analysis-progress", (e) => handler(e.payload));
}
