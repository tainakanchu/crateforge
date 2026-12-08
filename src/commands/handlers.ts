// 実処理がコンポーネントの中 (状態・進捗表示を持つ Toolbar など) にあるコマンドの受け口。
// 実処理を持つコンポーネントが register し、コマンドパレットなど別の場所からは invoke で呼ぶ
// (lib/importFlow.ts の registerImportHandler と同じ形。処理をパレット用に複製しないため)。
// React / Tauri を読まない。

import type { CommandId } from "./registry.ts";

type Handler = () => void;

const handlers = new Map<CommandId, Handler>();

/** id の実処理を登録する。戻り値で登録を解除する (同じ関数が登録されているときだけ外す)。 */
export function registerCommandHandler(id: CommandId, h: Handler): () => void {
  handlers.set(id, h);
  return () => {
    if (handlers.get(id) === h) handlers.delete(id);
  };
}

/** id の実処理が登録されているか (無ければパレットでは無効表示にする)。 */
export function hasCommandHandler(id: CommandId): boolean {
  return handlers.has(id);
}

/** id の実処理を呼ぶ。登録が無ければ false。 */
export function invokeCommandHandler(id: CommandId): boolean {
  const h = handlers.get(id);
  if (!h) return false;
  h();
  return true;
}
