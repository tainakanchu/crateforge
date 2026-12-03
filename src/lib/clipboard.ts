// テキストをクリップボードへ書く。Tauri ではクリップボードプラグイン (IPC 経由なのでユーザー操作の
// 直後でなくても書ける。曲を取得してから書くため)、ブラウザ (開発表示) では navigator.clipboard。
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { isTauri } from "./env.ts";

export async function writeClipboardText(text: string): Promise<void> {
  if (isTauri) {
    await writeText(text);
    return;
  }
  await navigator.clipboard.writeText(text);
}
