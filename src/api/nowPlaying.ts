// DJ アシスト (#280): 別の DJ ソフトで今かけている曲と、次の曲の提案。
// バックエンドは src-tauri/src/now_playing/ (状態は `now-playing-changed` イベントで届く)。
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type NowPlayingSource = "icecast" | "manual";
export type MatchState = "matched" | "ambiguous" | "notFound" | "chosen";
export type EnergyDir = "up" | "keep" | "down";

export interface TrackBrief {
  trackId: number;
  title: string | null;
  artist: string | null;
  album: string | null;
  genre: string | null;
  /** 実効 BPM (タグ ?? 解析値)。 */
  bpm: number | null;
  /** 実効キー (Camelot)。 */
  key: string | null;
  energy: number | null;
  totalTimeMs: number | null;
  rating: number | null;
  locationPath: string | null;
  analyzed: boolean;
}

export interface NowPlaying {
  seq: number;
  source: NowPlayingSource;
  via: string | null;
  artist: string;
  title: string;
  /** 受け取った時刻 (Unix ミリ秒)。 */
  at: number;
  matchState: MatchState;
  trackId: number | null;
  track: TrackBrief | null;
  candidates: TrackBrief[];
}

export interface IcecastStatus {
  enabled: boolean;
  port: number;
  host: string;
  running: boolean;
  sources: number;
  error: string | null;
}

export interface NowPlayingSnapshot {
  current: NowPlaying | null;
  /** 新しい順 (今の曲を含む)。 */
  history: NowPlaying[];
  icecast: IcecastStatus;
}

/** 特徴ごとの小スコア (理由の表示に使う)。null は判定できない。 */
export interface SubScores {
  timbre: number;
  key: number | null;
  bpm: number | null;
  energy: number | null;
  sameArtist: number;
  sameGenre: number;
}

export interface Relation {
  bpmDiff: number | null;
  bpmHalfDouble: boolean;
  keyRelation: "same" | "relative" | "adjacent" | "other" | null;
  energyDelta: number | null;
}

export interface Suggestion {
  track: TrackBrief;
  score: number;
  distance: number;
  sub: SubScores;
  relation: Relation;
}

export interface SuggestWeights {
  timbre: number;
  key: number;
  bpm: number;
  energy: number;
  sameArtist: number;
  sameGenre: number;
}

export interface SuggestResult {
  base: TrackBrief | null;
  baseUnanalyzed: boolean;
  items: Suggestion[];
  weights: SuggestWeights;
}

export interface SuggestOpts {
  limit?: number;
  keyCompatible?: boolean;
  /** 割合 (0.06 = ±6%)。null で絞らない。 */
  bpmTol?: number | null;
  energyDir?: EnergyDir | null;
}

export const NOW_PLAYING_EVENT = "now-playing-changed";

export function getState(): Promise<NowPlayingSnapshot> {
  return invoke("now_playing_get_state");
}

export function setIcecast(enabled: boolean, port: number): Promise<NowPlayingSnapshot> {
  return invoke("now_playing_set_icecast", { enabled, port });
}

export function setManual(trackId: number): Promise<NowPlayingSnapshot> {
  return invoke("now_playing_set_manual", { trackId });
}

export function choose(trackId: number): Promise<NowPlayingSnapshot> {
  return invoke("now_playing_choose", { trackId });
}

export function resetSession(): Promise<NowPlayingSnapshot> {
  return invoke("now_playing_reset_session");
}

export function suggest(opts: SuggestOpts): Promise<SuggestResult> {
  return invoke("now_playing_suggest", {
    opts: {
      limit: opts.limit ?? 8,
      keyCompatible: opts.keyCompatible ?? false,
      bpmTol: opts.bpmTol ?? null,
      energyDir: opts.energyDir ?? null,
    },
  });
}

/** ミニ画面 (常に手前の小さいウィンドウ) を開く。開いていれば前面に出す。 */
export function openAssistWindow(): Promise<void> {
  return invoke("open_assist_window");
}

export function onNowPlayingChanged(
  handler: (s: NowPlayingSnapshot) => void,
): Promise<UnlistenFn> {
  return listen<NowPlayingSnapshot>(NOW_PLAYING_EVENT, (e) => handler(e.payload));
}
