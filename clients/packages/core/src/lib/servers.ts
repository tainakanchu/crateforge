// 複数サーバー対応（#92）の純粋関数。ストア（store/connection.ts）と UI の両方から使う。
// - サーバー id の検証・合成 id（serverId を返さない旧サーバー用）
// - mDNS の発見結果と登録済みサーバーの突き合わせ（matchDiscovered）
// - 自動選択の優先順位（pickPreferredServer）

import { normalizeBaseUrl } from "./api/client";
import type { DiscoveredService, ServerEntry } from "./types";

/** serverId として受け入れる形式（ネイティブ側の libraryScope 検証と同じ）。 */
const SERVER_ID_RE = /^[A-Za-z0-9_-]{1,64}$/;

/** serverId の形式として正しいか（health / mDNS TXT の値の検証）。 */
export function isValidServerId(id: unknown): id is string {
  return typeof id === "string" && SERVER_ID_RE.test(id);
}

/** 合成 id の接頭辞。health の serverId（16 桁 HEX）とは衝突しない。 */
const SYNTHETIC_PREFIX = "url-";

/** FNV-1a 32bit（合成 id 用。暗号用途ではない）。 */
function fnv1a32(s: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h.toString(16).padStart(8, "0");
}

/**
 * serverId を返さない旧サーバー用の合成 id（`url-<8桁hex>`）。baseUrl から決まるので、
 * 移行を途中からやり直しても同じ id になる。SecureStore のキーに使える文字だけで構成する。
 */
export function syntheticServerId(baseUrl: string): string {
  return `${SYNTHETIC_PREFIX}${fnv1a32(normalizeBaseUrl(baseUrl))}`;
}

/** 合成 id（= まだ本当の serverId が分かっていない）か。 */
export function isSyntheticServerId(id: string): boolean {
  return id.startsWith(SYNTHETIC_PREFIX);
}

