import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export interface ApiServerStatus {
  /** 実際に使う有効フラグ。サーバーとして起動中 (serverMode) は設定に関係なく true。 */
  enabled: boolean;
  /** 保存されている設定の「有効」。設定を保存し直すときはこちらを送る (serverMode の true を保存しない)。 */
  configuredEnabled: boolean;
  running: boolean;
  /** 稼働中は実際に待ち受けているポート (フォールバック後)、停止中は設定値。 */
  port: number;
  /** 設定上の希望ポート。稼働中に port と違えば、使用中のため別ポートで起動した。 */
  configuredPort: number;
  url: string | null;
  lanEnabled: boolean;
  token: string | null;
  lanUrls: string[];
  /** サーバーとして起動中 (`crateforge --server`、トレイ常駐)。API サーバーは設定に関係なく常に動く。 */
  serverMode: boolean;
}

/// API サーバーの現在の状態を取得。
export async function getApiServerStatus(): Promise<ApiServerStatus> {
  return invoke("get_api_server_status");
}

/// API サーバーの設定を更新し、必要に応じて起動／停止する。
/// bind 失敗時は throw される（enabled は保存されるが running=false になる）。
export async function setApiServerConfig(
  enabled: boolean,
  port: number,
): Promise<ApiServerStatus> {
  return invoke("set_api_server_config", { enabled, port });
}

/// LAN 公開を有効／無効にする。有効化時にトークンが自動生成される。
export async function setApiLanEnabled(enabled: boolean): Promise<ApiServerStatus> {
  return invoke("set_api_lan_enabled", { enabled });
}

/// アクセストークンを再生成する。既存の URL のトークンは無効になる。
export async function regenerateApiToken(): Promise<ApiServerStatus> {
  return invoke("regenerate_api_token");
}

/// ログイン時にサーバーとして起動する (`crateforge --server`) よう登録されているか。
export async function getAutostart(): Promise<boolean> {
  return invoke("get_autostart");
}

/// ログイン時の自動起動を登録 / 解除し、反映後の状態を返す。
export async function setAutostart(enabled: boolean): Promise<boolean> {
  return invoke("set_autostart", { enabled });
}

export interface ServerNameInfo {
  /** ユーザー設定のサーバー名。未設定なら null。 */
  name: string | null;
  /** 未設定時に使われる既定名 (ホスト名)。 */
  defaultName: string;
}

/// サーバー名の設定を取得する。
export async function getServerName(): Promise<ServerNameInfo> {
  return invoke("get_server_name");
}

/// サーバー名を設定する。空文字・空白のみで既定名に戻す。64 文字超は throw。
export async function setServerName(name: string): Promise<ServerNameInfo> {
  return invoke("set_server_name", { name });
}

/// QR コードを SVG 文字列として生成する。
export async function lanQrSvg(data: string): Promise<string> {
  return invoke("lan_qr_svg", { data });
}

/// ペアリングコードを入力して TV/モバイル端末を承認する。
/// - true: 承認成功。
/// - false: コードが見つからない / 有効期限切れ。
/// - throws: LAN トークンが無効（LAN 無効時）。
export type DeviceRole = "remote" | "sync";

export async function approvePairing(
  code: string,
  role: DeviceRole = "remote",
): Promise<boolean> {
  return invoke("approve_pairing", { code, role });
}

/// 未承認ペアリングセッション一覧を返す（デスクトップ UI 向け）。
export interface PairingInfo {
  code: string;
  ageSecs: number;
}

export async function listPendingPairings(): Promise<PairingInfo[]> {
  return invoke("list_pending_pairings");
}

/// クライアントがペアリングを要求したとき（API がセッションを生成したとき）に
/// 発火するイベントの payload。
export interface PairingRequest {
  session: string;
  code: string;
  deviceName: string | null;
  platform: string | null;
  ageSecs: number;
}

/// ペアリング要求イベントを購読する。デスクトップ側で承認ポップアップを出すために使う。
export function onPairingRequested(
  cb: (req: PairingRequest) => void,
): Promise<UnlistenFn> {
  return listen<PairingRequest>("pairing-requested", (e) => cb(e.payload));
}

/// ペアリング済み（承認済み）デバイス。トークンは含まれない（漏洩防止）。
export interface PairedDevice {
  id: string;
  deviceName: string | null;
  platform: string | null;
  role: DeviceRole;
  createdAt: string;
}

/// ペアリング済みデバイスの一覧を取得する（デスクトップ管理 UI 向け）。
export async function listPairedDevices(): Promise<PairedDevice[]> {
  return invoke("list_paired_devices");
}

/// 指定 ID のデバイスを失効させる。その端末のトークンだけが無効になり、
/// 他の端末や旧来の共有トークンには影響しない。存在しない ID でもエラーにはならない。
export async function revokeDevice(id: string): Promise<void> {
  return invoke("revoke_device", { id });
}
