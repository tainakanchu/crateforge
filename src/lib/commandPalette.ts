// コマンドパレット (Ctrl/Cmd+K) の状態遷移と候補の組み立て (#130)。
//
// - 状態 (開閉・クエリ・選択位置・段階のスタック) は純粋な reducer で持つ。
// - キー → 操作の対応 (paletteKeyIntent) と、選んだ項目の実行 (activatePalette) も純粋な関数にして、
//   キーボードだけで「開く → 絞り込む → 選ぶ → 実行 → 閉じる」をテストできるようにする。
// - 候補は commands/registry (ラベル・キー表記) と commands/actions (有効か・実行) から作る。
//   ショートカット表記は registry の commandKeyCombos (ShortcutHelp と同じ源)。

import {
  COMMAND_GROUP_LABEL,
  COMMAND_IDS,
  command,
  commandKeyCombos,
} from "../commands/registry.ts";
import type { CommandGroup, CommandId } from "../commands/registry.ts";
import { COMMAND_SPECS, commandEnabled } from "../commands/actions.ts";
import type { CommandContext, CommandSpec } from "../commands/actions.ts";
import { fuzzyScoreAny } from "./fuzzy.ts";
import { isImeKeyEvent } from "./inlineEdit.ts";

// ---- 状態 ----

/** 二段階のコマンドで次の候補リストへ進んだ段。戻るときに元のクエリと選択位置へ戻す。 */
export interface PaletteLevel {
  commandId: CommandId;
  /** 段の見出し (コマンドのラベル)。 */
  title: string;
  parentQuery: string;
  parentIndex: number;
}

export interface PaletteState {
  open: boolean;
  query: string;
  /** 候補リスト (絞り込み後) の選択位置。 */
  index: number;
  stack: PaletteLevel[];
}

export const PALETTE_CLOSED: PaletteState = { open: false, query: "", index: 0, stack: [] };

export type PaletteAction =
  | { type: "open" }
  | { type: "close" }
  | { type: "toggle" }
  | { type: "setQuery"; query: string }
  /** 選択を delta 動かす (count は候補の数。端で折り返す)。 */
  | { type: "move"; delta: number; count: number }
  | { type: "setIndex"; index: number }
  /** 二段階のコマンドの次の候補へ進む。 */
  | { type: "push"; commandId: CommandId; title: string }
  /** 1 段戻る。最初の段なら閉じる。 */
  | { type: "back" };

export function paletteReducer(state: PaletteState, action: PaletteAction): PaletteState {
  switch (action.type) {
    case "open":
      return { ...PALETTE_CLOSED, open: true };
    case "close":
      return PALETTE_CLOSED;
    case "toggle":
      return state.open ? PALETTE_CLOSED : { ...PALETTE_CLOSED, open: true };
    case "setQuery":
      // 絞り込みが変わったら先頭の候補を選ぶ。
      return { ...state, query: action.query, index: 0 };
    case "move": {
      if (action.count <= 0) return { ...state, index: 0 };
      const n = action.count;
      return { ...state, index: (((state.index + action.delta) % n) + n) % n };
    }
    case "setIndex":
      return { ...state, index: Math.max(0, action.index) };
    case "push":
      return {
        ...state,
        query: "",
        index: 0,
        stack: [
          ...state.stack,
          {
            commandId: action.commandId,
            title: action.title,
            parentQuery: state.query,
            parentIndex: state.index,
          },
        ],
      };
    case "back": {
      if (state.stack.length === 0) return PALETTE_CLOSED;
      const top = state.stack[state.stack.length - 1];
      return {
        ...state,
        query: top.parentQuery,
        index: top.parentIndex,
        stack: state.stack.slice(0, -1),
      };
    }
  }
}

// ---- 候補 ----

export interface PaletteEntry {
  key: string;
  label: string;
  icon?: string;
  /** ショートカットのキー列 (表示用。registry の commandKeyCombos)。 */
  keys: string[][];
  keywords: string[];
  group?: CommandGroup;
  /** 右に添える補足 (「最近」など)。 */
  hint?: string;
  /** 使えない理由 (使えるなら null)。使えない候補はグレーアウトして下位に出す。 */
  disabledReason: string | null;
  /** 選ぶと次の候補リストへ進む (二段階)。 */
  commandId?: CommandId;
  hasChoices: boolean;
  destructive: boolean;
  run: ((ctx: CommandContext) => unknown) | null;
}

const GROUP_ORDER: CommandGroup[] = ["track", "navigation", "playback", "set", "library", "app"];

/** パレットに出すコマンド (actions に実行があり、パレット非表示でないもの)。 */
export function paletteCommandIds(specs: Partial<Record<CommandId, CommandSpec>> = COMMAND_SPECS): CommandId[] {
  return COMMAND_IDS.filter((id) => {
    const spec = specs[id];
    return !!spec && (!!spec.run || !!spec.choices) && !command(id).hiddenInPalette;
  });
}

/** 最初の段の候補 (コマンド一覧)。グループ順 → 定義順。 */
export function rootEntries(ctx: CommandContext): PaletteEntry[] {
  const out: PaletteEntry[] = [];
  for (const group of GROUP_ORDER) {
    for (const id of paletteCommandIds()) {
      const meta = command(id);
      if (meta.group !== group) continue;
      const spec = COMMAND_SPECS[id]!;
      const enabled = commandEnabled(id, ctx);
      out.push({
        key: id,
        label: meta.label,
        icon: meta.icon,
        keys: commandKeyCombos(id),
        keywords: [...(meta.keywords ?? []), COMMAND_GROUP_LABEL[group]],
        group,
        disabledReason: enabled === true ? null : enabled,
        commandId: id,
        hasChoices: !!spec.choices,
        destructive: !!spec.destructive,
        run: spec.choices ? null : (spec.run ?? null),
      });
    }
  }
  return out;
}

