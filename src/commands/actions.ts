// コマンドの「有効かどうか」と「実行」(#130)。
//
// ラベル・アイコン・ショートカット表記は commands/registry.ts (静的メタ)、ここは ctx を受ける純粋な関数。
// キーボードショートカット (App.tsx の keydown)・コマンドパレット・ツールバーがここを通して同じ処理を呼ぶ。
// 画面の状態 (選択曲・ビュー・プレイリスト一覧) と、副作用 (API・ダイアログを開く・トースト) は
// すべて CommandContext で受ける (DI)。React / Tauri は読まないので node 環境のテストから呼べる。
//
// 実処理の手順そのものは lib 側 (trackActions / navigation / setSmooth) にあり、ここは振り分けだけ。
// ダイアログやストアに触る部分は App が ctx.ui として渡す (右クリックメニューと同じダイアログを開く)。
//
// 破壊的な操作 (deleteTracks) の run は確認 UI を開くだけで、API は呼ばない。
//
// 追加のしかた: registry.ts の CommandId / COMMANDS に 1 つ、ここの COMMAND_SPECS に 1 つ足す。

import type { CommandId } from "./registry.ts";
import * as trackActions from "../lib/trackActions.ts";
import type { PlayApi, PlaylistApi, QueueApi, RatingApi } from "../lib/trackActions.ts";
import { starsToRating } from "../lib/rating.ts";
import { SMOOTH_MIN_TRACKS } from "../lib/setSmooth.ts";
import { currentM3uTarget, m3uExportBlockedReason } from "../lib/m3u.ts";
import { saveSearchTarget, type SaveSearchTarget } from "../lib/saveSearch.ts";
import type { TrackListQuery } from "../lib/trackListQuery.ts";
import type { DisplayMode, RailTab, ViewMode } from "../types/playback.ts";

export type NotifyKind = "success" | "error" | "info";

export interface PlaylistLike {
  playlistId: number;
  name: string;
  isFolder: boolean;
  isSmart: boolean;
  /** スマート条件から参照するときの ID (検索の保存でプレイリスト内検索を表すのに使う)。 */
  persistentId?: string | null;
}

/** 曲・再生の API (実体は lib/trackActionsApi.ts + api/playback / api/analysis)。 */
export interface CommandApi extends PlayApi, QueueApi, RatingApi, PlaylistApi {
  analyzeTracks: (trackIds: number[], force: boolean) => Promise<unknown>;
  pause: () => Promise<unknown>;
  resume: () => Promise<unknown>;
  playPrev: () => Promise<unknown>;
  playNext: () => Promise<unknown>;
}

/** 画面側の操作 (ダイアログを開く・ビューを切り替える等)。App.tsx が実装を渡す。 */
export interface CommandUi {
  focusSearch: () => void;
  goView: (mode: Exclude<ViewMode, "playlist">) => void;
  openPlaylist: (playlistId: number) => void;
  setDisplayMode: (mode: DisplayMode) => void;
  setRightRailVisible: (visible: boolean) => void;
  /** 右ペインを出してタブを切り替える。 */
  showRailTab: (tab: RailTab) => void;
  openSettings: () => void;
  openShortcutHelp: () => void;
  /** 操作履歴ダイアログを開く (#126)。 */
  openActivity: () => void;
  /** 直近の戻せる操作を取り消す (#126。衝突なら操作履歴で衝突を見せる)。 */
  undoLatest: () => unknown;
  /** Get Info (TrackEditor) を開く (曲の取得・件数の上限は実装側)。 */
  openGetInfo: (trackIds: number[]) => void;
  openConvert: (trackIds: number[], mode: "export" | "replace") => void;
  /** ジャンルタグの入力ダイアログを開く (右クリックと同じダイアログ)。 */
  openAddTag: (trackIds: number[]) => void;
  /** 削除の確認ダイアログを開く (右クリック / Delete キーと同じ DeleteTracksDialog)。 */
  confirmDeleteTracks: (trackIds: number[]) => void;
  addToCrate: (trackIds: number[]) => void;
  findSimilar: (trackId: number) => void;
  preview: (trackId: number) => unknown;
  toggleShuffle: () => void;
  cycleRepeat: () => void;
  toggleAudition: () => void;
  smoothCrate: () => unknown;
  openGigReadiness: () => void;
  openSyncProvision: () => void;
  openUsbExport: () => void;
  /** M3U8 書き出しダイアログを開く (#290)。 */
  openM3uExport: (playlistId: number) => void;
  openRipDialog: () => void;
  openRules: () => void;
  openSmartEditor: () => void;
  /** 「検索をスマートプレイリストとして保存」の名前入力ダイアログを開く (#127)。 */
  openSaveSearch: (target: SaveSearchTarget) => void;
  openAssist: () => void;
  /** 実処理がコンポーネント内にあるコマンド (commands/handlers.ts) を呼ぶ。 */
  invokeHandler: (id: CommandId) => boolean;
  hasHandler: (id: CommandId) => boolean;
  /** 「前回入れたプレイリスト」に記録する。 */
  rememberPlaylist: (playlistId: number) => void;
  /** ライブラリを変えたあとの取り直し。 */
  libraryChanged: () => void;
}

