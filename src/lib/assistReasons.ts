// DJ アシストのミニ画面の表示用の純粋な処理 (提案の理由・BPM 差・energy の向き・経過時間)。
// 理由はバックエンドの小スコア (SubScores) と関係 (Relation) から作る。
import type { Suggestion } from "../api/nowPlaying";

/** energy の差がこれ以内なら「保つ」(→)。バックエンドの ENERGY_KEEP_TOL と同じ値。 */
export const ENERGY_KEEP_TOL = 0.05;
/** 「音が近い」とみなす特徴ベクトルの小スコア (1 / (1 + 距離))。 */
export const TIMBRE_NEAR = 0.8;
/** 「BPM ほぼ同じ」とみなす差 (BPM)。 */
export const BPM_SAME = 1;

export interface Reason {
  id: "key" | "bpm" | "halfDouble" | "artist" | "genre" | "timbre";
  label: string;
}

/** 提案の理由 (表示順は固定)。 */
export function suggestionReasons(s: Suggestion): Reason[] {
  const out: Reason[] = [];
  const kr = s.relation.keyRelation;
  if (kr === "same") out.push({ id: "key", label: "同じ Key" });
  else if (kr === "relative") out.push({ id: "key", label: "平行調" });
  else if (kr === "adjacent") out.push({ id: "key", label: "隣の Key" });
  if (s.relation.bpmHalfDouble && s.relation.bpmDiff != null) {
    out.push({ id: "halfDouble", label: "倍/半分テンポ" });
  } else if (s.relation.bpmDiff != null && Math.abs(s.relation.bpmDiff) <= BPM_SAME) {
    out.push({ id: "bpm", label: "BPM ほぼ同じ" });
  }
  if (s.sub.sameArtist > 0) out.push({ id: "artist", label: "同じアーティスト" });
  if (s.sub.sameGenre > 0) out.push({ id: "genre", label: "同じジャンル" });
  if (s.sub.timbre >= TIMBRE_NEAR) out.push({ id: "timbre", label: "音が近い" });
  return out;
}

/** BPM の差の表記 ("+1.5" / "−2" / "±0")。小数は 1 桁、整数ならそのまま。 */
export function formatBpmDiff(diff: number | null): string {
  if (diff == null || !Number.isFinite(diff)) return "";
  const r = Math.round(diff * 10) / 10;
  if (r === 0) return "±0";
  const abs = Math.abs(r);
  const s = Number.isInteger(abs) ? String(abs) : abs.toFixed(1);
  return (r > 0 ? "+" : "−") + s;
}

/** energy の向き (↑ / → / ↓)。不明なら空。 */
export function energyArrow(delta: number | null): string {
  if (delta == null || !Number.isFinite(delta)) return "";
  if (delta > ENERGY_KEEP_TOL) return "↑";
  if (delta < -ENERGY_KEEP_TOL) return "↓";
  return "→";
}

/** 受け取ってからの経過 ("12秒前" / "3分前" / "2時間前")。 */
export function formatAgo(atMs: number, nowMs: number): string {
  const sec = Math.max(0, Math.floor((nowMs - atMs) / 1000));
  if (sec < 60) return `${sec}秒前`;
  const min = Math.floor(sec / 60);
  if (min < 60) return `${min}分前`;
  return `${Math.floor(min / 60)}時間前`;
}
