import { useEffect, useMemo, useReducer, useRef } from "react";
import { useShallow } from "zustand/react/shallow";
import { Icon } from "./Icon";
import { useFocusTrap } from "../hooks/useFocusTrap";
import {
  PALETTE_CLOSED,
  activatePalette,
  paletteEntries,
  paletteKeyIntent,
  paletteReducer,
} from "../lib/commandPalette";
import type { PaletteAction, PaletteState } from "../lib/commandPalette";
import type { CommandContext } from "../commands/actions";
import { useStore } from "../store/useStore";
import { closePalette, usePaletteStore } from "../store/paletteStore";

interface CommandPaletteProps {
  /** いまの画面の状態と操作 (ストアから都度読む)。 */
  getContext: () => CommandContext;
  /** 実行する処理。パレットが閉じてから呼ぶ (呼び出し側の責務)。 */
  onRun: (run: (ctx: CommandContext) => unknown) => void;
}

/**
 * コマンドパレット (Ctrl/Cmd+K, #130)。開閉は store/paletteStore.ts、状態遷移・候補・キー操作は
 * lib/commandPalette.ts。開いている間だけ中身を描画する。
 * クエリ・選択位置はこのコンポーネントの中に持つ (App が持つと 1 打鍵ごとに画面全体が描き直される)。
 */
export function CommandPalette(props: CommandPaletteProps) {
  const open = usePaletteStore((s) => s.open);
  return open ? <CommandPaletteDialog {...props} /> : null;
}

const OPEN_STATE: PaletteState = { ...PALETTE_CLOSED, open: true };

