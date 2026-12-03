/**
 * 曲のドラッグの並べ替えヘルパ (プレイリスト内の手動並べ替え / Alt+↑↓)。
 *
 * 曲のドラッグそのもの (OS のファイルドラッグ・アプリ内のドロップ先) は selfDragController.ts /
 * dragGeometry.ts (docs/drag-out/design.md)。HTML5 DnD (dataTransfer) はもう使わない。
 */

/**
 * ID 列 `order` から `moving` を抜き出し、アンカー位置へ 1 ブロックとして差し込む。
 *
 * - `insertBeforeId` があればその手前へ。
 * - 無ければ `insertAfterId` の直後へ。
 * - どちらも解決できなければ末尾へ。
 *
 * moving 同士の並びは `order` 内の順序を保つ。表示中の一覧（部分ロード）と
 * DB の全曲順の両方に同じアンカー（trackId）で適用できるのがポイント。
 */
export function moveIdsWithin(
  order: number[],
  moving: number[],
  insertBeforeId: number | null,
  insertAfterId: number | null,
): number[] {
  const movingSet = new Set(moving);
  const block = order.filter((id) => movingSet.has(id));
  if (block.length === 0) return order;
  const rest = order.filter((id) => !movingSet.has(id));

  let at = rest.length;
  if (insertBeforeId != null) {
    const i = rest.indexOf(insertBeforeId);
    if (i >= 0) at = i;
  } else if (insertAfterId != null) {
    const i = rest.indexOf(insertAfterId);
    if (i >= 0) at = i + 1;
  }
  return [...rest.slice(0, at), ...block, ...rest.slice(at)];
}

/**
 * 表示中の一覧 `ids` に対する挿入位置 `dropIndex` (0..ids.length) から、
 * moveIdsWithin 用のアンカー（移動対象を除いた前後の trackId）を求める。
 */
export function anchorsForDrop(
  ids: number[],
  moving: number[],
  dropIndex: number,
): { before: number | null; after: number | null } {
  const movingSet = new Set(moving);
  let before: number | null = null;
  for (let i = dropIndex; i < ids.length; i++) {
    if (!movingSet.has(ids[i])) {
      before = ids[i];
      break;
    }
  }
  let after: number | null = null;
  for (let i = dropIndex - 1; i >= 0; i--) {
    if (!movingSet.has(ids[i])) {
      after = ids[i];
      break;
    }
  }
  return { before, after };
}
