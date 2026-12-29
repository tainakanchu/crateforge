import { useEffect, useRef } from "react";
import { onMenuCommand, takePendingMenuCommand } from "../api/appMenu";
import { IS_MAC } from "../commands/registry";
import { isTauri } from "../lib/env";
import { subscribeDisposable } from "../lib/tauriEvents";

/** macOS のメニューバーで選ばれたコマンドを受け取る。ほかの OS とブラウザ表示では何もしない。 */
export function useAppMenu(onCommand: (command: string) => void): void {
  const handler = useRef(onCommand);
  handler.current = onCommand;

  useEffect(() => {
    if (!isTauri || !IS_MAC) return;
    const subscription = onMenuCommand((id) => handler.current(id));
    const unsubscribe = subscribeDisposable(subscription);
    // 先に購読してから、準備の前に選ばれていた分を取り出す (取りこぼしも二重の実行も起きない)。
    subscription
      .then(() => takePendingMenuCommand())
      .then((id) => {
        if (id) handler.current(id);
      })
      .catch((err) => console.error("Failed to take the pending menu command:", err));
    return unsubscribe;
  }, []);
}
