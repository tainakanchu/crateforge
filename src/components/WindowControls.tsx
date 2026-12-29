import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useTauriEvent } from "../hooks/useTauriEvent";
import { dragRegion } from "../lib/windowChrome";

/**
 * Windows 版の自前タイトルバーの右端: 最小化 / 最大化・元に戻す / 閉じる (Windows 11 風)。
 * App が Windows のときだけ描画する。ウィンドウ右上に固定し、後ろの帯
 * (`.cb-wincaption`) はドラッグ領域にする (右ペインの上の部分)。
 *
 * 閉じるは `getCurrentWindow().close()`。OS の × と同じく `CloseRequested` を通るので、
 * App の「閉じるときに更新 / 自動エクスポート」と Rust 側の「トレイに残す」・サーバー役の判定がそのまま効く。
 */
export function WindowControls() {
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    let alive = true;
    getCurrentWindow()
      .isMaximized()
      .then((m) => {
        if (alive) setMaximized(m);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  // 最大化の状態は、ボタン以外 (ドラッグ領域のダブルクリック・Win+↑・スナップ) でも変わるので
  // サイズ変更のたびに取り直す。
  useTauriEvent(
    () =>
      getCurrentWindow().onResized(() => {
        getCurrentWindow()
          .isMaximized()
          .then(setMaximized)
          .catch(() => {});
      }),
    [],
  );

  const maxLabel = maximized ? "元に戻す (縮小)" : "最大化";

  return (
    <div className="cb-winctl" role="group" aria-label="ウィンドウ操作">
      <button
        type="button"
        className="cb-winbtn"
        aria-label="最小化"
        title="最小化"
        onClick={() => void getCurrentWindow().minimize()}
      >
        <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden>
          <path d="M0 5.5h10" stroke="currentColor" strokeWidth="1" />
        </svg>
      </button>
      <button
        type="button"
        className="cb-winbtn"
        aria-label={maxLabel}
        title={maxLabel}
        onClick={() => void getCurrentWindow().toggleMaximize()}
      >
        {maximized ? (
          <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden>
            <path
              d="M2.5 2.5V0.5h7v7h-2M0.5 2.5h7v7h-7z"
              fill="none"
              stroke="currentColor"
              strokeWidth="1"
            />
          </svg>
        ) : (
          <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden>
            <rect x="0.5" y="0.5" width="9" height="9" fill="none" stroke="currentColor" strokeWidth="1" />
          </svg>
        )}
      </button>
      <button
        type="button"
        className="cb-winbtn cb-winbtn-close"
        aria-label="閉じる"
        title="閉じる"
        onClick={() => void getCurrentWindow().close()}
      >
        <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden>
          <path d="M0.5 0.5l9 9M9.5 0.5l-9 9" stroke="currentColor" strokeWidth="1" />
        </svg>
      </button>
    </div>
  );
}

/**
 * 右ペインの上のドラッグ領域。Windows はツールバーと同じ高さの帯 (ウィンドウボタンの後ろ)、
 * macOS は右ペインの上端の余白に重ねる透明な帯 (高さは CSS)。
 */
export function WindowCaptionStrip() {
  return <div className="cb-wincaption" {...dragRegion()} aria-hidden />;
}
