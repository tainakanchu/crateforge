// 接続状態から「/connect・/servers・/ のどこへ送るか」を決める（純関数。_layout の Gate が使う）。

import type { ConnectionStatus } from "@crateforge/core";

export interface GateInput {
  status: ConnectionStatus;
  /** 保存済みの接続先に届かないだけ（core の selectIsOffline）。接続監視が自動で再試行する。 */
  offline: boolean;
  /** いま /connect 画面にいるか。 */
  onConnect: boolean;
  /** いま /servers（サーバー一覧）にいるか。 */
  onServers?: boolean;
  /** 登録済みサーバーがあるか（複数サーバー #92）。 */
  hasServers?: boolean;
  /** /connect がサーバー追加モード（接続中に開く。接続済みでも / へ戻さない）か。 */
  adding?: boolean;
}

/**
 * 送り先。null は「そのまま」。
 * - 接続先が無い（idle）/ トークン不一致など入れ直しが必要なエラー → /connect。
 *   ただし idle で登録済みサーバーがある（切断した・接続中のサーバーを削除した）ならサーバー一覧へ。
 *   サーバー一覧にいる間は（別サーバーへ切り替えられるので）そのまま。
 * - 接続先に届かないだけ（offline）は /connect へ飛ばさない。画面はそのまま、シェルの
 *   バナーで知らせ、接続監視（useConnectionMonitor）が戻り次第 "connected" に復帰させる。
 * - 接続できたら /connect から / へ（サーバー追加モードは除く）。
 */
export function gateTarget({
  status,
  offline,
  onConnect,
  onServers = false,
  hasServers = false,
  adding = false,
}: GateInput): "/connect" | "/servers" | "/" | null {
  const mustConnect = status === "idle" || (status === "error" && !offline);
  if (mustConnect) {
    if (onConnect) return null;
    if (hasServers && onServers) return null;
    if (status === "idle" && hasServers) return "/servers";
    return "/connect";
  }
  if (status === "connected" && onConnect && !adding) return "/";
  return null;
}
