import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

// macOS のメニューバー (src-tauri/src/app_menu)。ほかの OS にはイベントもコマンドも無い。

/** メニューバーで画面の操作が選ばれたときに、コマンドの id で発火する。 */
export async function onMenuCommand(cb: (command: string) => void): Promise<UnlistenFn> {
  return listen<string>("menu-command", (e) => cb(e.payload));
}

/**
 * 購読を始めたことを知らせ、それより前に選ばれていたコマンドを受け取る (無ければ null)。
 * ウィンドウが無いときにメニューから選ぶと、ウィンドウを開いてからここで渡される。
 */
export async function takePendingMenuCommand(): Promise<string | null> {
  return invoke("take_pending_menu_command");
}
