// Albums 表示モード (AlbumsView) のキーボード操作の純ロジック。
// カードのグリッド上のフォーカス移動と、展開したアルバムの曲一覧へのカーソルの出入り。
// tests/desktop/albumGridKeys.test.ts で固定。配線は components/AlbumsView.tsx。

/** キーボードのフォーカス位置。カード (アルバムの通し番号) か、展開中のアルバムの曲 (アルバム内の番号)。 */
export type AlbumFocus =
  | { kind: "card"; index: number }
  | { kind: "track"; index: number };

export type AlbumNavKey = "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown" | "Home" | "End";

export function isAlbumNavKey(key: string): key is AlbumNavKey {
  return (
    key === "ArrowLeft" ||
    key === "ArrowRight" ||
    key === "ArrowUp" ||
    key === "ArrowDown" ||
    key === "Home" ||
    key === "End"
  );
}

/** キーイベントが起きた状況 (DOM から読み取った結果)。 */
export interface AlbumKeyTarget {
  /** メニュー・ポップオーバー (右クリックメニュー、サイドバーのメニュー、並び替えなど) が開いている。 */
  popupOpen: boolean;
  /** イベントの対象が Albums のビューの中にある。 */
  inView: boolean;
  /** どこにもフォーカスが無い (対象が body / html)。 */
  unfocused: boolean;
  /** 対象がボタン・リンク・メニュー項目など、Enter で自分の動作をする要素。 */
  interactive: boolean;
}

/**
 * Albums のキー操作として扱ってよいか (入力欄・モーダルの除外は lib/listKeys の isListKeyEvent が先に行う)。
 *
 * - メニュー・ポップオーバーが開いているあいだは扱わない (キーはそのメニューのもの)。
 * - ビューの中、またはどこにもフォーカスが無いとき: 扱う。ただしボタンなどの上の Enter はその要素に任せる。
 * - ビューの外の要素にフォーカスがあるとき (サイドバー・ツールバーのボタンなど): カーソル移動のキー
 *   (← → ↑ ↓ / Home / End) だけ扱う (曲の一覧と同じく、ボタンにフォーカスが残っていても動かせる)。
 *   Enter / Esc / Delete / F2 などは、その要素の操作を奪わないよう扱わない。
 */
export function acceptsAlbumKey(key: string, t: AlbumKeyTarget): boolean {
  if (t.popupOpen) return false;
  if (t.inView || t.unfocused) return !(t.interactive && key === "Enter");
  return isAlbumNavKey(key);
}

export interface AlbumGridContext {
  /** アルバムの件数 (読み込んでいないものも含む)。 */
  count: number;
  /** 1 行のカード数。 */
  cols: number;
  /** 展開中のアルバムの通し番号 (展開していなければ null)。 */
  expandedIndex: number | null;
  /** 展開中のアルバムの曲数 (曲をまだ取得していない・展開していなければ 0)。 */
  expandedTrackCount: number;
}

/**
 * カードのグリッドだけでの移動 (展開行は考えない)。← → は 1 枚、↑ ↓ は 1 行 (cols 枚)、Home / End は先頭 / 末尾。
 * ↓ で真下にカードが無い (最後の行が短い) ときは、次の行があれば末尾のカードへ。どの向きも端では動かない。
 * current が null (フォーカスなし) なら、End は末尾、ほかは先頭から始める。count が 0 なら null。
 */
export function moveGridIndex(
  key: AlbumNavKey,
  current: number | null,
  count: number,
  cols: number,
): number | null {
  if (count <= 0) return null;
  const n = Math.max(1, Math.floor(cols));
  if (current === null) return key === "End" ? count - 1 : 0;
  const cur = Math.max(0, Math.min(count - 1, current));
  switch (key) {
    case "ArrowLeft":
      return Math.max(0, cur - 1);
    case "ArrowRight":
      return Math.min(count - 1, cur + 1);
    case "ArrowUp":
      return cur - n >= 0 ? cur - n : cur;
    case "ArrowDown": {
      if (cur + n < count) return cur + n;
      // 真下は空きだが、次の行がある (最後の行が短い) → その行の末尾へ。
      return Math.floor((count - 1) / n) > Math.floor(cur / n) ? count - 1 : cur;
    }
    case "Home":
      return 0;
    case "End":
      return count - 1;
  }
}

/**
 * フォーカスの移動先。
 *
 * - カード: グリッドの移動 (moveGridIndex)。ただし展開中のアルバムの曲一覧 (展開行) が真下にあれば
 *   ↓ で曲一覧の先頭へ、真上にあれば ↑ で曲一覧の末尾へ入る。
 * - 曲: ↑ ↓ で 1 曲ずつ、Home / End で先頭 / 末尾の曲。先頭の曲で ↑ なら展開中のアルバムのカードへ、
 *   末尾の曲で ↓ なら展開行の次の行の (展開中のアルバムと同じ列の) カードへ出る (次の行が無ければ動かない)。
 *   ← → は何もしない。展開していない (曲が無い) のに曲にフォーカスがあるときは、展開していたカードへ戻す。
 *
 * 移動しないときも同じ値を返す。
 */
export function moveAlbumFocus(
  focus: AlbumFocus | null,
  key: AlbumNavKey,
  ctx: AlbumGridContext,
): AlbumFocus | null {
  const { count, expandedIndex, expandedTrackCount: trackCount } = ctx;
  const cols = Math.max(1, Math.floor(ctx.cols));
  const open = expandedIndex !== null && expandedIndex >= 0 && expandedIndex < count;
  const expRow = open ? Math.floor(expandedIndex / cols) : -1;

  if (focus?.kind === "track") {
    if (!open || trackCount <= 0) return open ? { kind: "card", index: expandedIndex } : null;
    const i = Math.max(0, Math.min(trackCount - 1, focus.index));
    switch (key) {
      case "ArrowUp":
        return i > 0 ? { kind: "track", index: i - 1 } : { kind: "card", index: expandedIndex };
      case "ArrowDown": {
        if (i < trackCount - 1) return { kind: "track", index: i + 1 };
        const below = (expRow + 1) * cols + (expandedIndex % cols);
        const lastRow = Math.floor((count - 1) / cols);
        if (expRow + 1 > lastRow) return { kind: "track", index: i };
        return { kind: "card", index: Math.min(count - 1, below) };
      }
      case "Home":
        return { kind: "track", index: 0 };
      case "End":
        return { kind: "track", index: trackCount - 1 };
      default:
        return { kind: "track", index: i };
    }
  }

  const cur = focus ? focus.index : null;
  if (cur !== null && open && trackCount > 0) {
    const row = Math.floor(Math.max(0, Math.min(count - 1, cur)) / cols);
    if (key === "ArrowDown" && row === expRow) return { kind: "track", index: 0 };
    if (key === "ArrowUp" && row === expRow + 1) return { kind: "track", index: trackCount - 1 };
  }
  const next = moveGridIndex(key, cur, count, cols);
  return next === null ? null : { kind: "card", index: next };
}

/** 曲一覧の番号 a〜b (順不同・両端を含む) の要素 (範囲選択)。範囲は配列に収める。 */
export function sliceRange<T>(items: readonly T[], a: number, b: number): T[] {
  if (items.length === 0) return [];
  const clamp = (i: number) => Math.max(0, Math.min(items.length - 1, i));
  const lo = clamp(Math.min(a, b));
  const hi = clamp(Math.max(a, b));
  return items.slice(lo, hi + 1);
}
