import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { isImeKeyEvent, shouldCommitOnBlur } from "../lib/inlineEdit";

/** 確定のしかた。next / prev は Tab / Shift+Tab (保存して隣の列へ)。 */
export type InlineSubmitHow = "enter" | "next" | "prev" | "blur";

interface InlineEditInputProps {
  initial: string;
  /** 数値の列 (右寄せ・数字キーボード)。 */
  numeric?: boolean;
  ariaLabel: string;
  /**
   * 確定。true を返したら成功で、呼び出し側が編集を閉じるか、別のセルの欄に作り直す (Tab で同じセルに
   * 留まるときも key を変えて作り直す)。false なら入力欄に留まる (保存の失敗・不正な値)。
   */
  onSubmit: (value: string, how: InlineSubmitHow) => Promise<boolean> | boolean;
  onCancel: () => void;
}

/**
 * 曲の一覧のセルのインライン編集欄 (F2 / 右クリック「曲名を編集」)。
 *
 * - 開いたら全選択でフォーカスする。Enter で保存して閉じる、Esc で取り消す、Tab / Shift+Tab で保存して隣の列へ、
 *   フォーカスが外れたら (別の行のクリックなど) 保存して閉じる (変わっていない・空の曲名なら保存しない)。
 *   ウィンドウが非アクティブになっただけのとき (別のアプリへ切り替えた) は保存も閉じもしない。
 * - キーは一覧・アプリのショートカットへ渡さない。クリック・ダブルクリック・ドラッグも行へ渡さない
 *   (行の選択・再生・ドラッグに化けないように)。
 */
export function InlineEditInput({ initial, numeric, ariaLabel, onSubmit, onCancel }: InlineEditInputProps) {
  const ref = useRef<HTMLInputElement>(null);
  // 確定・取り消しを始めたら、そのあとの blur (アンマウント・フォーカス移動) を確定として扱わない。
  const settledRef = useRef(false);
  const mountedRef = useRef(true);
  const [busy, setBusy] = useState(false);

  useLayoutEffect(() => {
    ref.current?.focus({ preventScroll: true });
    ref.current?.select();
  }, []);
  useEffect(
    () => () => {
      mountedRef.current = false;
    },
    [],
  );

  const submit = async (how: InlineSubmitHow) => {
    if (busy || settledRef.current) return;
    settledRef.current = true;
    const value = ref.current?.value ?? "";
    setBusy(true);
    let ok = false;
    try {
      ok = await onSubmit(value, how);
    } finally {
      // 成功したら呼び出し側が閉じる / 別のセル (同じセルでも作り直す) へ移すので、この欄はもう使わない。
      // 失敗・不正な値のときだけ、このセルで編集を続けられるよう戻す。
      if (!ok && mountedRef.current) {
        settledRef.current = false;
        setBusy(false);
        requestAnimationFrame(() => ref.current?.focus({ preventScroll: true }));
      }
    }
  };

  const stop = (e: React.SyntheticEvent) => e.stopPropagation();

  return (
    <input
      ref={ref}
      className={"cb-inline-edit" + (numeric ? " num" : "")}
      aria-label={ariaLabel}
      defaultValue={initial}
      readOnly={busy}
      inputMode={numeric ? "numeric" : undefined}
      spellCheck={false}
      onKeyDown={(e) => {
        e.stopPropagation();
        if (isImeKeyEvent(e.nativeEvent)) return; // IME 変換中の Enter / Esc は変換に使う
        if (e.key === "Enter") {
          e.preventDefault();
          void submit("enter");
        } else if (e.key === "Escape") {
          e.preventDefault();
          if (busy) return;
          settledRef.current = true;
          onCancel();
        } else if (e.key === "Tab") {
          e.preventDefault();
          void submit(e.shiftKey ? "prev" : "next");
        }
      }}
      onBlur={() => {
        if (settledRef.current || busy) return;
        // ウィンドウが非アクティブになっただけなら確定しない (戻ってきたら続きを打てる)。
        if (!shouldCommitOnBlur(document.hasFocus())) return;
        void submit("blur");
      }}
      onMouseDown={stop}
      onClick={stop}
      onDoubleClick={stop}
      onContextMenu={stop}
      onDragStart={(e) => {
        e.stopPropagation();
        e.preventDefault();
      }}
    />
  );
}