/** 一覧表示用の名前（端末側の別名 > サーバー名 > URL のホスト部）。 */
export function serverLabel(entry: Pick<ServerEntry, "alias" | "name" | "baseUrl">): string {
  return entry.alias ?? entry.name ?? entry.baseUrl.replace(/^https?:\/\//i, "");
}

/** mDNS の発見結果を URL 付きに正規化したもの。 */
export interface DiscoveredCandidate {
  baseUrl: string;
  /** TXT の serverId（検証済み）。旧サーバーは null。 */
  serverId: string | null;
  serverName: string | null;
  /** mDNS のサービスインスタンス名。 */
  name: string | null;
}

/** 発見したサービスの baseUrl（IPv6 は角括弧で囲む）。 */
export function discoveredBaseUrl(s: Pick<DiscoveredService, "host" | "port">): string {
  const host = s.host.includes(":") && !s.host.startsWith("[") ? `[${s.host}]` : s.host;
  return normalizeBaseUrl(`${host}:${s.port}`);
}

/** 発見結果を候補に正規化する。host/port が不正なものは null。 */
export function toDiscoveredCandidate(s: DiscoveredService): DiscoveredCandidate | null {
  if (!s || typeof s.host !== "string" || s.host === "" || !Number.isInteger(s.port) || s.port <= 0) {
    return null;
  }
  return {
    baseUrl: discoveredBaseUrl(s),
    serverId: isValidServerId(s.serverId) ? s.serverId : null,
    serverName: typeof s.serverName === "string" && s.serverName !== "" ? s.serverName : null,
    name: typeof s.name === "string" && s.name !== "" ? s.name : null,
  };
}

/** matchDiscovered の結果。 */
export interface DiscoveryMatch {
  /**
   * 登録済みサーバー id → そのサーバーだと分かっている候補 URL（重複なし）。
   * TXT の serverId 一致、または（serverId 無しの候補で）登録 URL と同じもの。
   * 登録 URL と違う URL は「代替 URL」（IP が変わった）として疎通確認に使う。
   */
  known: Record<string, string[]>;
  /**
   * 登録済みのどれとも結び付かない候補（UI の「新規」）。
   * serverId 無しの候補は、届かない登録サーバーのトークンで確かめると既存サーバーだと分かる場合がある。
   */
  unknown: DiscoveredCandidate[];
}

/**
 * 発見結果と登録済みサーバーを突き合わせる（純粋関数）。
 * - TXT の serverId が登録 id と一致 → known（URL が変わっていても同じサーバー）。
 * - serverId が付いていて未登録 → unknown。ただし合成 id で登録済みの旧サーバーと同じ URL なら、
 *   そのサーバーが serverId を返すようになったとみなして known に入れる（疎通時に付け替わる）。
 * - serverId 無し → 登録 URL と同じなら known、違えば unknown。
 */
export function matchDiscovered(
  servers: Record<string, ServerEntry>,
  discovered: readonly DiscoveredCandidate[],
): DiscoveryMatch {
  const known: Record<string, string[]> = {};
  const unknown: DiscoveredCandidate[] = [];
  const seenUnknown = new Set<string>();
  for (const c of discovered) {
    const id = registeredIdFor(servers, c);
    if (id != null) {
      const list = (known[id] ??= []);
      if (!list.includes(c.baseUrl)) list.push(c.baseUrl);
      continue;
    }
    const key = `${c.serverId ?? ""}\n${c.baseUrl}`;
    if (seenUnknown.has(key)) continue;
    seenUnknown.add(key);
    unknown.push(c);
  }
  return { known, unknown };
}

/** mDNS で覚えたアドレスの上限（超えたら最後につながったのが古いものから外す）。 */
export const MAX_LEARNED_URLS = 5;
/** 利用者が入力したアドレスの上限（超えたときだけ古いものから外す）。 */
export const MAX_MANUAL_URLS = 5;

/** サーバーの既知のアドレス（最後につながった順。旧データは [baseUrl]）。 */
export function serverUrls(entry: Pick<ServerEntry, "baseUrl" | "urls">): string[] {
  return entry.urls && entry.urls.length > 0 ? entry.urls : [entry.baseUrl];
}

/** 既知のアドレスのうち利用者が入力したもの（旧データは全部）。 */
export function serverPinnedUrls(entry: Pick<ServerEntry, "baseUrl" | "urls" | "pinnedUrls">): string[] {
  const urls = serverUrls(entry);
  return entry.pinnedUrls ? entry.pinnedUrls.filter((u) => urls.includes(u)) : urls;
}

/**
 * アドレス一覧に front を足して先頭へ動かす。manual なら front を利用者のアドレスとして固定する。
 * 上限は種類ごと: mDNS で覚えたアドレスは MAX_LEARNED_URLS、利用者のアドレスは MAX_MANUAL_URLS
 * （DHCP で変わり続ける LAN のアドレスが、固定の VPN 等のアドレスを押し出さない）。
 */
export function rememberServerUrl(
  urls: readonly string[],
  pinned: readonly string[],
  front: string,
  manual: boolean,
): { urls: string[]; pinnedUrls: string[] } {
  const ordered = [front, ...urls.filter((u) => u !== front)];
  const pin = new Set(pinned);
  if (manual) pin.add(front);
  const out: string[] = [];
  let m = 0;
  let l = 0;
  for (const u of ordered) {
    if (out.includes(u)) continue;
    if (pin.has(u)) {
      if (m < MAX_MANUAL_URLS) {
        out.push(u);
        m++;
      }
    } else if (l < MAX_LEARNED_URLS) {
      out.push(u);
      l++;
    }
  }
  return { urls: out, pinnedUrls: out.filter((u) => pin.has(u)) };
}

/** 発見候補が結び付く登録済みサーバーの id（未登録なら null）。規則は matchDiscovered と同じ。 */
export function registeredIdFor(
  servers: Record<string, ServerEntry>,
  c: Pick<DiscoveredCandidate, "serverId" | "baseUrl">,
): string | null {
  const sameUrl = Object.values(servers).find((e) => serverUrls(e).includes(c.baseUrl));
  if (c.serverId != null) {
    if (servers[c.serverId]) return c.serverId;
    return sameUrl && isSyntheticServerId(sameUrl.id) ? sameUrl.id : null;
  }
  return sameUrl ? sameUrl.id : null;
}

/**
 * 登録済みサーバーをペアリングし直す（トークンを取り直す）必要があるか。トークンが無い、または
 * アクティブで 401（トークン不一致）になっている。
 */
export function serverNeedsPairing(
  entry: Pick<ServerEntry, "id" | "hasToken">,
  s: { activeServerId: string | null; status: string; errorKind: string | null },
): boolean {
  if (!entry.hasToken) return true;
  return entry.id === s.activeServerId && s.status === "error" && s.errorKind === "unauthorized";
}

/** ペアリング候補として出す発見結果（registeredId は登録済みならその id）。 */
export interface PairingCandidate extends DiscoveredCandidate {
  registeredId: string | null;
}

/**
 * 接続画面・サーバー一覧の「近くのサーバー」に出す候補。未登録のものに加え、includeRegistered(id) が
 * true の登録済みサーバーも出す（トークンが失効したサーバーをペアリングし直せるように）。
 * 登録済みを選んでペアリングすると、承認後の接続で同じエントリのトークンが更新される（重複登録しない）。
 */
export function pairingCandidates(
  servers: Record<string, ServerEntry>,
  discovered: readonly DiscoveredCandidate[],
  includeRegistered: (id: string) => boolean,
): PairingCandidate[] {
  const out: PairingCandidate[] = [];
  const seen = new Set<string>();
  for (const c of discovered) {
    const registeredId = registeredIdFor(servers, c);
    if (registeredId != null && !includeRegistered(registeredId)) continue;
    const key = `${c.serverId ?? ""}\n${c.baseUrl}`;
    if (seen.has(key)) continue;
    seen.add(key);
    out.push({ ...c, registeredId });
  }
  return out;
}

/**
 * 自動選択の優先順位で 1 つ選ぶ（lastConnectedAt が新しいもの → 登録が新しいもの）。空なら null。
 */
export function pickPreferredServer<T extends Pick<ServerEntry, "lastConnectedAt" | "addedAt">>(
  candidates: readonly T[],
): T | null {
  let best: T | null = null;
  for (const c of candidates) {
    if (
      best == null ||
      (c.lastConnectedAt ?? -1) > (best.lastConnectedAt ?? -1) ||
      ((c.lastConnectedAt ?? -1) === (best.lastConnectedAt ?? -1) && c.addedAt > best.addedAt)
    ) {
      best = c;
    }
  }
  return best;
}
