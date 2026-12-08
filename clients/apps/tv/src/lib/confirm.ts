// サーバー切替・追加の前の確認（#92）。別サーバーに切り替わると core が再生キューを消すので、
// キューがあるときだけ確かめる（mobile の features/servers/confirm.ts と同じ）。

import { Alert } from "react-native";

import { usePlayer } from "@crateforge/core";

/** 切り替えるとキューが消えるか。 */
export function hasQueueToLose(): boolean {
  return usePlayer.getState().queue.length > 0;
}

/** キューがあれば「切り替えますか？」を出し、続けてよいかを返す（キューが無ければ即 true）。 */
export function confirmQueueLoss(title = "サーバーを切り替えますか？"): Promise<boolean> {
  if (!hasQueueToLose()) return Promise.resolve(true);
  return new Promise((resolve) => {
    Alert.alert(
      title,
      "再生中のキューは消えます",
      [
        { text: "キャンセル", style: "cancel", onPress: () => resolve(false) },
        { text: "切り替える", onPress: () => resolve(true) },
      ],
      { cancelable: true, onDismiss: () => resolve(false) },
    );
  });
}
