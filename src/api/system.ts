import { invoke } from "@tauri-apps/api/core";

export interface UpdateInfo {
  available: boolean;
  currentVersion: string;
  latestVersion: string;
  releaseUrl: string;
  releaseNotes: string;
  publishedAt: string | null;
  /** この OS 向けの直接ダウンロード URL（無ければ null）。Windows は exe 差し替え用の zip、
   *  macOS は `.app.zip`、Linux (AppImage) は `.AppImage`。 */
  downloadUrl: string | null;
  /** ポータブル運用（exe の隣に portable.txt）か。 */
  portable: boolean;
  /** インストーラ無しでその場差し替え（再起動のみ）する更新か。 */
  selfReplace: boolean;
  /** `downloadUrl` の SHA-256（Release の digest）。macOS / Linux の差し替えはこれと一致したものだけ適用する。 */
  downloadSha256: string | null;
}

/** 「閉じるときに更新」の予約。 */
export interface PendingUpdate {
  url: string;
  version: string;
  /** `UpdateInfo.downloadSha256`。 */
  sha256?: string | null;
  /** 適用に失敗したときに開くリリースページ。 */
  releaseUrl?: string;
}

export async function checkForUpdate(): Promise<UpdateInfo> {
  return invoke("check_for_update");
}

/// 更新を取得して適用する。通常はその場差し替えして再起動（インストーラ不要）。
/// `sha256` は `UpdateInfo.downloadSha256`（macOS / Linux の差し替えでは必須）。
/// `[installer-required]` 版や zip が無い版ではインストーラを起動する。戻り値は保存先/差し替え先パス。
export async function downloadAndRunUpdate(
  url: string,
  sha256?: string | null,
): Promise<string> {
  return invoke("download_and_run_update", { url, sha256: sha256 ?? null });
}

/// アプリを完全に終了する (API サーバーを止めてから)。トレイ常駐でもプロセスを残さない。
export async function quitApp(): Promise<void> {
  return invoke("quit_app");
}

/** 設定「閉じたときにトレイに残す」(#324) の状態。 */
export interface CloseToTrayStatus {
  /** 保存されている設定 (既定オン)。 */
  enabled: boolean;
  /** トレイアイコンが出ているか。出ていなければ、閉じると終了する。 */
  trayActive: boolean;
  /** サーバーとして動作中 (`crateforge --server`)。設定に関係なく閉じてもトレイに残る。 */
  serverRole: boolean;
}

export async function getCloseToTray(): Promise<CloseToTrayStatus> {
  return invoke("get_close_to_tray");
}

/** 設定を保存してすぐ反映する (トレイアイコンを出す / 消す)。 */
export async function setCloseToTray(enabled: boolean): Promise<CloseToTrayStatus> {
  return invoke("set_close_to_tray", { enabled });
}