function CommandPaletteDialog({ getContext, onRun }: CommandPaletteProps) {
  const [state, dispatch] = useReducer(
    (s: PaletteState, a: PaletteAction | { type: "replace"; state: PaletteState }) =>
      a.type === "replace" ? a.state : paletteReducer(s, a),
    OPEN_STATE,
  );
  const dialogRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  // IME の変換中 (compositionstart〜compositionend)。isComposing を立てない WebView 向け。
  const composingRef = useRef(false);
  // 最後に見たポインタの位置。キー操作で一覧がスクロールすると、止まったままのカーソルの下の行に
  // mousemove が届く (WebKit / Chromium)。位置が変わっていない mousemove では選択を動かさない。
  const lastPointerRef = useRef<{ x: number; y: number } | null>(null);
  const trapTab = useFocusTrap(dialogRef);

  // 候補の有効・無効と二段階の候補は、ストアのこれらの値から作る (getContext が読む値)。
  // 購読しておかないと、開いている間にプレイリストが増えた (ローカル API など) ときに古いまま残る。
  const deps = useStore(
    useShallow((s) => ({
      selectedTrackIds: s.selectedTrackIds,
      viewMode: s.viewMode,
      displayMode: s.displayMode,
      selectedPlaylistId: s.selectedPlaylistId,
      playlists: s.playlists,
      recentPlaylistIds: s.recentPlaylistIds,
      rightRailVisible: s.rightRailVisible,
      crateCount: s.crate.length,
      currentTrackId: s.playback.currentTrackId,
      isPlaying: s.playback.isPlaying,
    })),
  );

  // reducer が閉じた (最初の段で Esc など) ら、開閉のストアも閉じる。
  useEffect(() => {
    if (!state.open) closePalette();
  }, [state.open]);

  // 開いたら入力欄へ、閉じたら元の要素へフォーカスを戻す。
  // (autoFocus だと開く前の要素を覚える前に移ってしまうので、ここで順に行う)
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    inputRef.current?.focus();
    return () => {
      if (previous && previous.isConnected) previous.focus();
    };
  }, []);

  const entries = useMemo(
    () => paletteEntries(state, getContext()),
    // deps はストアの値の変化で候補を作り直すためのもの (中身は getContext が読む)。
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [state.query, state.stack, getContext, deps],
  );
  const index = entries.length === 0 ? 0 : Math.min(state.index, entries.length - 1);
  const top = state.stack[state.stack.length - 1];

  useEffect(() => {
    listRef.current?.querySelector('[data-active="true"]')?.scrollIntoView?.({ block: "nearest" });
  }, [index, state.stack.length]);

  const activate = (at: number) => {
    const r = activatePalette({ ...state, index: at }, entries);
    dispatch({ type: "replace", state: r.state });
    if (r.run) {
      closePalette();
      onRun(r.run);
    }
  };

  // キーはダイアログで受ける (入力欄から上がってきたものも、何かの拍子にダイアログ自体に
  // フォーカスがあるときも同じに扱う)。
  const onKeyDown = (e: React.KeyboardEvent<HTMLElement>) => {
    // 入力欄以外のボタン (「戻る」のパンくず) の Enter / Space はボタンの既定動作 (クリック) に任せる。
    // ここで受けると、戻らずに選択中の候補を実行してしまう。
    const target = e.target as HTMLElement;
    if (target !== inputRef.current && target.tagName === "BUTTON" && (e.key === "Enter" || e.key === " ")) {
      e.stopPropagation();
      return;
    }
    const intent = paletteKeyIntent(
      {
        key: e.key,
        ctrlKey: e.ctrlKey,
        metaKey: e.metaKey,
        altKey: e.altKey,
        shiftKey: e.shiftKey,
        isComposing: e.nativeEvent.isComposing || composingRef.current,
        keyCode: e.nativeEvent.keyCode,
      },
      state,
      entries.length,
    );
    if (!intent) {
      trapTab(e);
      // 入力欄の外 (ダイアログ自体など) で文字を打ったら、入力欄へ戻す。
      if (e.target !== inputRef.current && e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) {
        inputRef.current?.focus();
      }
      // 一覧・プレイヤーのショートカット (window の keydown) へ渡さない (Tab と Ctrl/Cmd+K は除く)。
      if (e.key !== "Tab" && !(e.ctrlKey || e.metaKey)) e.stopPropagation();
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    if (intent.type === "activate") activate(index);
    else if (intent.type === "move") dispatch({ type: "replace", state: paletteReducer({ ...state, index }, intent) });
    else dispatch(intent);
  };

  const placeholder = top ? `${top.title.replace(/…$/, "")}: 絞り込み…` : "コマンドを検索…";

  return (
    <div
      className="modal-overlay cmdk-overlay"
      onMouseDown={() => closePalette()}
    >
      <div
        ref={dialogRef}
        className="modal cmdk"
        role="dialog"
        aria-modal="true"
        aria-label="コマンドパレット"
        tabIndex={-1}
        onKeyDown={onKeyDown}
        onMouseDown={(e) => {
          e.stopPropagation();
          // 入力欄以外 (見出しの余白・虫眼鏡・候補・「該当なし」など) を押してもフォーカスを入力欄に残す。
          // ダイアログ自体にフォーカスが移ると、Esc・↑↓・文字入力が入力欄に届かなくなる。
          if (e.target !== inputRef.current) e.preventDefault();
        }}
      >
        <div className="cmdk-head">
          {top ? (
            <button
              type="button"
              className="cmdk-crumb"
              title="戻る (Backspace / Esc)"
              onClick={() => {
                dispatch({ type: "back" });
                inputRef.current?.focus();
              }}
            >
              <Icon name="chevronR" size={12} className="cmdk-crumb-back" />
              {top.title}
            </button>
          ) : (
            <Icon name="search" size={15} />
          )}
          <input
            ref={inputRef}
            className="cmdk-input"
            type="text"
            role="combobox"
            aria-expanded="true"
            aria-controls="cmdk-list"
            aria-activedescendant={entries[index] ? `cmdk-${entries[index].key}` : undefined}
            placeholder={placeholder}
            value={state.query}
            spellCheck={false}
            onChange={(e) => {
              const query = e.target.value;
              dispatch({ type: "setQuery", query });
            }}
            onCompositionStart={() => {
              composingRef.current = true;
            }}
            onCompositionEnd={() => {
              composingRef.current = false;
            }}
          />
        </div>
        <ul className="cmdk-list" id="cmdk-list" role="listbox" ref={listRef}>
          {entries.length === 0 && <li className="cmdk-empty">該当なし</li>}
          {entries.map((en, i) => {
            const active = i === index;
            const disabled = !!en.disabledReason;
            return (
              <li
                key={en.key}
                id={`cmdk-${en.key}`}
                role="option"
                aria-selected={active}
                aria-disabled={disabled || undefined}
                data-active={active ? "true" : undefined}
                className={
                  "cmdk-item" +
                  (active ? " active" : "") +
                  (disabled ? " disabled" : "") +
                  (en.destructive ? " danger" : "")
                }
                title={en.disabledReason ?? undefined}
                onMouseMove={(e) => {
                  const last = lastPointerRef.current;
                  lastPointerRef.current = { x: e.clientX, y: e.clientY };
                  // 開いてから最初の mousemove と、位置の変わらない mousemove (スクロールで行が
                  // カーソルの下へ来ただけ) では選択を動かさない。
                  if (!last || (last.x === e.clientX && last.y === e.clientY)) return;
                  if (!active) dispatch({ type: "setIndex", index: i });
                }}
                onClick={() => {
                  activate(i);
                  inputRef.current?.focus();
                }}
              >
                {en.icon && <Icon name={en.icon} size={14} />}
                <span className="cmdk-label">{en.label}</span>
                {en.hint && <span className="cmdk-hint">{en.hint}</span>}
                {en.keys.length > 0 && (
                  <span className="cmdk-keys">
                    {en.keys.map((combo, ci) => (
                      <span key={ci} className="shortcut-keys">
                        {combo.map((k, ki) => (
                          <kbd key={ki}>{k}</kbd>
                        ))}
                      </span>
                    ))}
                  </span>
                )}
                {en.hasChoices && <Icon name="chevronR" size={13} className="cmdk-caret" />}
              </li>
            );
          })}
        </ul>
      </div>
    </div>
  );
}
