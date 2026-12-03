/**
 * 曲のドラッグ (OS のファイルドラッグ / アプリ内のドラッグ) の座標・判定の純粋ロジック。
 * docs/drag-out/design.md §6 / §7.3。DOM に触らないのでテストできる (tests/desktop/dragGeometry.test.ts)。
 */

export type DragPlatform = "windows" | "macos" | "linux";

/** `navigator.userAgent` から OS を見分ける (既存の disc.ts と同じ見分け方)。 */
export function detectDragPlatform(userAgent: string): DragPlatform {
  if (userAgent.includes("Win")) return "windows";
  if (userAgent.includes("Mac")) return "macos";
  return "linux";
}

/**
 * Tauri の drag-drop イベントの `position` を CSS px (ビューポート座標) に直す。
 * Tauri は「物理」と書くが、実際に物理ピクセルなのは Windows (WebView2) だけで、
 * macOS (ポイント) と Linux (GTK の論理座標) はそのまま CSS px (wry 0.55.1 のソースと Windows 実機で確認)。
 */
export function dragPointToClient(
  pos: { x: number; y: number },
  platform: DragPlatform,
  devicePixelRatio: number,
): { x: number; y: number } {
  if (platform !== "windows") return { x: pos.x, y: pos.y };
  const dpr = devicePixelRatio > 0 && Number.isFinite(devicePixelRatio) ? devicePixelRatio : 1;
  return { x: pos.x / dpr, y: pos.y / dpr };
}

/** ドラッグを始めるまでの移動量 (CSS px)。Windows の既定 `SM_CXDRAG` (4px) 相当。 */
export const DRAG_THRESHOLD_PX = 5;

/** 押した位置から (dx, dy) 動いたらドラッグを始めるか (斜めの距離で判定)。 */
export function exceedsDragThreshold(dx: number, dy: number): boolean {
  return dx * dx + dy * dy >= DRAG_THRESHOLD_PX * DRAG_THRESHOLD_PX;
}

/**
 * 行の上の y から挿入位置を決める: 行の上半分なら その行の手前 (index)、下半分なら後ろ (index + 1)。
 * (HTML5 DnD のときの規則をそのまま移したもの。)
 */
export function insertionIndex(clientY: number, rowTop: number, rowHeight: number, index: number): number {
  return clientY < rowTop + rowHeight / 2 ? index : index + 1;
}

/** 自動スクロールが効く、スクロール領域の上下端からの距離 (CSS px)。 */
export const AUTO_SCROLL_EDGE_PX = 40;
/** 端ちょうどでの 1 フレームあたりのスクロール量 (CSS px)。 */
export const AUTO_SCROLL_MAX_PX = 18;

/**
 * 最後に分かっているホバー位置 y での 1 フレームあたりのスクロール量 (上が負)。端に近いほど速い。
 * 領域の外 (上下) にはみ出していても、左右がその領域なら端と同じ速さ (ウィンドウの端に寄せたまま止めたとき)。
 * 端から外れたら 0。時間 (`over` がしばらく来ない) では止めない (それは呼び出し側の約束)。
 */
export function autoScrollStep(
  y: number,
  top: number,
  bottom: number,
  edge = AUTO_SCROLL_EDGE_PX,
  max = AUTO_SCROLL_MAX_PX,
): number {
  if (bottom - top < edge * 2) edge = Math.max(4, (bottom - top) / 3);
  const fromTop = y - top;
  if (fromTop < edge) {
    const t = Math.min(1, Math.max(0, (edge - fromTop) / edge));
    return -Math.max(1, Math.round(max * t));
  }
  const fromBottom = bottom - y;
  if (fromBottom < edge) {
    const t = Math.min(1, Math.max(0, (edge - fromBottom) / edge));
    return Math.max(1, Math.round(max * t));
  }
  return 0;
}

/** アプリ内のドロップ先。DOM の `data-drop-kind` と付随する data 属性から決める。 */
export type DropTarget =
  | { kind: "playlist"; playlistId: number }
  | { kind: "crate" }
  | { kind: "crate-row"; index: number }
  | { kind: "track-row"; rowIndex: number }
  | { kind: "track-list" }
  | { kind: "queue-row"; index: number };

export type DropTargetKind = DropTarget["kind"];

const intAttr = (v: string | undefined): number | null => {
  if (v === undefined || v.trim() === "") return null;
  const n = Number(v);
  return Number.isInteger(n) ? n : null;
};

