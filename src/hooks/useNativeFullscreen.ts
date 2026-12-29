import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { subscribeDisposable } from "../lib/tauriEvents";

/**
 * OS のフルスクリーン (macOS の緑のボタン) か。`enabled` でないウィンドウでは何もせず false。
 *
 * 専用のイベントは無いので、サイズ変更のたびに取り直す。tao は入るアニメーションの前に状態を立て、
 * 出たあとに状態を下ろしてから Resized をもう一度送るので、最後の問い合わせは必ず正しい値になる。
 */
export function useNativeFullscreen(enabled: boolean): boolean {
  const [fullscreen, setFullscreen] = useState(false);

  useEffect(() => {
    if (!enabled) return;
    let alive = true;
    let asked = 0;
    let applied = 0;
    const check = () => {
      const n = ++asked;
      getCurrentWindow()
        .isFullscreen()
        .then((v) => {
          // 応答が前後しても、古い問い合わせの値で上書きしない。
          if (!alive || n < applied) return;
          applied = n;
          setFullscreen(v);
        })
        .catch(() => {});
    };
    // window-state がフルスクリーンのまま復元することがあるので、起動時にも見る。
    check();
    const unsubscribe = subscribeDisposable(getCurrentWindow().onResized(check));
    return () => {
      alive = false;
      unsubscribe();
    };
  }, [enabled]);

  return fullscreen;
}