export interface CommandContext {
  /** 選択中の曲 (ストアの選択の順)。 */
  selectedTrackIds: readonly number[];
  viewMode: ViewMode;
  displayMode: DisplayMode;
  selectedPlaylistId: number | null;
  playlists: readonly PlaylistLike[];
  /** 「前回入れたプレイリスト」(新しい順)。 */
  recentPlaylistIds: readonly number[];
  rightRailVisible: boolean;
  /** 中央ペインが表示している一覧 (検索の保存に使う。#127)。 */
  trackListQuery?: TrackListQuery;
  crateCount: number;
  currentTrackId: number | null;
  isPlaying: boolean;
  api: CommandApi;
  ui: CommandUi;
  notify: (kind: NotifyKind, message: string) => void;
}

/** 有効なら true、無効なら理由 (パレットのツールチップに出す)。 */
export type Enabled = true | string;

/** 二段階のコマンドの次の候補 (プレイリスト・星の数など)。 */
export interface CommandChoice {
  key: string;
  label: string;
  icon?: string;
  keywords?: string[];
  /** 右に添える補足 (「最近」など)。 */
  hint?: string;
  run: (ctx: CommandContext) => unknown;
}

export interface CommandSpec {
  /** 省略時は常に有効。 */
  enabled?: (ctx: CommandContext) => Enabled;
  /** 一段で実行するコマンド。 */
  run?: (ctx: CommandContext) => unknown;
  /** 二段階: 次の候補リスト (選ぶと候補の run を実行する)。 */
  choices?: (ctx: CommandContext) => CommandChoice[];
  /** 破壊的: run は確認 UI を開くだけ。 */
  destructive?: boolean;
}

export const NO_SELECTION = "曲を選択してください";

const needsSelection = (ctx: CommandContext): Enabled =>
  ctx.selectedTrackIds.length > 0 ? true : NO_SELECTION;

const ids = (ctx: CommandContext): number[] => [...ctx.selectedTrackIds];
const first = (ctx: CommandContext): number => ctx.selectedTrackIds[0];

const errorNotifier = (ctx: CommandContext) => (message: string) => ctx.notify("error", message);

/** プレイリスト以外のビュー (Artists / セット履歴) では表示モードを切り替えない。 */
const displayModeEnabled =
  (mode: DisplayMode) =>
  (ctx: CommandContext): Enabled => {
    if (ctx.viewMode === "artists" || ctx.viewMode === "history") return "この画面では切り替えられません";
    return ctx.displayMode === mode ? "表示中" : true;
  };

/** 実処理がコンポーネント内にある (ツールバー等) コマンド。 */
const viaHandler = (id: CommandId): CommandSpec => ({
  enabled: (ctx) => (ctx.ui.hasHandler(id) ? true : "いまは使えません"),
  run: (ctx) => ctx.ui.invokeHandler(id),
});

