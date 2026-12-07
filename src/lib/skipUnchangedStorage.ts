import type { PersistStorage, StorageValue } from "zustand/middleware";

/**
 * zustand の persist は set() のたびに、永続化しないフィールド (再生位置・選択・トーストなど) の
 * 更新でも partialize → JSON.stringify → 同期の localStorage.setItem を行う。再生中は
 * playback.positionMs が 250ms ごとに変わるので、そのたびに設定全体を書き直していた (#293)。
 *
 * このラッパーは、partialize 済みの値が前回書いた値と浅く等しい (各フィールドが同じ参照) ときは
 * 書き込みを省く。ストアの更新は常に新しい参照で行う (in-place で書き換えない) ので、
 * 永続化対象が変わったときは必ず書かれる。読み込み・削除はそのまま委ねる。
 */
export function skipUnchangedStorage<S>(inner: PersistStorage<S>): PersistStorage<S> {
  const last = new Map<string, StorageValue<S>>();
  return {
    getItem: (name) => inner.getItem(name),
    setItem: (name, value) => {
      const prev = last.get(name);
      if (prev && sameStorageValue(prev, value)) return;
      // 書き込みに成功してから覚える。失敗 (QuotaExceededError など) したら覚えていた値も捨て、
      // 次の set() で書き直せるようにする (persist は例外を握りつぶさないので投げ直す)。
      try {
        inner.setItem(name, value);
      } catch (e) {
        last.delete(name);
        throw e;
      }
      last.set(name, value);
    },
    removeItem: (name) => {
      last.delete(name);
      return inner.removeItem(name);
    },
  };
}

function sameStorageValue<S>(a: StorageValue<S>, b: StorageValue<S>): boolean {
  if (a.version !== b.version) return false;
  const sa = a.state as Record<string, unknown>;
  const sb = b.state as Record<string, unknown>;
  if (sa === sb) return true;
  if (!sa || !sb || typeof sa !== "object" || typeof sb !== "object") return false;
  const ka = Object.keys(sa);
  if (ka.length !== Object.keys(sb).length) return false;
  for (const k of ka) {
    if (!Object.is(sa[k], sb[k])) return false;
  }
  return true;
}
