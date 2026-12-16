/**
 * 設定「閉じたときにトレイに残す」(#324) の表示。バックエンドの状態から、トグルの値・
 * 押せるか・説明文を決める純関数。
 */
export interface CloseToTrayView {
  /** トグルの表示 (オン = 閉じてもトレイに残る)。 */
  on: boolean;
  /** トグルを押せないか (サーバーとして動作中は常に残るので変えられない)。 */
  disabled: boolean;
  /** 行の下に出す補足 (トレイアイコンを作れなかったときなど)。無ければ null。 */
  note: string | null;
}

/** InfoTip (ⓘ) の説明文。 */
export const CLOSE_TO_TRAY_INFO =
  "ウィンドウを閉じても終了せず、トレイ（macOS はメニューバー）に残ります。再生・API サーバーはそのまま動き、トレイのアイコンかアプリをもう一度開くとウィンドウが戻ります。終了はトレイのメニューの「終了」から。オフにすると、閉じたら終了します。";

export function closeToTrayView(
  status: { enabled: boolean; trayActive: boolean; serverRole: boolean } | null,
): CloseToTrayView {
  if (!status) return { on: true, disabled: true, note: null };
  if (status.serverRole) {
    return {
      on: true,
      disabled: true,
      note: "サーバーとして動作中（crateforge --server）は、設定に関係なく閉じてもトレイに残ります。",
    };
  }
  if (status.enabled && !status.trayActive) {
    return {
      on: true,
      disabled: false,
      note: "トレイアイコンを出せないため、閉じると終了します（Linux では AppIndicator のライブラリが必要です）。",
    };
  }
  return { on: status.enabled, disabled: false, note: null };
}