/** プレイリストに追加できるプレイリスト (フォルダ・スマートを除く)。「前回入れた」ものを先に。 */
export function addablePlaylists(ctx: CommandContext): { playlist: PlaylistLike; recent: boolean }[] {
  const targets = ctx.playlists.filter((p) => !p.isFolder && !p.isSmart);
  const recent = ctx.recentPlaylistIds
    .map((id) => targets.find((p) => p.playlistId === id))
    .filter((p): p is PlaylistLike => p !== undefined);
  const recentSet = new Set(recent.map((p) => p.playlistId));
  return [
    ...recent.map((playlist) => ({ playlist, recent: true })),
    ...targets.filter((p) => !recentSet.has(p.playlistId)).map((playlist) => ({ playlist, recent: false })),
  ];
}

const RATING_STARS = [5, 4, 3, 2, 1, 0] as const;

export const COMMAND_SPECS: Partial<Record<CommandId, CommandSpec>> = {
  // ---- 選択した曲 ----
  play: {
    enabled: needsSelection,
    // Enter と同じ: 試聴を抜けて選択の先頭の曲を再生する。
    run: (ctx) =>
      trackActions.runTrackAction(errorNotifier(ctx), "play", async () => {
        await ctx.api.ensureNormalPlay();
        await ctx.api.playTrack(first(ctx));
      }),
  },
  preview: { enabled: needsSelection, run: (ctx) => ctx.ui.preview(first(ctx)) },
  rate: {
    enabled: needsSelection,
    choices: () =>
      RATING_STARS.map((stars) => ({
        key: `rate:${stars}`,
        label: stars === 0 ? "なし (0)" : `${"★".repeat(stars)}${"☆".repeat(5 - stars)} (${stars})`,
        keywords: [String(stars)],
        run: (ctx: CommandContext) => {
          const targets = ids(ctx);
          return trackActions.runTrackAction(errorNotifier(ctx), "rating", async () => {
            try {
              await trackActions.setRatingForTracks(ctx.api, targets, starsToRating(stars));
            } finally {
              // 失敗しても取り直して、一覧を実際の値に合わせる (右クリックの星と同じ)。
              ctx.ui.libraryChanged();
            }
          });
        },
      })),
  },
  addToCrate: { enabled: needsSelection, run: (ctx) => ctx.ui.addToCrate(ids(ctx)) },
  addToPlaylist: {
    enabled: (ctx) => {
      const sel = needsSelection(ctx);
      if (sel !== true) return sel;
      return addablePlaylists(ctx).length > 0 ? true : "追加できるプレイリストがありません";
    },
    choices: (ctx) =>
      addablePlaylists(ctx).map(({ playlist, recent }) => ({
        key: `playlist:${playlist.playlistId}`,
        label: playlist.name,
        icon: "list",
        hint: recent ? "最近" : undefined,
        run: (c: CommandContext) => {
          const targets = ids(c);
          if (targets.length === 0) return false;
          // 右クリック「プレイリストに追加」と同じ手順 (lib/trackActions.ts)。
          return trackActions.runTrackAction(errorNotifier(c), "addToPlaylist", async () => {
            await trackActions.addTracksToPlaylist(
              c.api,
              c.playlists,
              playlist.playlistId,
              targets,
            );
            c.ui.rememberPlaylist(playlist.playlistId);
            c.ui.libraryChanged();
            // 成功は操作履歴の記録のトーストで知らせる (戻せないときも要約を出す。#126)。
          });
        },
      })),
  },
  playNext: {
    enabled: needsSelection,
    run: (ctx) =>
      trackActions.runTrackAction(errorNotifier(ctx), "playNext", () =>
        trackActions.playNextTracks(ctx.api, ids(ctx)),
      ),
  },
  enqueue: {
    enabled: needsSelection,
    run: (ctx) =>
      trackActions.runTrackAction(errorNotifier(ctx), "enqueue", () =>
        trackActions.enqueueTracks(ctx.api, ids(ctx)),
      ),
  },
  analyze: {
    enabled: needsSelection,
    // 手動の解析なので再解析を強制する (右クリック「解析」と同じ)。
    run: (ctx) =>
      trackActions.runTrackAction(errorNotifier(ctx), "analyze", () =>
        ctx.api.analyzeTracks(ids(ctx), true),
      ),
  },
  findSimilar: { enabled: needsSelection, run: (ctx) => ctx.ui.findSimilar(first(ctx)) },
  getInfo: { enabled: needsSelection, run: (ctx) => ctx.ui.openGetInfo(ids(ctx)) },
  addTag: { enabled: needsSelection, run: (ctx) => ctx.ui.openAddTag(ids(ctx)) },
  convert: { enabled: needsSelection, run: (ctx) => ctx.ui.openConvert(ids(ctx), "export") },
  convertReplace: { enabled: needsSelection, run: (ctx) => ctx.ui.openConvert(ids(ctx), "replace") },
  deleteTracks: {
    enabled: needsSelection,
    destructive: true,
    // 即実行しない: 既存の確認ダイアログを開くだけ。
    run: (ctx) => ctx.ui.confirmDeleteTracks(ids(ctx)),
  },

  // ---- 再生 ----
  togglePlay: {
    enabled: (ctx) => (ctx.isPlaying || ctx.currentTrackId !== null ? true : "再生中の曲がありません"),
    run: (ctx) => (ctx.isPlaying ? ctx.api.pause() : ctx.api.resume()),
  },
  prevTrack: { run: (ctx) => ctx.api.playPrev() },
  nextTrack: { run: (ctx) => ctx.api.playNext() },
  toggleShuffle: { run: (ctx) => ctx.ui.toggleShuffle() },
  cycleRepeat: { run: (ctx) => ctx.ui.cycleRepeat() },
  toggleAudition: { run: (ctx) => ctx.ui.toggleAudition() },

  // ---- 移動 ----
  goLibrary: { run: (ctx) => ctx.ui.goView("library") },
  goInbox: { run: (ctx) => ctx.ui.goView("inbox") },
  goHistory: { run: (ctx) => ctx.ui.goView("history") },
  goArtists: { run: (ctx) => ctx.ui.goView("artists") },
  goRecent: { run: (ctx) => ctx.ui.goView("recent") },
  openPlaylist: {
    enabled: (ctx) =>
      ctx.playlists.some((p) => !p.isFolder) ? true : "プレイリストがありません",
    choices: (ctx) =>
      ctx.playlists
        .filter((p) => !p.isFolder)
        .map((p) => ({
          key: `open:${p.playlistId}`,
          label: p.name,
          icon: p.isSmart ? "sliders" : "list",
          hint: p.playlistId === ctx.selectedPlaylistId && ctx.viewMode === "playlist" ? "表示中" : undefined,
          run: (c: CommandContext) => c.ui.openPlaylist(p.playlistId),
        })),
  },
  focusSearch: { run: (ctx) => ctx.ui.focusSearch() },
  showList: { enabled: displayModeEnabled("list"), run: (ctx) => ctx.ui.setDisplayMode("list") },
  showAlbums: { enabled: displayModeEnabled("albums"), run: (ctx) => ctx.ui.setDisplayMode("albums") },
  showTrackWall: { enabled: displayModeEnabled("tracks"), run: (ctx) => ctx.ui.setDisplayMode("tracks") },
  railNow: { run: (ctx) => ctx.ui.showRailTab("now") },
  railNext: { run: (ctx) => ctx.ui.showRailTab("next") },
  railCrate: { run: (ctx) => ctx.ui.showRailTab("crate") },
  railSimilar: { run: (ctx) => ctx.ui.showRailTab("similar") },

  // ---- アプリ ----
  // Ctrl/Cmd+] は「表示」(閉じない)。閉じるのは hideRightPane (パレットのみ)。
  toggleRightPane: {
    enabled: (ctx) => (ctx.rightRailVisible ? "表示中" : true),
    run: (ctx) => ctx.ui.setRightRailVisible(true),
  },
  hideRightPane: {
    enabled: (ctx) => (ctx.rightRailVisible ? true : "表示していません"),
    run: (ctx) => ctx.ui.setRightRailVisible(false),
  },
  openSettings: { run: (ctx) => ctx.ui.openSettings() },
  openShortcutHelp: { run: (ctx) => ctx.ui.openShortcutHelp() },
  openActivity: { run: (ctx) => ctx.ui.openActivity() },
  undo: { run: (ctx) => ctx.ui.undoLatest() },
  newPlaylist: viaHandler("newPlaylist"),
  newFolder: viaHandler("newFolder"),
  newSmartPlaylist: { run: (ctx) => ctx.ui.openSmartEditor() },
  saveSearchAsSmart: {
    enabled: (ctx) => {
      const t = saveSearchTarget(ctx.trackListQuery, ctx.playlists);
      return typeof t === "string" ? t : true;
    },
    run: (ctx) => {
      const t = saveSearchTarget(ctx.trackListQuery, ctx.playlists);
      if (typeof t !== "string") ctx.ui.openSaveSearch(t);
    },
  },
  openRules: { run: (ctx) => ctx.ui.openRules() },
  openAssist: { run: (ctx) => ctx.ui.openAssist() },

  // ---- セット / 同期 ----
  smoothCrate: {
    enabled: (ctx) =>
      ctx.crateCount >= SMOOTH_MIN_TRACKS ? true : `Crate に ${SMOOTH_MIN_TRACKS} 曲以上必要です`,
    run: (ctx) => ctx.ui.smoothCrate(),
  },
  gigReadiness: { run: (ctx) => ctx.ui.openGigReadiness() },
  syncProvision: { run: (ctx) => ctx.ui.openSyncProvision() },

  // ---- 取り込み / 書き出し ----
  importFiles: viaHandler("importFiles"),
  importFolders: viaHandler("importFolders"),
  importItunesXml: viaHandler("importItunesXml"),
  restoreSmart: viaHandler("restoreSmart"),
  importM3u: viaHandler("importM3u"),
  exportItunesXml: viaHandler("exportItunesXml"),
  // 表示中のプレイリスト (スマート可・フォルダ不可) を書き出す。
  exportM3u: {
    enabled: (ctx) =>
      m3uExportBlockedReason(currentM3uTarget(ctx.viewMode, ctx.selectedPlaylistId, ctx.playlists)) ??
      true,
    run: (ctx) => {
      const pl = currentM3uTarget(ctx.viewMode, ctx.selectedPlaylistId, ctx.playlists);
      if (pl && !pl.isFolder) ctx.ui.openM3uExport(pl.playlistId);
    },
  },
  rescanFiles: viaHandler("rescanFiles"),
  ripCd: { run: (ctx) => ctx.ui.openRipDialog() },
  usbExport: { run: (ctx) => ctx.ui.openUsbExport() },
};

/** コマンドが今使えるか (使えなければ理由)。未登録のコマンドは使えない。 */
export function commandEnabled(id: CommandId, ctx: CommandContext): Enabled {
  const spec = COMMAND_SPECS[id];
  if (!spec) return "未対応";
  return spec.enabled ? spec.enabled(ctx) : true;
}

/**
 * 一段のコマンドを実行する (キーボードショートカット・ツールバーから)。
 * 使えないとき・二段階のコマンドのときは何もせず false。
 * 失敗の通知は各コマンド (runTrackAction 等) が行う。ここでは投げ直さずログだけ残す。
 */
export async function runCommand(id: CommandId, ctx: CommandContext): Promise<boolean> {
  const spec = COMMAND_SPECS[id];
  if (!spec?.run) return false;
  if (commandEnabled(id, ctx) !== true) return false;
  try {
    await spec.run(ctx);
  } catch (err) {
    console.error(`Command failed (${id}):`, err);
  }
  return true;
}
