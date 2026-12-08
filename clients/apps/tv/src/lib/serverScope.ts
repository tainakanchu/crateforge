// サーバー切替でデータを混ぜない配線（複数サーバー #92）。
// core はサーバー切替時にプレイヤーのキューを消す。TV はキャッシュを永続化しないので、
// ここで React Query のキャッシュ（別サーバーの一覧）を消すだけでよい。

import { onActiveServerChange } from "@crateforge/core";

import { queryClient } from "@/lib/queryClient";

/** アクティブサーバーが別サーバーに変わったときの掃除。 */
export function handleActiveServerChange(): void {
  // 進行中の取得も止めて捨てる（旧サーバーの応答を新しいキャッシュに入れない）。
  void queryClient.cancelQueries();
  queryClient.clear();
}

let installed: (() => void) | null = null;

/** 配線を張る（冪等）。接続ストアの hydrate より前に呼ぶ（起動時の自動切替も拾うため）。 */
export function installServerScope(): () => void {
  if (installed) return installed;
  const off = onActiveServerChange(handleActiveServerChange);
  installed = () => {
    off();
    installed = null;
  };
  return installed;
}
