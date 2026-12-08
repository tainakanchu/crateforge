import { openAssistWindow } from "../api/nowPlaying";
import { useStore } from "../store/useStore";

/** DJ アシスト (ミニ画面) を開く。失敗はトーストで知らせる (ツールバーとコマンドパレットの共通処理)。 */
export function openAssist(): void {
  openAssistWindow().catch((e) =>
    useStore.getState().pushToast("error", `DJ アシストを開けません: ${e}`),
  );
}