/** 二段階のコマンドの次の候補。 */
export function choiceEntries(id: CommandId, ctx: CommandContext): PaletteEntry[] {
  const spec = COMMAND_SPECS[id];
  if (!spec?.choices) return [];
  return spec.choices(ctx).map((c) => ({
    key: c.key,
    label: c.label,
    icon: c.icon,
    keys: [],
    keywords: c.keywords ?? [],
    hint: c.hint,
    disabledReason: null,
    hasChoices: false,
    destructive: false,
    run: c.run,
  }));
}

/**
 * クエリで絞り込んで並べる。使える候補が先、その中はスコアの高い順 (同点は元の順)。
 * 使えない候補は後ろへ (表示はするが実行しない)。
 */
export function rankEntries(entries: readonly PaletteEntry[], query: string): PaletteEntry[] {
  const scored: { e: PaletteEntry; score: number; i: number }[] = [];
  entries.forEach((e, i) => {
    const score = fuzzyScoreAny(query, e.label, e.keywords);
    if (score !== null) scored.push({ e, score, i });
  });
  scored.sort((a, b) => {
    const da = a.e.disabledReason ? 1 : 0;
    const db = b.e.disabledReason ? 1 : 0;
    if (da !== db) return da - db;
    if (b.score !== a.score) return b.score - a.score;
    return a.i - b.i;
  });
  return scored.map((s) => s.e);
}

/** いまの段・クエリで表示する候補。 */
export function paletteEntries(state: PaletteState, ctx: CommandContext): PaletteEntry[] {
  const top = state.stack[state.stack.length - 1];
  const entries = top ? choiceEntries(top.commandId, ctx) : rootEntries(ctx);
  return rankEntries(entries, state.query);
}

// ---- キー操作 ----

export interface PaletteKeyEvent {
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  /**
   * IME の変換中 (Enter は確定に使うので実行しない)。KeyboardEvent.isComposing に加えて、
   * 呼び出し側が compositionstart〜compositionend の間も true にして渡す。
   */
  isComposing?: boolean;
  /** WebKit (macOS) は変換を確定する Enter を isComposing = false・keyCode 229 で届けるので、これも見る。 */
  keyCode?: number;
}

export type PaletteIntent = PaletteAction | { type: "activate" };

/**
 * パレットの入力欄でのキーを操作に変える (対象外なら null で、入力欄の既定動作に任せる)。
 * - ↑ / ↓ (Ctrl+P / Ctrl+N も): 選択を移動 (端で折り返す)
 * - Enter: 選んだ候補を実行 / 次の段へ
 * - Esc: 1 段戻る (最初の段なら閉じる)
 * - Backspace: クエリが空なら 1 段戻る (最初の段では何もしない)
 * Ctrl/Cmd+K (開閉) は App のグローバルなハンドラが扱う (二重に切り替えないよう、ここでは扱わない)。
 */
export function paletteKeyIntent(
  e: PaletteKeyEvent,
  state: PaletteState,
  count: number,
): PaletteIntent | null {
  if (isImeKeyEvent(e)) return null;
  const ctrl = e.ctrlKey && !e.metaKey && !e.altKey;
  if (e.key === "ArrowDown" || (ctrl && e.key.toLowerCase() === "n")) {
    return { type: "move", delta: 1, count };
  }
  if (e.key === "ArrowUp" || (ctrl && e.key.toLowerCase() === "p")) {
    return { type: "move", delta: -1, count };
  }
  if (e.key === "Enter") return { type: "activate" };
  if (e.key === "Escape") return { type: "back" };
  if (e.key === "Backspace" && state.query === "" && state.stack.length > 0) return { type: "back" };
  return null;
}

/**
 * 選択中の候補を選んだときの次の状態と、実行する処理 (無ければ null)。
 * - 使えない候補: 何もしない
 * - 二段階のコマンド: 次の候補リストへ (パレットは開いたまま)
 * - それ以外: パレットを閉じて run を返す (呼び出し側はパレットが閉じてから run(ctx) する)
 */
export function activatePalette(
  state: PaletteState,
  entries: readonly PaletteEntry[],
): { state: PaletteState; run: ((ctx: CommandContext) => unknown) | null } {
  const entry = entries[state.index];
  if (!entry || entry.disabledReason) return { state, run: null };
  if (entry.hasChoices && entry.commandId) {
    return {
      state: paletteReducer(state, { type: "push", commandId: entry.commandId, title: entry.label }),
      run: null,
    };
  }
  if (!entry.run) return { state, run: null };
  return { state: paletteReducer(state, { type: "close" }), run: entry.run };
}

// ---- 開閉のキー ----

export interface PaletteToggleEvent {
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
}

/** Ctrl/Cmd+K (Shift / Alt なし) か。単独の K (次の曲 / Triage の上移動) とは修飾キーで区別する。 */
export function isPaletteToggleKey(e: PaletteToggleEvent): boolean {
  return (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "k";
}

/**
 * Ctrl/Cmd+K を押したときにパレットをどうするか。
 * - 開いているとき: 閉じる (トグル)
 * - ほかのモーダル (ダイアログ) が開いているとき: 開かない。ダイアログの上にパレットを重ねると、
 *   パレットから開いた別のダイアログがさらに重なり、フォーカストラップと Esc の順序が崩れるため。
 * - それ以外 (入力欄にフォーカスがあっても): 開く
 */
export function paletteToggleDecision(paletteOpen: boolean, otherModalOpen: boolean): "open" | "close" | "ignore" {
  if (paletteOpen) return "close";
  if (otherModalOpen) return "ignore";
  return "open";
}
