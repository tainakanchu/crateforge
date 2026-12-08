// グローバルトーストの並びを更新する純粋関数 (store の pushToast / upsertToast が使う)。

/** upsert で扱うトーストの最小形 (store の Toast と同じ形の部分集合)。 */
export interface KeyedToast {
  id: number;
  key?: string;
  /** 同時に出す数の上限と、同じ種類の置き換えの単位 (例: 操作の記録のトースト)。 */
  group?: string;
  /** group 内の種類。group の直前のトーストと同じ種類なら新しく足さずに置き換える。 */
  groupKind?: string;
  /** group のトーストを同時に出す上限。超えたら group の古いものから消す。 */
  groupMax?: number;
}

/**
 * 同じ key のトーストがあれば同じ位置で置き換え、無ければ末尾に足す。
 * key が無ければ常に末尾に足す。
 *
 * group 付きのトーストは、key が一致しなくても group の直前のトーストと groupKind が同じなら
 * その位置で置き換える (評価を続けて変えたときなどに 1 枚にまとめる)。そのうえで group の
 * トーストが groupMax を超えたら、group の古いものから消す。
 *
 * 置き換えでは新しい id を使う (呼び出し側が渡す): 表示時間のタイマーが id ごとなので、
 * 置き換えたトーストは表示時間を数え直す。同じ key が複数あった場合は先頭だけ残す。
 */
export function upsertToastList<T extends KeyedToast>(toasts: readonly T[], toast: T): T[] {
  return capGroup(placeToast(toasts, toast), toast);
}

function placeToast<T extends KeyedToast>(toasts: readonly T[], toast: T): T[] {
  let index = toast.key === undefined ? -1 : toasts.findIndex((t) => t.key === toast.key);
  if (index < 0 && toast.group !== undefined && toast.groupKind !== undefined) {
    const last = findLastIndex(toasts, (t) => t.group === toast.group);
    if (last >= 0 && toasts[last].groupKind === toast.groupKind) index = last;
  }
  if (index < 0) return [...toasts, toast];
  const next: T[] = [];
  toasts.forEach((t, i) => {
    if (i === index) next.push(toast);
    else if (toast.key === undefined || t.key !== toast.key) next.push(t);
  });
  return next;
}

function capGroup<T extends KeyedToast>(toasts: T[], toast: T): T[] {
  const { group, groupMax } = toast;
  if (group === undefined || groupMax === undefined) return toasts;
  let excess = toasts.filter((t) => t.group === group).length - Math.max(1, groupMax);
  if (excess <= 0) return toasts;
  return toasts.filter((t) => {
    if (excess > 0 && t.group === group && t !== toast) {
      excess--;
      return false;
    }
    return true;
  });
}

function findLastIndex<T>(list: readonly T[], pred: (t: T) => boolean): number {
  for (let i = list.length - 1; i >= 0; i--) if (pred(list[i])) return i;
  return -1;
}
