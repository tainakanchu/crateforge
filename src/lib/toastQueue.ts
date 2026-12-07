// グローバルトーストの並びを更新する純粋関数 (store の pushToast / upsertToast が使う)。

/** upsert で扱うトーストの最小形 (store の Toast と同じ形の部分集合)。 */
export interface KeyedToast {
  id: number;
  key?: string;
}

/**
 * 同じ key のトーストがあれば同じ位置で置き換え、無ければ末尾に足す。
 * key が無ければ常に末尾に足す。
 *
 * 置き換えでは新しい id を使う (呼び出し側が渡す): 表示時間のタイマーが id ごとなので、
 * 置き換えたトーストは表示時間を数え直す。同じ key が複数あった場合は先頭だけ残す。
 */
export function upsertToastList<T extends KeyedToast>(toasts: readonly T[], toast: T): T[] {
  if (toast.key === undefined) return [...toasts, toast];
  const index = toasts.findIndex((t) => t.key === toast.key);
  if (index < 0) return [...toasts, toast];
  const next: T[] = [];
  toasts.forEach((t, i) => {
    if (i === index) next.push(toast);
    else if (t.key !== toast.key) next.push(t);
  });
  return next;
}
