import { useEffect, useRef } from "react";
import type { Dispatch, SetStateAction } from "react";
import { Icon } from "./Icon";
import { useFocusTrap } from "../hooks/useFocusTrap";
import {
  activatePalette,
  paletteEntries,
  paletteKeyIntent,
  paletteReducer,
} from "../lib/commandPalette";
import type { PaletteState } from "../lib/commandPalette";
import type { CommandContext } from "../commands/actions";

interface CommandPaletteProps {
  state: PaletteState;
  setState: Dispatch<SetStateAction<PaletteState>>;
  /** いまの画面の状態と操作 (開いている間、描画のたびに取り直す)。 */
  getContext: () => CommandContext;
  /** 実行する処理。パレットが閉じてから呼ぶ (呼び出し側の責務)。 */
  onRun: (run: (ctx: CommandContext) => unknown) => void;
}

/**
 * コマンドパレット (Ctrl/Cmd+K, #130)。状態遷移・候補・キー操作は lib/commandPalette.ts。
 * 開いている間だけ描画する。閉じたら開く前にフォーカスがあった要素へ戻す。
 */
export function CommandPalette({ state, setState, getContext, onRun }: CommandPaletteProps) {
  const dialogRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const trapTab = useFocusTrap(dialogRef);

  // 開いたら入力欄へ、閉じたら元の要素へフォーカスを戻す。
  // (autoFocus だと開く前の要素を覚える前に移ってしまうので、ここで順に行う)
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    inputRef.current?.focus();
    return () => {
      if (previous && previous.isConnected) previous.focus();
    };
  }, []);

  const entries = paletteEntries(state, getContext());
  const index = entries.length === 0 ? 0 : Math.min(state.index, entries.length - 1);
  const top = state.stack[state.stack.length - 1];

  useEffect(() => {
    listRef.current?.querySelector('[data-active="true"]')?.scrollIntoView({ block: "nearest" });
  }, [index, state.stack.length]);

  const activate = (at: number) => {
    const r = activatePalette({ ...state, index: at }, entries);
    setState(r.state);
    if (r.run) onRun(r.run);
  };

  const onKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    const intent = paletteKeyIntent(
      {
        key: e.key,
        ctrlKey: e.ctrlKey,
        metaKey: e.metaKey,
        altKey: e.altKey,
        shiftKey: e.shiftKey,
        isComposing: e.nativeEvent.isComposing,
      },
      state,
      entries.length,
    );
    if (!intent) {
      trapTab(e);
      return;
    }
    e.preventDefault();
    // 一覧・プレイヤーのショートカット (window の keydown) へ渡さない。
    e.stopPropagation();
    if (intent.type === "activate") activate(index);
    else if (intent.type === "move") setState((s) => paletteReducer({ ...s, index }, intent));
    else setState((s) => paletteReducer(s, intent));
  };

  const placeholder = top ? `${top.title.replace(/…$/, "")}: 絞り込み…` : "コマンドを検索…";

  return (
    <div
      className="modal-overlay cmdk-overlay"
      onMouseDown={() => setState((s) => paletteReducer(s, { type: "close" }))}
    >
      <div
        ref={dialogRef}
        className="modal cmdk"
        role="dialog"
        aria-modal="true"
        aria-label="コマンドパレット"
        tabIndex={-1}
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="cmdk-head">
          {top ? (
            <button
              type="button"
              className="cmdk-crumb"
              title="戻る (Backspace / Esc)"
              onClick={() => {
                setState((s) => paletteReducer(s, { type: "back" }));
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
              setState((s) => paletteReducer(s, { type: "setQuery", query }));
            }}
            onKeyDown={onKeyDown}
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
                onMouseMove={() => {
                  if (!active) setState((s) => paletteReducer(s, { type: "setIndex", index: i }));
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
