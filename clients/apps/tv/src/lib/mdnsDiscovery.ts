// mDNS（expo-crateforge-mdns）の探索を画面間で共有し、結果を接続ストアへ渡す（複数サーバー #92）。
// - ネイティブの探索は端末で 1 本なので参照カウントで開始/停止する（接続画面とサーバー一覧が同時に
//   使っても片方の停止で止まらないように）。
// - 見つかった一覧が変わるたびに useConnection.reportDiscovered へ渡す（登録済みサーバーの IP 変化の
//   追従・オフライン時の自動切替・一覧の「近くのサーバー」に使われる）。
// - ネイティブが無い環境（Expo Go / web / テスト）では何もしない。
// mobile（apps/mobile/src/lib/mdnsDiscovery.ts）と同じ実装。

import { useEffect, useSyncExternalStore } from "react";
import {
  addServiceFoundListener,
  addServiceLostListener,
  isAvailable,
  startDiscovery,
  stopDiscovery,
  type DiscoveredService,
  type Subscription,
} from "expo-crateforge-mdns";

import { dedupeDiscovered, useConnection } from "@crateforge/core";

/** ネイティブ mDNS モジュールが使えるか。 */
export function discoveryAvailable(): boolean {
  return isAvailable();
}

let refs = 0;
let services: DiscoveredService[] = [];
let subs: Subscription[] = [];
const listeners = new Set<() => void>();

function publish(next: DiscoveredService[]): void {
  services = next;
  for (const l of [...listeners]) l();
  try {
    useConnection.getState().reportDiscovered(next);
  } catch (e) {
    console.warn("[mdns] reportDiscovered failed:", e);
  }
}

/** 今の発見結果。 */
export function currentDiscovered(): DiscoveredService[] {
  return services;
}

/**
 * 探索を始める（参照カウント）。戻り値の関数で解除し、最後の解除で探索を止める。
 * 新しく探索を始めるときは前回の結果を捨てる（もう居ないサーバーを出し続けない）。
 */
export function acquireDiscovery(): () => void {
  if (!isAvailable()) return () => {};
  refs += 1;
  if (refs === 1) {
    publish([]);
    subs = [
      addServiceFoundListener((svc) => {
        const next = dedupeDiscovered(services, svc);
        if (next !== services) publish(next);
      }),
      addServiceLostListener(({ name }) => {
        const next = services.filter((s) => s.name !== name);
        if (next.length !== services.length) publish(next);
      }),
    ];
    startDiscovery();
  }
  let released = false;
  return () => {
    if (released) return;
    released = true;
    refs -= 1;
    if (refs === 0) {
      stopDiscovery();
      for (const s of subs) s.remove();
      subs = [];
    }
  };
}

/** 起動直後にしばらく探索する（アクティブに届かないときの自動選択・IP 変化の追従のため）。 */
export function discoverForAWhile(ms: number): () => void {
  const release = acquireDiscovery();
  const timer = setTimeout(release, ms);
  return () => {
    clearTimeout(timer);
    release();
  };
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

const EMPTY: DiscoveredService[] = [];

/** enabled の間だけ探索し、発見結果を返す。 */
export function useDiscovery(enabled: boolean): DiscoveredService[] {
  const list = useSyncExternalStore(subscribe, currentDiscovered, currentDiscovered);
  useEffect(() => {
    if (!enabled) return;
    return acquireDiscovery();
  }, [enabled]);
  return enabled ? list : EMPTY;
}

/** テスト用: 状態を初期化する。 */
export function resetDiscovery(): void {
  for (const s of subs) s.remove();
  subs = [];
  refs = 0;
  services = [];
  listeners.clear();
}
