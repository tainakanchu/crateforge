// サーバー固有の端末データをアクティブサーバーに揃える配線（複数サーバー #92）。
// core はサーバー切替時にプレイヤーのキュー消去と downloads のスコープ切替を済ませる。アプリ側はここで:
// - React Query のキャッシュ（メモリ + ディスク永続化）を消す（別サーバーの一覧を出さない）。
// - ディスクに永続化するキャッシュに持ち主（serverId）を記録し、復元時に今のアクティブと違えば捨てる
//   （起動直後に別サーバーのキャッシュが一瞬でも描画されないように）。
// - オフライン編集キューの持ち主 id を、合成 id → 本物の serverId の付け替えに追従させる。

import * as SecureStore from "expo-secure-store";
import type { PersistedClient, Persister } from "@tanstack/react-query-persist-client";

import {
  SERVERS_STORE_KEYS,
  getDataOwnerId,
  onActiveServerChange,
  onServerIdRemap,
  useConnection,
} from "@crateforge/core";

import { queryClient } from "@/lib/queryClient";
import { createFilePersister } from "@/lib/queryPersister";
import { usePendingEdits } from "@/store/pendingEdits";

/** 永続化するキャッシュに付ける持ち主サーバー（登録 id）。 */
type OwnedPersistedClient = PersistedClient & { serverId?: string | null };

/** 永続化キャッシュの持ち主として扱う「今のサーバー」。接続確認中（connect）の間も保存値で判断する。 */
async function expectedOwner(): Promise<string | null> {
  const active = useConnection.getState().activeServerId;
  if (active) return active;
  try {
    return (await SecureStore.getItemAsync(SERVERS_STORE_KEYS.activeServerId)) ?? null;
  } catch {
    return null;
  }
}

/** アクティブサーバーが変わった回数（復元中に切り替わったら復元結果を捨てる）。 */
let changeGen = 0;

/**
 * 持ち主付きの persister。
 * - 保存: その時点のアクティブサーバーを serverId として書く（アクティブ無しは null）。
 * - 復元: 持ち主が今のアクティブ（未 hydrate なら保存済みのアクティブ id）と一致するときだけ返す。
 *   持ち主の無い旧キャッシュ（#92 以前）・切断中・別サーバーのものは捨てる（ただのキャッシュなので
 *   一度取り直すだけ）。復元中にサーバーが切り替わった場合も捨てる。
 */
export function createServerScopedPersister(inner: Persister): Persister {
  return {
    persistClient: (client) => {
      const owned: OwnedPersistedClient = {
        ...client,
        // 切替でキャッシュは消すので、中身は core の「データの持ち主」のもの
        // （接続確認中でアクティブが一時的に null の間も同じ）。
        serverId: useConnection.getState().activeServerId ?? getDataOwnerId(),
      };
      return inner.persistClient(owned);
    },
    restoreClient: async () => {
      const gen = changeGen;
      const [restored, owner] = await Promise.all([
        inner.restoreClient() as Promise<OwnedPersistedClient | undefined>,
        expectedOwner(),
      ]);
      if (!restored) return undefined;
      const current = useConnection.getState().activeServerId ?? owner;
      if (gen !== changeGen || !restored.serverId || !current || restored.serverId !== current) {
        await inner.removeClient();
        return undefined;
      }
      return restored;
    },
    removeClient: () => inner.removeClient(),
  };
}

/** アプリ全体で 1 つの永続化先（_layout の PersistQueryClientProvider に渡す）。 */
export const queryPersister = createServerScopedPersister(createFilePersister());

/** アクティブサーバーが別サーバーに変わったときの掃除。 */
export function handleActiveServerChange(): void {
  changeGen += 1;
  // 進行中の取得も止めて捨てる（旧サーバーの応答を新しいキャッシュに入れない）。
  void queryClient.cancelQueries();
  queryClient.clear();
  void Promise.resolve(queryPersister.removeClient()).catch(() => {});
}

let installed: (() => void) | null = null;

/** テスト用: モジュール内の記録を初期化する。 */
export function resetServerScope(): void {
  changeGen = 0;
}

/** 配線を張る（冪等）。接続ストアの hydrate より前に呼ぶ（起動時の自動切替も拾うため）。 */
export function installServerScope(): () => void {
  if (installed) return installed;
  const offChange = onActiveServerChange(handleActiveServerChange);
  // 合成 id（serverId を返さない旧サーバー）→ 本物の serverId の付け替えに編集キューを追従させる。
  const offRemap = onServerIdRemap((from, to) => usePendingEdits.getState().remapServerId(from, to));
  installed = () => {
    offChange();
    offRemap();
    installed = null;
  };
  return installed;
}
