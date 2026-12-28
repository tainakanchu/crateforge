import type { Track } from "./track";

/**
 * 解析結果の共通フィールド。一覧用 ({@link AnalysisSummary}) と 1 曲取得用 ({@link TrackAnalysis})
 * の両方が持つ。BPM / Key / Energy の表示・Lint・並べ替えはこれだけで足りる。
 */
export interface AnalysisFields {
  trackId: number;
  version: number;
  analyzedAt: string;
  bpm: number | null;
  keyCamelot: string | null;
  keyName: string | null;
  /**
   * ユーザーの手動 Key 上書き (Camelot)。tracks 側の値を読み出し時に合成したもの。
   * 未設定ならフィールド自体が無い。表示・判定は lib/keyNotation の effectiveKeyCamelot を使う。
   */
  keyCamelotUser?: string | null;
  /**
   * ファイルのタグから読んだ Key (Camelot)。tracks 側の値を読み出し時に合成したもの。
   * 値が無ければフィールド自体が無い。
   */
  keyCamelotFile?: string | null;
  energy: number | null;
  loudnessLufs: number | null;
  replaygainDb: number | null;
  /** 波形オーバービュー（0..1 のピーク列）。一覧取得では空、get_analysis でのみ充填。 */
  peaks: number[];
}

/** 1 曲の音声解析結果（get_analysis。Rust の TrackAnalysis と 1:1。特徴ベクトルと peaks を含む）。 */
export interface TrackAnalysis extends AnalysisFields {
  /** 類似度計算用の特徴ベクトル。 */
  vector: number[];
}

/**
 * 一覧用の解析結果（get_all_analyses / get_analyses_for_tracks。Rust の AnalysisSummary と 1:1）。
 * 特徴ベクトルは送らない（全曲分で IPC が十数 MB になり、画面は空かどうかしか使わないため, #213 / #294）。
 * `useStore.analysisByTrack` はこの形で持つ。
 */
export interface AnalysisSummary extends AnalysisFields {
  /** 特徴ベクトルが空でないか（旧 `vector.length > 0`）。 */
  hasVector: boolean;
}

/** どちらの形でも受け取る関数用（未解析判定など）。 */
export type AnalysisLike = TrackAnalysis | AnalysisSummary;

/** 特徴ベクトルを持つか（一覧の hasVector / 1 曲取得の vector のどちらでも判定できる）。 */
export function hasAnalysisVector(a: { vector?: number[]; hasVector?: boolean }): boolean {
  return a.hasVector ?? (a.vector != null && a.vector.length > 0);
}

export interface AnalysisStatus {
  analyzed: number;
  total: number;
}

/** 類似度検索の 1 ヒット（曲 + 距離。小さいほど似ている）。 */
export interface SimilarHit {
  track: Track;
  distance: number;
}

/** `analysis-progress` イベントのペイロード（serde tag="kind", camelCase）。 */
export type AnalysisProgress =
  | { kind: "start"; total: number }
  | { kind: "item"; trackId: number; done: number; total: number; ok: boolean }
  | { kind: "finished"; analyzed: number; failed: number };
