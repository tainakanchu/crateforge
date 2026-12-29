import { commandEnabled, COMMAND_SPECS, type CommandContext } from "../commands/actions.ts";
import { command, COMMAND_IDS, type CommandId } from "../commands/registry.ts";

// macOS のメニューバーから届いたコマンドの扱い (React / Tauri を読まない)。
// 項目の一覧は src-tauri/src/app_menu/logic.rs。実行するのはパレット・ショートカットと同じコマンド。

export interface AppMenuEnv {
  /** パレット以外のダイアログが開いているか。 */
  dialogOpen: boolean;
  context: CommandContext;
}

export type AppMenuPlan =
  | { kind: "run"; id: CommandId }
  | { kind: "notify"; message: string }
  | { kind: "ignore" };

/**
 * メニューで選ばれたコマンドをどうするか。
 * - 「右ペインを表示 / 隠す」は 1 つの項目なので、出ていれば隠すコマンドに読み替える。
 * - ダイアログが開いているあいだは実行しない (パレットと同じ。ダイアログの上に別のダイアログを
 *   重ねると、フォーカスと Esc の順序が崩れる)。再生の操作だけは画面を変えないので実行する。
 * - 使えないときは、選んだのに何も起きないように見えないよう理由を出す。
 */
export function planMenuCommand(raw: string, env: AppMenuEnv): AppMenuPlan {
  if (!(COMMAND_IDS as string[]).includes(raw)) return { kind: "ignore" };
  let id = raw as CommandId;
  if (id === "toggleRightPane" && env.context.rightRailVisible) id = "hideRightPane";
  if (!COMMAND_SPECS[id]?.run) return { kind: "ignore" };
  const meta = command(id);
  if (env.dialogOpen && meta.group !== "playback") {
    return { kind: "notify", message: `${meta.label}: ダイアログを閉じてから選んでください` };
  }
  const enabled = commandEnabled(id, env.context);
  if (enabled !== true) return { kind: "notify", message: `${meta.label}: ${enabled}` };
  return { kind: "run", id };
}

/** Cmd と一緒に押すと、メニューバーの項目が動くキー (app_menu/logic.rs の accelerator と揃える)。 */
const APP_MENU_KEYS = new Set([",", "f", "l", "1", "2", "3", "4"]);

/**
 * メニューバーのコマンドのキーか。WebView が `preventDefault` しなかったキーは、macOS がメニューの
 * 項目として動かす。アプリ側でわざと無視するとき (パレットを開いているあいだ) も止める必要がある。
 */
export function isAppMenuKey(e: {
  key: string;
  metaKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
}): boolean {
  return e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey && APP_MENU_KEYS.has(e.key.toLowerCase());
}
