// 「検索をスマートプレイリストとして保存」(#127) の、画面の状態から保存対象を決める純関数。
// React / Tauri に依存しない (tests/desktop/saveSearch.test.ts で固定)。
//
// 検索クエリ → スマート条件の変換そのものはバックエンド (src-tauri/src/search_query.rs) が持つ。
// 検索の解釈 (SQL) と同じパーサを通すので、ここでは構文を解釈しない。
import type { SmartCriteria } from "../types/smart.ts";
import type { TrackListQuery } from "./trackListQuery.ts";

/** 保存の対象 (表示中の検索)。 */
export interface SaveSearchTarget {
  /** 検索欄 + 絞り込みチップを結合したクエリ (一覧の取得に使っているものと同じ)。 */
  query: string;
  /**
   * プレイリスト内を検索しているとき、そのプレイリスト。保存する条件に
   * 「このプレイリストに含まれる」を足す (検索と同じ曲になる)。
   */
  scope: { playlistId: number; persistentId: string; name: string } | null;
}

export interface SaveSearchPlaylist {
  playlistId: number;
  name: string;
  persistentId?: string | null;
}

export const NO_ACTIVE_SEARCH = "検索していません";

/**
 * 表示中の一覧から保存の対象を決める。保存できなければ理由 (コマンドパレットのツールチップに出す)。
 * - ライブラリ検索 (プレイリスト表示中に「ライブラリ全体」で検索した場合も) → クエリだけ。
 * - プレイリスト内の検索 → クエリ + そのプレイリスト。
 * - 検索語が無い・曲の一覧が無いビュー (Inbox / 最近 / セット履歴) → 保存できない。
 */
export function saveSearchTarget(
  q: TrackListQuery | undefined,
  playlists: readonly SaveSearchPlaylist[],
): SaveSearchTarget | string {
  if (!q || (q.kind !== "library" && q.kind !== "playlist")) return NO_ACTIVE_SEARCH;
  const query = q.query.trim();
  if (!query) return NO_ACTIVE_SEARCH;
  if (q.kind === "library") return { query, scope: null };
  const pl = playlists.find((p) => p.playlistId === q.playlistId);
  if (!pl?.persistentId) return "このプレイリストは条件から参照できません";
  return {
    query,
    scope: { playlistId: pl.playlistId, persistentId: pl.persistentId, name: pl.name },
  };
}

/** 新しいスマートプレイリストの名前の初期値 (= クエリ。長すぎれば切り詰める)。 */
export const DEFAULT_NAME_MAX = 80;
export function defaultSmartName(target: SaveSearchTarget): string {
  const base = target.query.replace(/\s+/g, " ").trim();
  const name = target.scope ? `${target.scope.name}: ${base}` : base;
  return name.length > DEFAULT_NAME_MAX ? `${name.slice(0, DEFAULT_NAME_MAX - 1)}…` : name;
}

/**
 * バックエンドが返した条件 (すべてに一致) に、プレイリスト内検索ならそのプレイリストの
 * 参照を先頭に足す。
 */
export function withSearchScope(criteria: SmartCriteria, target: SaveSearchTarget): SmartCriteria {
  if (!target.scope) return criteria;
  return {
    ...criteria,
    rules: [{ field: "playlist", op: "is", value: target.scope.persistentId }, ...criteria.rules],
  };
}