/**
 * `data-drop-kind` の付いた要素の dataset からドロップ先を引く。属性が足りない / 不正なら null。
 * (`data-playlist-id` → `playlistId`、`data-index` → `index`、`data-row-index` → `rowIndex`。)
 */
export function resolveDropTarget(dataset: Record<string, string | undefined>): DropTarget | null {
  switch (dataset.dropKind) {
    case "playlist": {
      const id = intAttr(dataset.playlistId);
      return id === null ? null : { kind: "playlist", playlistId: id };
    }
    case "crate":
      return { kind: "crate" };
    case "crate-row": {
      const i = intAttr(dataset.index);
      return i === null || i < 0 ? null : { kind: "crate-row", index: i };
    }
    case "track-row": {
      const i = intAttr(dataset.rowIndex);
      return i === null || i < 0 ? null : { kind: "track-row", rowIndex: i };
    }
    case "track-list":
      return { kind: "track-list" };
    case "queue-row": {
      const i = intAttr(dataset.index);
      return i === null || i < 0 ? null : { kind: "queue-row", index: i };
    }
    default:
      return null;
  }
}

/** ドラッグを始めた場所。 */
export type DragSource = "tracks" | "albums" | "artists" | "similar" | "crate" | "queue";

/** ドロップ先が受け付けるかを決めるための、その時点の状態。 */
export interface DropContext {
  source: DragSource;
  /** 一覧が手動並べ替えできる状態 (通常プレイリストを手動順・検索なしで表示中)。 */
  manualReorder: boolean;
  /** プレイリストの種類。見つからなければ undefined。 */
  playlist?: (id: number) => { isFolder: boolean; isSmart: boolean; isViewing: boolean } | undefined;
}

/**
 * ドロップ先がそのドラッグを受け付けるか (ui-spec §3.1 の規則):
 * - プレイリスト: 通常のプレイリストだけ (フォルダ・スマート・表示中のプレイリスト自身は除く)。どこから運んだ曲でも。
 * - Crate (リスト全体): Crate 以外から運んだ曲を追加。Crate の行 (`crate-row`) は Crate 内の並べ替えだけ。
 * - 一覧の行 / 行の無い余白: 手動並べ替えできる一覧で、その一覧から運んだ曲だけ。
 * - Up Next の行: Up Next 内の並べ替えだけ。
 */
export function acceptsDrop(target: DropTarget, ctx: DropContext): boolean {
  switch (target.kind) {
    case "playlist": {
      const pl = ctx.playlist?.(target.playlistId);
      return !!pl && !pl.isFolder && !pl.isSmart && !pl.isViewing;
    }
    case "crate":
      return ctx.source !== "crate";
    case "crate-row":
      return ctx.source === "crate";
    case "track-row":
    case "track-list":
      return ctx.manualReorder && ctx.source === "tracks";
    case "queue-row":
      return ctx.source === "queue";
  }
}

/** `from` の要素を `to` の位置へ動かした並び (表示だけのプレビュー用)。範囲外なら元のまま。 */
export function moveItem<T>(items: readonly T[], from: number, to: number): T[] {
  if (from === to || from < 0 || to < 0 || from >= items.length || to >= items.length) {
    return items.slice();
  }
  const next = items.slice();
  const [m] = next.splice(from, 1);
  next.splice(to, 0, m);
  return next;
}

/**
 * 運ぶ曲を決める: 掴んだ行が選択中なら選択中の曲 (表示順)、未選択ならその行だけ。
 * **件数の上限は掛けない** (アプリ内のドロップ先へは全部渡す。外へ運ぶファイルの上限は Rust 側)。
 */
export function dragTrackIds(
  grabbedId: number,
  isSelected: boolean,
  orderedSelection: () => readonly number[],
): number[] {
  if (!isSelected) return [grabbedId];
  const ids = orderedSelection();
  const seen = new Set<number>();
  const out: number[] = [];
  for (const id of ids) {
    if (!seen.has(id)) {
      seen.add(id);
      out.push(id);
    }
  }
  return out.length > 0 ? out : [grabbedId];
}

/** pointerdown でドラッグの候補にしない要素 (入力欄・ボタン・★ など)。 */
export const NO_TRACK_DRAG_SELECTOR =
  "input, textarea, select, button, a, [contenteditable=''], [contenteditable='true'], [data-no-track-drag]";
