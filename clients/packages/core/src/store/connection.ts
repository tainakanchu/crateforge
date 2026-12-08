// サーバー接続情報のストア（複数サーバー対応 #92）。
// - 登録済みサーバー（servers）とアクティブサーバー（activeServerId）を SecureStore に永続化し、
//   起動時に hydrate してアクティブへ自動再接続する。届かなければ他の登録サーバーへ自動で切り替える。
// - baseUrl / token / serverId / status / client などの単数フィールドは「アクティブサーバーの値」。
//   既存の画面・hooks はこれだけを見ればよい（全データ取得は useConnection().client 経由）。
// - serverId は疎通確認時の /api/health から得た検証済みの値（Android Auto のライブラリ識別に使う）。
//
// SecureStore のキー:
// - crateforge.servers            … メタデータ JSON（ServerEntry[] と付随情報）。トークンは入れない。
// - crateforge.activeServerId     … アクティブサーバー id（明示的に切断したら消す＝自動接続しない）。
// - crateforge.server.<id>.token  … サーバーごとのトークン。
// - crateforge.pendingToken       … 接続に失敗した入力のトークン（接続画面の初期値用。URL は servers JSON 側）。
// 旧形式（crateforge.baseUrl/token/lastBaseUrl/lastToken）は初回 hydrate で移行して消す。

import * as SecureStore from "expo-secure-store";
import { create } from "zustand";

import { ApiClient, ApiError, normalizeBaseUrl } from "../lib/api/client";
import {
  type ApiErrorKind,
  classifyApiError,
  describeApiError,
  isConnectivityError,
} from "../lib/api/errors";
import {
  type DiscoveredCandidate,
  isSyntheticServerId,
  isValidServerId,
  matchDiscovered,
  pickPreferredServer,
  rememberServerUrl,
  serverPinnedUrls,
  serverUrls,
  syntheticServerId,
  toDiscoveredCandidate,
} from "../lib/servers";
import type { DiscoveredService, Health, ServerEntry } from "../lib/types";
import { usePlayer } from "./player";

// --- 旧形式のキー（移行元。移行後は消す）---
const LEGACY_KEY_URL = "crateforge.baseUrl";
const LEGACY_KEY_TOKEN = "crateforge.token";
const LEGACY_KEY_LAST_URL = "crateforge.lastBaseUrl";
const LEGACY_KEY_LAST_TOKEN = "crateforge.lastToken";

// --- 新形式のキー ---
export const SERVERS_STORE_KEYS = {
  servers: "crateforge.servers",
  activeServerId: "crateforge.activeServerId",
  pendingToken: "crateforge.pendingToken",
} as const;
/** サーバーごとのトークンのキー。 */
export function serverTokenKey(id: string): string {
  return `crateforge.server.${id}.token`;
}

export interface DisconnectOptions {
  /**
   * true なら切断したサーバーを一覧に残す（アクティブを外すだけ。自動再接続はしない）。
   * 接続画面の初期値（lastBaseUrl）にもなる。false（既定）は一覧からもトークンごと消す。
   */
  keepUrl?: boolean;
  /** true なら（keepUrl と併せて）トークンも残す。keepUrl が false なら無視。 */
  keepToken?: boolean;
}

/** switchServer の結果。失敗時は元のサーバーに留まる。 */
export type SwitchServerResult =
  | { ok: true }
  | { ok: false; error: string; errorKind: ApiErrorKind | null };

/**
 * 接続状態。
 * - "error" は「接続情報はあるがデスクトップに届かない/拒否された」状態。詳細は errorKind
 *   （"network"/"timeout" ならオフライン扱い、"unauthorized" ならトークン再入力が必要）。
 */
export type ConnectionStatus = "idle" | "connecting" | "connected" | "error";

export interface ConnectionState {
  /** アクティブ（または接続を試みている）サーバーの baseUrl。 */
  baseUrl: string | null;
  token: string | null;
  status: ConnectionStatus;
  /** UI 表示用の日本語メッセージ（describeApiError 済み）。 */
  error: string | null;
  /** 直近の失敗の種別。接続中/未接続は null。 */
  errorKind: ApiErrorKind | null;
  /** 接続確立後のみ非 null。 */
  client: ApiClient | null;
  /**
   * 疎通確認できたサーバーの serverId（/api/health）。旧サーバー・未確認・切断時は null。
   * 永続化はしない（毎回 probe で取り直す）。登録 id（activeServerId）とは別物で、合成 id は入らない。
   */
  serverId: string | null;
  /** hydrate() が一度完了したか。ルーティング判定はこれが true になってから行う。 */
  hydrated: boolean;
  /** recheck() 実行中か（UI の「再接続中…」表示用。status は変えない）。 */
  checking: boolean;
  /** 最後に疎通確認が成功した時刻（epoch ms）。 */
  lastOkAt: number | null;

  /**
   * 接続画面の初期値。接続に失敗した入力、または keepUrl で切断した（直近に外した）サーバー。
   * 接続成功/全破棄で null。
   */
  lastBaseUrl: string | null;
  lastToken: string | null;

  /** 登録済みサーバー（id → エントリ）。トークンは含まない。 */
  servers: Record<string, ServerEntry>;
  /**
   * アクティブサーバーの id（servers のキー）。明示的に切断したら null（自動接続しない）。
   * 接続に失敗した新規入力を再試行している間も null（baseUrl はその入力）。
   */
  activeServerId: string | null;
  /** switchServer の切替先（疎通確認中）。UI の「切替中…」表示用。 */
  switchingTo: string | null;
  /** 直近に報告された mDNS の発見結果（reportDiscovered）。突き合わせは matchDiscovered で行う。 */
  discovered: DiscoveredCandidate[];
  /**
   * serverId を持たない旧ダウンロードを採用させるサーバー（旧形式からの移行元）。
   * null なら最初に serverId が分かったサーバーに採用する（Android Auto ネイティブと同じ）。
   */
  legacyServerId: string | null;

  /**
   * 起動時に SecureStore から復元（旧形式なら移行）し、アクティブへ疎通確認する。
   * 届かなければ他の登録サーバーへ自動で切り替える（キューがある・明示切断中は除く）。
   * 失敗しても必ず hydrated=true になる。
   */
  hydrate: () => Promise<void>;
  /**
   * 入力された URL/token で疎通確認し、成功なら登録（同じ serverId なら既存エントリを更新）して
   * アクティブにする。他サーバーのトークンは変えない。戻り値は成否。
   */
  connect: (baseUrl: string, token: string | null) => Promise<boolean>;
  /**
   * 今の接続を保ったままサーバーを追加する（サーバー一覧の「追加」用）。
   * 疎通確認中もアクティブ・client・status を変えず、失敗しても入力の退避（pending）や自動再試行はしない。
   * 成功したら登録（同じ serverId があれば更新）してアクティブをそのサーバーへ切り替える（追加＝使い始める）。
   * connect にオプションを足さず別 API にしたのは、失敗理由を結果型で返したいから
   * （connect は失敗を state の error に出す設計で、戻り値 boolean を変えると既存の呼び出し側に響く）。
   */
  addServer: (baseUrl: string, token: string | null) => Promise<SwitchServerResult>;
  /**
   * 登録済みサーバーへ切り替える（保存済みトークンで疎通確認 → 成功で切替。ペアリング不要）。
   * 失敗時は元のサーバーに留まる。再生中でも切り替える（キューは消える）ので、UI 側で確認すること。
   */
  switchServer: (id: string) => Promise<SwitchServerResult>;
  /**
   * 登録を削除する（トークンも消す）。アクティブなら切断状態になる（他へ自動では繋がない）。
   * そのサーバーのダウンロードも消す（onServerRemoved → downloads）。
   */
  removeServer: (id: string) => Promise<void>;
  /** 端末側の表示名を付ける（null/空文字で解除）。 */
  renameServer: (id: string, alias: string | null) => Promise<void>;
  /**
   * そのサーバーの既知のアドレスから 1 つ忘れる（利用者の操作だけで消す。最後の 1 つは消さない）。
   * 今つないでいるセッションはそのまま。
   */
  forgetServerUrl: (id: string, url: string) => Promise<void>;
  /**
   * 切断する（自動再接続しない＝アクティブを外す）。既定はサーバーを一覧からもトークンごと消す（TV など従来どおり）。
   * keepUrl でサーバーを一覧に残し、keepToken でトークンも残す（lastBaseUrl / lastToken として接続画面に初期表示）。
   */
  disconnect: (opts?: DisconnectOptions) => Promise<void>;
  /**
   * 保存済みの baseUrl/token で health を叩き直し、状態を更新する（前面復帰・オフライン中の再試行用）。
   * 成功で "connected"（client を再生成）、失敗で "error"（client=null → オフライン表示）。
   * 応答した serverId が登録と違う（IP が別サーバーに再割当てされた）場合も失敗扱い。
   * 同時呼び出しは 1 本にまとめる。接続情報が無ければ false。
   * silent=true は定期的な死活監視用で、checking を立てない（「再接続中…」を点滅させない）。
   */
  recheck: (opts?: { silent?: boolean }) => Promise<boolean>;
  /**
   * アクティブが届かない（オフライン）とき、mDNS の代替 URL → 他の登録サーバーの順に疎通確認し、
   * 届いたものへ自動で切り替える。戻り値は接続が回復/切り替わったか。
   * キューがある（再生中・一時停止中）ときは別サーバーへは移らない（アクティブ自身の代替 URL への復帰だけ試す）。
   * 明示切断中（activeServerId=null）・unauthorized のときは何もしない。
   */
  failover: () => Promise<boolean>;
  /**
   * mDNS の発見結果を渡す（アプリ側がネイティブの mDNS から呼ぶ。core はネイティブを import しない）。
   * 渡した一覧で discovered を置き換え、オフライン中なら failover を試す。
   */
  reportDiscovered: (services: DiscoveredService[]) => void;
  /**
   * API 呼び出しの失敗を通知する（ApiClient の onError から自動で呼ばれる。UI から呼んでもよい）。
   * - 401: 即 "error"（unauthorized）にして client を外す。
   * - ネットワーク系: recheck() で health を確かめ、届かなければ "error"（network/timeout）。
   * - それ以外（404/409/5xx 等）: 個別操作の失敗なので接続状態は変えない。
   */
  reportError: (e: unknown) => void;
}

/** オフライン扱い（保存済みの接続先に届かない）か。ダウンロード済みライブラリへ切り替える判定に使う。 */
export function selectIsOffline(s: Pick<ConnectionState, "status" | "errorKind" | "baseUrl">): boolean {
  return (
    s.baseUrl != null &&
    s.status === "error" &&
    (s.errorKind === "network" || s.errorKind === "timeout" || s.errorKind === "notCrateforge")
  );
}

/** アクティブサーバーのエントリ（無ければ null）。 */
export function selectActiveServer(s: Pick<ConnectionState, "servers" | "activeServerId">): ServerEntry | null {
  return s.activeServerId ? (s.servers[s.activeServerId] ?? null) : null;
}

/** 疎通確認のタイムアウト（ms）。 */
const PROBE_TIMEOUT_MS = 6000;

/** 1 サーバーあたり試す mDNS 代替 URL の上限（トークンを送る先を増やしすぎない）。 */
const MAX_ALT_URLS = 4;

/** 登録と違うサーバーが応答したときの表示文言。 */
const MISMATCH_MESSAGE = "別のサーバーが応答しました（接続先のアドレスが変わった可能性があります）";

/** health の serverId を検証して返す。欠落・不正値は null（旧サーバー扱い）。 */
export function serverIdOf(health: Pick<Health, "serverId"> | null | undefined): string | null {
  const id = health?.serverId;
  return isValidServerId(id) ? id : null;
}

/** baseUrl + token で疎通確認し、health を返す。失敗は例外。signal で途中で打ち切れる。 */
async function probe(baseUrl: string, token: string | null, signal?: AbortSignal): Promise<Health> {
  const client = new ApiClient({ baseUrl, token });
  // タイムアウト付きで health を叩く（LAN 不通時に固まらないように）。
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), PROBE_TIMEOUT_MS);
  const onAbort = () => controller.abort();
  if (signal) {
    if (signal.aborted) controller.abort();
    else signal.addEventListener("abort", onAbort);
  }
  try {
    return await client.health(controller.signal);
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener("abort", onAbort);
  }
}

/**
 * 代替 URL が先に応答したとき、登録 URL の応答を待つ猶予（ms）。登録 URL が間に合えばそちらを優先する
 * （登録 URL を不用意に書き換えない）。
 */
const PRIMARY_GRACE_MS = 300;

/** 応答した serverId が登録エントリのサーバーと見なせるか。 */
function sameServer(entryId: string, probedId: string | null): boolean {
  // 合成 id（旧サーバー）は URL で決めた仮の id なので、serverId を返すようになっても同じサーバー（付け替える）。
  if (isSyntheticServerId(entryId)) return true;
  // 本物の id は一致必須。null（serverId を返さない）も別サーバーとみなす（IP 再割当て対策）。
  return probedId === entryId;
}

/** health の name（空なら null）。 */
function healthName(h: Health): string | null {
  return typeof h.name === "string" && h.name !== "" ? h.name : null;
}

// ---------------------------------------------------------------------------
// 永続化
// ---------------------------------------------------------------------------

/** crateforge.servers に保存する JSON の形。 */
interface PersistedRegistry {
  v: 1;
  servers: ServerEntry[];
  /** keepUrl で切断した（直近に外した）サーバー。接続画面の初期値用。 */
  lastServerId: string | null;
  /** 旧ダウンロードの採用先（ConnectionState.legacyServerId）。 */
  legacyServerId: string | null;
  /** 接続に失敗した入力の URL（トークンは pendingToken キー）。 */
  pendingBaseUrl: string | null;
  /**
   * 複数サーバー形式へ移行した時刻（epoch ms）。これより前に作られた serverId 無しのダウンロードだけを
   * #92 以前の旧データとして採用する。無い（この項目を書く前の登録情報）なら区別しない。
   */
  migratedAt?: number;
}

/** 移行時刻（PersistedRegistry.migratedAt）。null は不明。 */
let legacyCutoff: number | null = null;

/**
 * 複数サーバー形式へ移行した時刻（epoch ms。不明なら null）。downloads がこれより前に作られた
 * serverId 無しの記録だけを旧データとして採用するのに使う。
 */
export function getLegacyCutoff(): number | null {
  return legacyCutoff;
}

/** ストア外に持つ登録メタ（state に出さないもの）。 */
interface RegistryMeta {
  lastServerId: string | null;
  pendingBaseUrl: string | null;
}

let meta: RegistryMeta = { lastServerId: null, pendingBaseUrl: null };

/** サーバー id → トークンのキャッシュ（SecureStore の読み直しを減らす。state には出さない）。 */
const tokenCache = new Map<string, string | null>();

async function readToken(id: string): Promise<string | null> {
  if (tokenCache.has(id)) return tokenCache.get(id) ?? null;
  const t = (await SecureStore.getItemAsync(serverTokenKey(id))) ?? null;
  tokenCache.set(id, t);
  return t;
}

async function writeToken(id: string, token: string | null): Promise<void> {
  if (tokenCache.has(id) && tokenCache.get(id) === token) return;
  if (token) await SecureStore.setItemAsync(serverTokenKey(id), token);
  else await SecureStore.deleteItemAsync(serverTokenKey(id));
  tokenCache.set(id, token);
}

async function deleteToken(id: string): Promise<void> {
  await SecureStore.deleteItemAsync(serverTokenKey(id));
  tokenCache.delete(id);
}

async function writeActive(id: string | null): Promise<void> {
  if (id) await SecureStore.setItemAsync(SERVERS_STORE_KEYS.activeServerId, id);
  else await SecureStore.deleteItemAsync(SERVERS_STORE_KEYS.activeServerId);
}

async function writeRegistry(
  servers: Record<string, ServerEntry>,
  m: RegistryMeta,
  legacyServerId: string | null,
): Promise<void> {
  const body: PersistedRegistry = {
    v: 1,
    // トークンは絶対に入れない（ServerEntry は hasToken しか持たない）。
    servers: Object.values(servers).map((e) => ({
      id: e.id,
      name: e.name,
      alias: e.alias,
      baseUrl: serverUrls(e)[0],
      urls: serverUrls(e),
      pinnedUrls: serverPinnedUrls(e),
      hasToken: e.hasToken,
      lastConnectedAt: e.lastConnectedAt,
      addedAt: e.addedAt,
    })),
    lastServerId: m.lastServerId,
    legacyServerId,
    pendingBaseUrl: m.pendingBaseUrl,
    ...(legacyCutoff != null ? { migratedAt: legacyCutoff } : {}),
  };
  await SecureStore.setItemAsync(SERVERS_STORE_KEYS.servers, JSON.stringify(body));
}

/** 保存値を検証して ServerEntry にする（壊れた行は捨てる）。 */
function parseEntry(raw: unknown): ServerEntry | null {
  const r = raw as Partial<ServerEntry> | null;
  if (!r || typeof r.id !== "string" || typeof r.baseUrl !== "string" || r.baseUrl === "") return null;
  if (!isValidServerId(r.id)) return null;
  // 既知のアドレス（旧データは baseUrl だけ）。baseUrl を先頭にそろえる。
  const strings = (v: unknown) =>
    Array.isArray(v) ? v.filter((u): u is string => typeof u === "string" && u !== "") : null;
  const saved = strings(r.urls) ?? [];
  // 利用者のアドレスの印が無い（旧データ）なら、覚えているアドレスは全部利用者のものとして引き継ぐ。
  const pinned = strings(r.pinnedUrls) ?? [r.baseUrl, ...saved];
  const { urls, pinnedUrls } = rememberServerUrl(saved, pinned, r.baseUrl, false);
  return {
    id: r.id,
    name: typeof r.name === "string" ? r.name : null,
    alias: typeof r.alias === "string" ? r.alias : null,
    baseUrl: r.baseUrl,
    urls,
    pinnedUrls,
    hasToken: r.hasToken === true,
    lastConnectedAt: typeof r.lastConnectedAt === "number" ? r.lastConnectedAt : null,
    addedAt: typeof r.addedAt === "number" ? r.addedAt : 0,
  };
}

interface LoadedRegistry {
  servers: Record<string, ServerEntry>;
  activeServerId: string | null;
  legacyServerId: string | null;
  meta: RegistryMeta;
  pendingToken: string | null;
}

function parseRegistry(raw: string): Omit<LoadedRegistry, "activeServerId" | "pendingToken"> | null {
  try {
    const p = JSON.parse(raw) as Partial<PersistedRegistry> | null;
    if (!p || !Array.isArray(p.servers)) return null;
    const servers: Record<string, ServerEntry> = {};
    for (const r of p.servers) {
      const e = parseEntry(r);
      if (e) servers[e.id] = e;
    }
    const ref = (id: unknown) => (typeof id === "string" && servers[id] ? id : null);
    legacyCutoff = typeof p.migratedAt === "number" && Number.isFinite(p.migratedAt) ? p.migratedAt : null;
    return {
      servers,
      legacyServerId: ref(p.legacyServerId),
      meta: {
        lastServerId: ref(p.lastServerId),
        pendingBaseUrl: typeof p.pendingBaseUrl === "string" && p.pendingBaseUrl !== "" ? p.pendingBaseUrl : null,
      },
    };
  } catch {
    return null;
  }
}

/**
 * 旧形式（単一接続）から移行する。書き込み順は「トークン → アクティブ → servers JSON（ここで確定）→ 旧キー削除」。
 * servers JSON を書く前に落ちたら次回は最初からやり直す（合成 id は baseUrl から決まるので同じ結果になる）。
 * JSON を書いた後に落ちたら、次回は旧キーを消すだけ。
 */
async function migrateLegacy(): Promise<LoadedRegistry> {
  const [url, token, lastUrl, lastToken] = await Promise.all([
    SecureStore.getItemAsync(LEGACY_KEY_URL),
    SecureStore.getItemAsync(LEGACY_KEY_TOKEN),
    SecureStore.getItemAsync(LEGACY_KEY_LAST_URL),
    SecureStore.getItemAsync(LEGACY_KEY_LAST_TOKEN),
  ]);
  // これ以降に作られる serverId 無しのダウンロードは旧データではない（servers JSON と一緒に保存される）。
  legacyCutoff = Date.now();
  const empty: LoadedRegistry = {
    servers: {},
    activeServerId: null,
    legacyServerId: null,
    meta: { lastServerId: null, pendingBaseUrl: null },
    pendingToken: null,
  };
  if (!url && !lastUrl) {
    // 新規インストール（または全破棄済み）。消し残しのトークンだけ掃除する。
    if (token || lastToken) await deleteLegacyKeys();
    return empty;
  }

  const now = Date.now();
  const servers: Record<string, ServerEntry> = {};
  let activeServerId: string | null = null;
  let lastServerId: string | null = null;
  const tokens: [string, string | null][] = [];
  if (url) {
    const baseUrl = normalizeBaseUrl(url);
    const id = syntheticServerId(baseUrl);
    // 接続中だったサーバー。疎通後に本当の serverId へ付け替わる。
    servers[id] = {
      id,
      name: null,
      alias: null,
      baseUrl,
      hasToken: !!token,
      lastConnectedAt: now,
      addedAt: now,
    };
    tokens.push([id, token ?? null]);
    activeServerId = id;
  }
  if (lastUrl) {
    const baseUrl = normalizeBaseUrl(lastUrl);
    const id = syntheticServerId(baseUrl);
    if (!servers[id]) {
      // 切断時に残した接続先（または接続に失敗した入力）。登録だけしてアクティブにはしない（自動再接続しない）。
      servers[id] = {
        id,
        name: null,
        alias: null,
        baseUrl,
        hasToken: !!lastToken,
        lastConnectedAt: null,
        addedAt: now,
      };
      tokens.push([id, lastToken ?? null]);
    }
    // 接続中が無ければ接続画面の初期値として従来どおり見せる。
    if (!activeServerId) lastServerId = id;
  }
  const legacyServerId = activeServerId ?? lastServerId;
  const m: RegistryMeta = { lastServerId, pendingBaseUrl: null };

  for (const [id, t] of tokens) {
    // キャッシュを経由せず必ず書く（やり直し時も同じ値を書くだけ）。
    if (t) await SecureStore.setItemAsync(serverTokenKey(id), t);
    tokenCache.set(id, t);
  }
  await writeActive(activeServerId);
  await writeRegistry(servers, m, legacyServerId);
  await deleteLegacyKeys();
  return { servers, activeServerId, legacyServerId, meta: m, pendingToken: null };
}

async function deleteLegacyKeys(): Promise<void> {
  await Promise.all([
    SecureStore.deleteItemAsync(LEGACY_KEY_URL),
    SecureStore.deleteItemAsync(LEGACY_KEY_TOKEN),
    SecureStore.deleteItemAsync(LEGACY_KEY_LAST_URL),
    SecureStore.deleteItemAsync(LEGACY_KEY_LAST_TOKEN),
  ]);
}

/** 登録情報を読み込む（無ければ旧形式から移行）。 */
async function loadRegistry(): Promise<LoadedRegistry> {
  const raw = await SecureStore.getItemAsync(SERVERS_STORE_KEYS.servers);
  const parsed = raw != null ? parseRegistry(raw) : null;
  if (raw != null && parsed == null) console.warn("[connection] servers registry is broken; re-migrating");
  if (!parsed) return migrateLegacy();

  const [active, legacyUrl, legacyLastUrl] = await Promise.all([
    SecureStore.getItemAsync(SERVERS_STORE_KEYS.activeServerId),
    SecureStore.getItemAsync(LEGACY_KEY_URL),
    SecureStore.getItemAsync(LEGACY_KEY_LAST_URL),
  ]);
  // 移行の確定後・旧キー削除前に落ちていた場合の後始末。
  if (legacyUrl || legacyLastUrl) await deleteLegacyKeys();
  const pendingToken = parsed.meta.pendingBaseUrl
    ? ((await SecureStore.getItemAsync(SERVERS_STORE_KEYS.pendingToken)) ?? null)
    : null;
  return {
    ...parsed,
    activeServerId: active && parsed.servers[active] ? active : null,
    pendingToken,
  };
}

// ---------------------------------------------------------------------------
// アクティブサーバーの変更通知
// ---------------------------------------------------------------------------

/**
 * アクティブサーバーが「別のサーバー」に変わったときのリスナー。
 * prev はそれまでデータ（キュー・キャッシュ）が属していたサーバー（初回は null）。
 */
export type ActiveServerChangeListener = (next: string, prev: string | null) => void;

const activeListeners = new Set<ActiveServerChangeListener>();

/**
 * アクティブサーバーが別のサーバーに切り替わったら呼ばれるリスナーを登録する（戻り値で解除）。
 * - 切断（activeServerId=null）では呼ばない。切断 → 別サーバーへ接続、のように間に切断を挟んでも
 *   「前にデータが属していたサーバー」と違えば呼ぶ。同じサーバーの再接続・合成 id → serverId の付け替えでは呼ばない。
 * - core はこの時点でプレイヤーのキューを消去済み（別サーバーの trackId を鳴らさないため）。
 *   アプリ側はここで React Query のキャッシュ・オフライン編集キュー等を掃除する。
 *
 * 例: `onActiveServerChange(() => queryClient.clear())`
 */
export function onActiveServerChange(listener: ActiveServerChangeListener): () => void {
  activeListeners.add(listener);
  return () => {
    activeListeners.delete(listener);
  };
}

/** 端末のデータ（キュー等）が今どのサーバーのものか。null は未確定（初回）。 */
let dataOwnerId: string | null = null;

/**
 * 端末のデータ（キュー・キャッシュ等）が今どのサーバーのものか（登録 id。未確定は null）。
 * 切断中も直前のサーバーを指す。アプリ側でキャッシュ等をサーバー別にスコープするときに使う。
 */
export function getDataOwnerId(): string | null {
  return dataOwnerId;
}

/** 合成 id → 本物の serverId への付け替え（同じサーバー）のリスナー。 */
export type ServerIdRemapListener = (from: string, to: string) => void;

const remapListeners = new Set<ServerIdRemapListener>();

/**
 * サーバー id の付け替えを購読する（戻り値で解除）。serverId を返さない旧サーバーとして合成 id で
 * 登録したサーバーが serverId を返すようになったときに呼ぶ（同じ URL の合成 id エントリを吸収したときも）。
 * 同じサーバーなので onActiveServerChange は呼ばない。id をキーに持つアプリ側のデータはここで付け替える。
 */
export function onServerIdRemap(listener: ServerIdRemapListener): () => void {
  remapListeners.add(listener);
  return () => {
    remapListeners.delete(listener);
  };
}

function notifyRemap(from: string, to: string): void {
  for (const l of [...remapListeners]) {
    try {
      l(from, to);
    } catch (e) {
      console.warn("[connection] server id remap listener failed:", e);
    }
  }
}

/**
 * サーバーを登録から削除したときのリスナー。legacyOwner はそのサーバーが serverId 無しの旧データの
 * 持ち主（legacyServerId）だったか。
 */
export type ServerRemovedListener = (id: string, legacyOwner: boolean) => void;

const removedListeners = new Set<ServerRemovedListener>();

/**
 * サーバーの登録削除（removeServer / 一覧から消す disconnect）を購読する（戻り値で解除）。
 * downloads がそのサーバーのダウンロードを消すのに使う。
 */
export function onServerRemoved(listener: ServerRemovedListener): () => void {
  removedListeners.add(listener);
  return () => {
    removedListeners.delete(listener);
  };
}

function notifyRemoved(id: string, legacyOwner: boolean): void {
  for (const l of [...removedListeners]) {
    try {
      l(id, legacyOwner);
    } catch (e) {
      console.warn("[connection] server removed listener failed:", e);
    }
  }
}

/** アクティブになったサーバーを記録し、別サーバーならキューを消してリスナーへ通知する。 */
function noteActive(id: string): void {
  if (id === dataOwnerId) return;
  const prev = dataOwnerId;
  dataOwnerId = id;
  if (prev != null) {
    // 別サーバーの trackId のキューを残さない（停止して消去）。
    try {
      usePlayer.getState().clear();
    } catch (e) {
      console.warn("[connection] clearing player on server change failed:", e);
    }
  }
  for (const l of [...activeListeners]) {
    try {
      l(id, prev);
    } catch (e) {
      console.warn("[connection] active server listener failed:", e);
    }
  }
}

// ---------------------------------------------------------------------------
// ストア
// ---------------------------------------------------------------------------

/** recheck の再入防止（モジュールスコープ）。 */
let recheckInFlight: Promise<boolean> | null = null;
/** failover の再入防止。 */
let failoverInFlight: Promise<boolean> | null = null;
/**
 * 利用者操作（hydrate / connect / switchServer / remove / disconnect）の世代。
 * 疎通確認の await 後に値が変わっていたら、後から始まった操作を優先して結果を捨てる。
 * failover は増やさない（利用者の操作を自動切替で打ち消さない）。
 */
let opGen = 0;

/**
 * 登録（servers / トークン / アクティブ）を書き換える操作の直列化キュー。commit / removeServer / disconnect /
 * renameServer / 接続失敗の退避はすべてこれを通し、ロックを取ってから get() で最新の一覧を読み直して書く
 * （書き込みの await 中に別の操作が古い一覧で上書きして、消したサーバーを復活させる等を防ぐ）。
 * ロックの中から別のロック付き操作を await しないこと（デッドロックする）。
 */
let registryQueue: Promise<void> = Promise.resolve();

function withRegistryLock<T>(fn: () => Promise<T>): Promise<T> {
  const run = registryQueue.then(fn, fn);
  registryQueue = run.then(
    () => undefined,
    () => undefined,
  );
  return run;
}

/** 登録の削除の通し番号と、id ごとの削除時点。始まった後に対象が削除された commit を捨てるのに使う。 */
let removalSeq = 0;
const removedAtSeq = new Map<string, number>();

function markRemoved(id: string): void {
  removedAtSeq.set(id, ++removalSeq);
}

function removedSince(id: string | null, since: number): boolean {
  return id != null && (removedAtSeq.get(id) ?? -1) > since;
}

/** connect の世代（後から始まった connect・他の操作が状態を書き換えたかの判定用）。 */
let connectSeq = 0;

/** 削除したサーバーが端末のデータ（キュー）の持ち主なら、キューを消す（そのダウンロードも消えるため）。 */
function clearPlayerIfOwnedBy(id: string): void {
  if (dataOwnerId !== id) return;
  try {
    usePlayer.getState().clear();
  } catch (e) {
    console.warn("[connection] clearing player on server removal failed:", e);
  }
}

/** API 成功で lastOkAt を更新する最小間隔（毎リクエストで再描画しないため）。 */
const LAST_OK_THROTTLE_MS = 5000;

/** 疎通確認の結果（1 サーバー分）。 */
type ProbeOutcome =
  | {
      id: string;
      ok: true;
      /** 今回つなぐ URL（commit がそのサーバーの既知のアドレスの先頭へ動かす）。 */
      url: string;
      token: string | null;
      health: Health;
    }
  | { id: string; ok: false; error: unknown; mismatch: boolean };

/** テスト用: ストアとモジュール内の状態を初期化する。 */
export function resetConnection(): void {
  meta = { lastServerId: null, pendingBaseUrl: null };
  legacyCutoff = null;
  tokenCache.clear();
  dataOwnerId = null;
  // リスナー（onActiveServerChange / onServerIdRemap）は呼び出し側が解除する。
  recheckInFlight = null;
  failoverInFlight = null;
  registryQueue = Promise.resolve();
  removalSeq = 0;
  removedAtSeq.clear();
  opGen++;
  useConnection.setState({
    baseUrl: null,
    token: null,
    status: "idle",
    error: null,
    errorKind: null,
    client: null,
    serverId: null,
    hydrated: false,
    checking: false,
    lastOkAt: null,
    lastBaseUrl: null,
    lastToken: null,
    servers: {},
    activeServerId: null,
    switchingTo: null,
    discovered: [],
    legacyServerId: null,
  });
}

export const useConnection = create<ConnectionState>((set, get) => {
  /** ストアへ失敗を通知する client を作る（probe 用の client とは別）。 */
  const makeClient = (baseUrl: string, token: string | null) =>
    new ApiClient({
      baseUrl,
      token,
      onError: (e) => get().reportError(e),
      // 「最終接続」= 最後に通信が成功した時刻（health に限らず全 API の成功で更新）。
      onSuccess: () => {
        const cur = get();
        if (cur.baseUrl !== baseUrl || cur.token !== token) return;
        const now = Date.now();
        if (cur.lastOkAt == null || now - cur.lastOkAt >= LAST_OK_THROTTLE_MS) set({ lastOkAt: now });
      },
    });

  const failState = (e: unknown) => ({
    status: "error" as const,
    error: describeApiError(e),
    errorKind: classifyApiError(e),
    client: null,
  });
  const mismatchState = () => ({
    status: "error" as const,
    error: MISMATCH_MESSAGE,
    // 「登録したサーバーには届いていない」のでオフライン扱い（ダウンロード済みで聴ける・自動切替の対象）。
    errorKind: "network" as const,
    client: null,
  });
  const outcomeFailState = (o: Extract<ProbeOutcome, { ok: false }>) =>
    o.mismatch ? mismatchState() : failState(o.error);

  const persist = (servers: Record<string, ServerEntry>, legacyServerId = get().legacyServerId) =>
    writeRegistry(servers, meta, legacyServerId);

  /** mDNS で見つかった、このサーバーのアドレス候補（既知のアドレスを除く）。 */
  const altUrlsFor = (entry: ServerEntry): string[] => {
    const { servers, discovered } = get();
    if (discovered.length === 0) return [];
    const match = matchDiscovered(servers, discovered);
    // TXT の serverId が登録 id と一致した候補だけを代替 URL にする。serverId を出さない候補は
    // 誰か分からないので叩かない（health はトークン必須で、未確認の相手＝LAN 上の偽装広告に
    // このサーバーのトークンを送ることになるため。新しいサーバーは TXT に serverId を出す）。
    const known = serverUrls(entry);
    const urls = (match.known[entry.id] ?? []).filter((u) => !known.includes(u));
    return urls.slice(0, MAX_ALT_URLS);
  };

  /**
   * 1 サーバーを既知のアドレス全部（最後につながった順）＋ mDNS の候補で並行して疎通確認する。このサーバーだと
   * 確かめられた最初の応答で決め、残りは打ち切る（届かない URL のタイムアウトを待たない）。
   * 先頭（最後につながった URL）以外が先に応答しても、先頭が PRIMARY_GRACE_MS 以内に応答すれば先頭を使う。
   * どの URL で決めても登録からは何も消さない（commit がつながった URL を先頭へ動かすだけ）。
   */
  const probeServer = async (
    entry: ServerEntry,
    withAlts: boolean,
    /** 今の接続（recheck）。その URL を先頭として一緒に確かめ、トークンもその接続のものを使う。 */
    session?: { url: string; token: string | null },
  ): Promise<ProbeOutcome> => {
    const token = session ? session.token : await readToken(entry.id);
    const known = session
      ? [session.url, ...serverUrls(entry).filter((u) => u !== session.url)]
      : serverUrls(entry);
    // mDNS の候補は TXT の serverId がこのサーバーと一致したものだけ（altUrlsFor）。
    const urls = [...known, ...(withAlts ? altUrlsFor(entry).filter((u) => !known.includes(u)) : [])];
    const controller = new AbortController();
    return new Promise<ProbeOutcome>((resolve) => {
      let done = false;
      let pending = urls.length;
      let primary: { health: Health | null; error: unknown } | null = null;
      let firstError: unknown = null;
      let otherServerAnswered = false;
      /** このサーバーのものと確かめられた 401 等（再ペアリングが要る）。 */
      let ownAuthError: unknown = null;
      let altWin: { url: string; health: Health } | null = null;
      let grace: ReturnType<typeof setTimeout> | null = null;
      const finish = (o: ProbeOutcome) => {
        if (done) return;
        done = true;
        if (grace) clearTimeout(grace);
        controller.abort();
        resolve(o);
      };
      const ok = (url: string, health: Health): ProbeOutcome => ({ id: entry.id, ok: true, url, token, health });
      const settleAll = () => {
        if (altWin) {
          finish(ok(altWin.url, altWin.health));
          return;
        }
        finish({
          id: entry.id,
          ok: false,
          // このサーバーの 401 は届かないことより優先する（再ペアリングを促す）。
          error: ownAuthError ?? primary?.error ?? firstError,
          // どこかで別のサーバーが答えた（IP の再割当て等）。届いてはいるがこのサーバーではない。
          mismatch: ownAuthError == null && otherServerAnswered,
        });
      };
      urls.forEach((url, i) => {
        probe(url, token, controller.signal)
          .then(
            (health) => ({ health: health as Health | null, error: null as unknown }),
            (error: unknown) => ({ health: null as Health | null, error }),
          )
          .then((r) => {
            if (done) return;
            const matched = r.health != null && sameServer(entry.id, serverIdOf(r.health));
            if (r.health != null && !matched) otherServerAnswered = true;
            if (r.error instanceof ApiError && classifyApiError(r.error) === "unauthorized") {
              // 401。断ったのがこのサーバーか: 応答の serverId（新しいデスクトップ）で分かればそれで決め、
              // 分からなければ先頭のアドレスか mDNS の候補（TXT の serverId が一致）からのものだけ信じる
              // （他の既知のアドレスには、もう別の Crateforge がいるかもしれない）。
              const by = r.error.serverId;
              if (by != null && !sameServer(entry.id, by)) otherServerAnswered = true;
              else if (ownAuthError == null && (by != null || i === 0 || i >= known.length)) ownAuthError = r.error;
            } else if (r.error != null && firstError == null) {
              firstError = r.error;
            }
            if (i === 0) {
              primary = r;
              if (matched && r.health) {
                finish(ok(url, r.health));
                return;
              }
              // 先頭が外れた。先に応答していた他の URL があればそれで決める。
              if (altWin) {
                finish(ok(altWin.url, altWin.health));
                return;
              }
            } else if (matched && r.health && !altWin) {
              // 先頭が既に外れていれば待たない。
              if (primary) {
                finish(ok(url, r.health));
                return;
              }
              altWin = { url, health: r.health };
              const win = altWin;
              grace = setTimeout(() => finish(ok(win.url, win.health)), PRIMARY_GRACE_MS);
            }
            pending -= 1;
            if (pending === 0) settleAll();
          });
      });
    });
  };

  /**
   * 疎通確認できた接続先を登録してアクティブにする（connect / switch / failover / hydrate / recheck 共通）。
   * - health の serverId で既存エントリと突き合わせる（同じ serverId なら URL が変わっても同じサーバー）。
   * - fromId が合成 id で serverId が分かったら付け替える（同じ URL の合成 id エントリも吸収する）。
   * - トークンは対象サーバーの分だけ書く（他サーバーのトークンは触らない）。
   * - つながった URL（baseUrl）を、ロックの中で読み直した最新のエントリの既知のアドレスに足して先頭へ動かす
   *   （他のアドレスは消さない。遅いだけの VPN の URL も、今のネットワークから届かない URL も残る）。
   * - 登録のロックを取ってから最新の一覧で組み立てる。ロック待ちの間に呼び出し元の操作が古くなった（isStale）、
   *   または操作の開始（since）より後に対象のサーバーが削除されたら何も書かずに false を返す。
   * 書き込み順は「トークン → アクティブ → servers JSON → 吸収した旧 id のトークン削除」。
   */
  const commit = (args: {
    baseUrl: string;
    token: string | null;
    health: Health;
    fromId: string | null;
    /**
     * 利用者が入力・選択した URL か（connect / addServer）。mDNS の候補（TXT の serverId が一致）でなければ
     * 利用者のアドレスとして固定し、mDNS で覚えたアドレスの上限で外れないようにする。
     */
    manual?: boolean;
    /** 呼び出し元の操作が始まった時点の removalSeq（省略時は commit の呼び出し時点）。 */
    since?: number;
    /** ロックを取った後に呼ぶ。true なら呼び出し元の操作は追い越されている。 */
    isStale?: () => boolean;
  }): Promise<boolean> => {
    const since = args.since ?? removalSeq;
    return withRegistryLock(() => commitLocked(args, since));
  };

  const commitLocked = async (
    args: Parameters<typeof commit>[0],
    since: number,
  ): Promise<boolean> => {
    const { baseUrl, token, health, fromId } = args;
    const realId = serverIdOf(health);
    const targetId = realId ?? fromId ?? syntheticServerId(baseUrl);
    if (args.isStale?.() || removedSince(fromId, since) || removedSince(targetId, since)) return false;
    const cur = get();
    const absorbed = new Set<string>();
    if (fromId && fromId !== targetId) absorbed.add(fromId);
    if (realId) {
      for (const e of Object.values(cur.servers)) {
        if (e.id !== targetId && isSyntheticServerId(e.id) && serverUrls(e).includes(baseUrl)) {
          absorbed.add(e.id);
        }
      }
    }
    const absorbedEntries = [...absorbed].map((id) => cur.servers[id]).filter((e): e is ServerEntry => !!e);
    const base = cur.servers[targetId] ?? absorbedEntries[0] ?? null;
    const now = Date.now();
    // 既知のアドレスは足すだけ（吸収した合成 id のアドレスも引き継ぐ）。つながった URL を先頭へ。
    const knownUrls: string[] = [];
    const knownPinned: string[] = [];
    for (const e of [base, ...absorbedEntries]) {
      if (!e) continue;
      for (const u of serverUrls(e)) if (!knownUrls.includes(u)) knownUrls.push(u);
      for (const u of serverPinnedUrls(e)) if (!knownPinned.includes(u)) knownPinned.push(u);
    }
    const fromMdns = cur.discovered.some((c) => c.serverId === targetId && c.baseUrl === baseUrl);
    const { urls, pinnedUrls } = rememberServerUrl(knownUrls, knownPinned, baseUrl, !!args.manual && !fromMdns);
    const entry: ServerEntry = {
      id: targetId,
      name: healthName(health) ?? base?.name ?? null,
      alias: base?.alias ?? absorbedEntries.find((e) => e.alias)?.alias ?? null,
      baseUrl,
      urls,
      pinnedUrls,
      hasToken: !!token,
      lastConnectedAt: now,
      addedAt: Math.min(base?.addedAt ?? now, ...absorbedEntries.map((e) => e.addedAt)),
    };
    const servers = { ...cur.servers, [targetId]: entry };
    for (const id of absorbed) delete servers[id];
    const remap = (id: string | null) => (id != null && absorbed.has(id) ? targetId : id);
    const legacyServerId = remap(cur.legacyServerId);
    meta = { lastServerId: null, pendingBaseUrl: null };

    await writeToken(targetId, token);
    await writeActive(targetId);
    await writeRegistry(servers, meta, legacyServerId);
    for (const id of absorbed) await deleteToken(id);
    await SecureStore.deleteItemAsync(SERVERS_STORE_KEYS.pendingToken);

    // 付け替え（同じサーバー）ではデータの持ち主を変えない。
    if (dataOwnerId != null && absorbed.has(dataOwnerId)) dataOwnerId = targetId;
    const keepClient =
      cur.client && cur.client.baseUrl === baseUrl && cur.client.token === token ? cur.client : null;
    set({
      servers,
      activeServerId: targetId,
      legacyServerId,
      baseUrl,
      token,
      client: keepClient ?? makeClient(baseUrl, token),
      serverId: realId,
      status: "connected",
      error: null,
      errorKind: null,
      lastOkAt: now,
      lastBaseUrl: null,
      lastToken: null,
      switchingTo: cur.switchingTo === fromId || cur.switchingTo === targetId ? null : cur.switchingTo,
    });
    for (const id of absorbed) notifyRemap(id, targetId);
    noteActive(targetId);
    return true;
  };

  /**
   * 自動で別サーバーへ移ってはいけないか（再生中、または一時停止中でもキューがある）。
   * 移るとキューが消えるので、手動切替の確認（confirmQueueLoss）と同じく自動では移らない。
   */
  const holdsQueue = () => {
    const p = usePlayer.getState();
    return p.isPlaying || p.queue.length > 0;
  };

  /**
   * hydrate が後発の利用者操作に追い越されたときの後始末。アクティブがまだ同じで hydrate が立てた
   * "connecting" のまま残っていれば（後発の操作が失敗した・アクティブ以外を消しただけ等）、
   * hydrate 自身のアクティブの確認結果で状態を戻す（"connecting" のまま止まって監視も止まるのを防ぐ）。
   */
  const settleSupersededHydrate = async (active: ServerEntry, res: ProbeOutcome | null, since: number) => {
    // 追い越した削除・切断の書き込みが終わってから（ロックを取ってから）確かめる。
    const stale = () => {
      const cur = get();
      return (
        cur.activeServerId !== active.id ||
        !cur.servers[active.id] ||
        cur.status !== "connecting" ||
        cur.baseUrl !== active.baseUrl
      );
    };
    if (res?.ok) {
      await commit({
        baseUrl: res.url,
        token: res.token,
        health: res.health,
        fromId: active.id,
        since,
        isStale: stale,
      });
      return;
    }
    await withRegistryLock(async () => {
      if (!stale()) set(res ? outcomeFailState(res) : { status: "idle" as const });
    });
  };

  /** removeServer の本体（登録のロックの中で呼ぶ）。 */
  const removeServerLocked = async (id: string): Promise<void> => {
    const cur = get();
    if (!cur.servers[id]) return;
    const servers = { ...cur.servers };
    delete servers[id];
    const wasActive = cur.activeServerId === id;
    // そのサーバーのキュー（ダウンロードも消える）を残さない。
    clearPlayerIfOwnedBy(id);
    if (meta.lastServerId === id) meta = { ...meta, lastServerId: null };
    // 旧ダウンロードの採用先が消えたら、最初に serverId が分かったサーバーへ採用させる（ネイティブと同じ）。
    const legacyOwner = cur.legacyServerId === id;
    const legacyServerId = legacyOwner ? null : cur.legacyServerId;
    if (wasActive) await writeActive(null);
    await persist(servers, legacyServerId);
    await deleteToken(id);
    // そのサーバーのダウンロード等を消す（downloads が購読）。
    notifyRemoved(id, legacyOwner);
    if (wasActive) {
      // 別サーバーへ自動では繋がない: 削除は「このサーバーをやめる」操作で、勝手に別サーバーへ繋ぐと
      // キューが消える・意図しないライブラリが出るため。接続先は一覧から選んでもらう。
      set({
        servers,
        legacyServerId,
        activeServerId: null,
        baseUrl: null,
        token: null,
        client: null,
        serverId: null,
        status: "idle",
        error: null,
        errorKind: null,
        checking: false,
        lastOkAt: null,
        switchingTo: null,
      });
    } else {
      set({ servers, legacyServerId, switchingTo: cur.switchingTo === id ? null : cur.switchingTo });
    }
  };

  /** 届いたサーバーの中から自動選択の対象を選ぶ（unauthorized・別サーバー応答は ok にならない）。 */
  const pickReachable = (outcomes: ProbeOutcome[], exclude: string | null) => {
    const servers = get().servers;
    const ok = outcomes.filter(
      (o): o is Extract<ProbeOutcome, { ok: true }> => o.ok && o.id !== exclude && !!servers[o.id],
    );
    const best = pickPreferredServer(ok.map((o) => ({ ...servers[o.id], outcome: o })));
    return best?.outcome ?? null;
  };

  return {
    baseUrl: null,
    token: null,
    status: "idle",
    error: null,
    errorKind: null,
    client: null,
    serverId: null,
    hydrated: false,
    checking: false,
    lastOkAt: null,
    lastBaseUrl: null,
    lastToken: null,
    servers: {},
    activeServerId: null,
    switchingTo: null,
    discovered: [],
    legacyServerId: null,

    hydrate: async () => {
      const gen = ++opGen;
      const since = removalSeq;
      const isStale = () => gen !== opGen;
      let activeEntry: ServerEntry | null = null;
      try {
        const reg = await loadRegistry();
        if (gen !== opGen) return;
        meta = reg.meta;
        const active = reg.activeServerId ? reg.servers[reg.activeServerId] : null;
        // キュー等は前回のアクティブ（切断中なら直近に外したサーバー）のもの。
        dataOwnerId = active?.id ?? reg.meta.lastServerId;
        set({ servers: reg.servers, activeServerId: active?.id ?? null, legacyServerId: reg.legacyServerId });

        if (!active) {
          // 明示的に切断した状態（または未登録）。自動接続しない。
          let lastBaseUrl: string | null = null;
          let lastToken: string | null = null;
          if (reg.meta.pendingBaseUrl) {
            lastBaseUrl = reg.meta.pendingBaseUrl;
            lastToken = reg.pendingToken;
          } else if (reg.meta.lastServerId) {
            const last = reg.servers[reg.meta.lastServerId];
            lastBaseUrl = last.baseUrl;
            lastToken = last.hasToken ? await readToken(last.id) : null;
          }
          set({ status: "idle", hydrated: true, lastBaseUrl, lastToken });
          return;
        }

        const token = await readToken(active.id);
        if (gen !== opGen) return;
        activeEntry = active;
        set({ baseUrl: active.baseUrl, token, status: "connecting", error: null, errorKind: null });
        // 他の登録サーバーも並行して確かめておく（アクティブが届かないときの自動切替を待たせない）。
        const others = Object.values(reg.servers).filter((e) => e.id !== active.id);
        const otherProbes =
          others.length > 0
            ? Promise.all(others.map((e) => probeServer(e, true))).catch((): ProbeOutcome[] => [])
            : null;
        const res = await probeServer(active, true);
        if (gen !== opGen) {
          await settleSupersededHydrate(active, res, since);
          return;
        }
        if (res.ok) {
          const ok = await commit({
            baseUrl: res.url,
            token: res.token,
            health: res.health,
            fromId: active.id,
            since,
            isStale,
          });
          if (!ok) await settleSupersededHydrate(active, res, since);
          set({ hydrated: true });
          return;
        }
        if (!res.mismatch && !isConnectivityError(res.error)) {
          // unauthorized 等は自動で他へ移らない（トークン再入力を促す）。
          set({ ...failState(res.error), hydrated: true });
          return;
        }
        // キューがある（再生中・一時停止中）ときは別サーバーへ自動で移らない（failover と同じ）。
        const best = otherProbes && !holdsQueue() ? pickReachable(await otherProbes, active.id) : null;
        if (gen !== opGen) {
          await settleSupersededHydrate(active, res, since);
          return;
        }
        if (best && !holdsQueue()) {
          const ok = await commit({
            baseUrl: best.url,
            token: best.token,
            health: best.health,
            fromId: best.id,
            since,
            isStale,
          });
          if (!ok) await settleSupersededHydrate(active, res, since);
          set({ hydrated: true });
          return;
        }
        // 全滅: 情報は保持し再接続を促す（オフライン）。
        set({ ...outcomeFailState(res), hydrated: true });
      } catch (e) {
        // SecureStore 自体の失敗（web 等）でも起動を止めない。
        console.warn("[connection] hydrate failed:", e);
        const cur = get();
        const mine =
          gen === opGen ||
          (activeEntry != null && cur.activeServerId === activeEntry.id && cur.baseUrl === activeEntry.baseUrl);
        if (mine && cur.status === "connecting") set({ status: "idle" });
      } finally {
        if (!get().hydrated) set({ hydrated: true });
      }
    },

    connect: async (rawUrl, token) => {
      const baseUrl = normalizeBaseUrl(rawUrl);
      if (baseUrl === "") {
        set({ status: "error", error: "URL を入力してください", errorKind: null });
        return false;
      }
      const gen = ++opGen;
      const since = removalSeq;
      const mine = ++connectSeq;
      // 状態がまだこの connect の "connecting" のままか。他の操作（opGen を進める）に追い越されても、
      // 誰も状態を書き換えていなければ自分の結果で確定する（"connecting" のまま止まらない）。
      const owns = () => {
        const c = get();
        return (
          connectSeq === mine &&
          c.status === "connecting" &&
          c.activeServerId == null &&
          c.baseUrl === baseUrl &&
          c.token === token
        );
      };
      const superseded = () => gen !== opGen && !owns();
      // 接続先が変わり得るので serverId は確認し直すまで不明に戻す。
      // 新しい入力の確認中はアクティブを外す（保存済みのアクティブは成功するまで書き換えない
      // ＝失敗しても再起動すれば前のサーバーに自動再接続する。従来どおり）。
      set({
        status: "connecting",
        error: null,
        errorKind: null,
        baseUrl,
        token,
        serverId: null,
        activeServerId: null,
        client: null,
      });
      try {
        const health = await probe(baseUrl, token);
        if (superseded()) return false;
        const ok = await commit({ baseUrl, token, health, fromId: null, manual: true, since, isStale: superseded });
        // 書けなかった（接続先がその間に削除された等）のに "connecting" のままなら、中断として戻す。
        if (!ok && owns()) set({ status: "error", error: "別の操作で中断しました", errorKind: null, client: null });
        return ok;
      } catch (e) {
        if (superseded()) return false;
        // 失敗しても入力した接続先は退避して残す（再起動後も接続画面に入力済みで出す。round-3 N3）。
        // 登録・自動再接続の対象にはしない。接続が成功したら commit が消す。
        set({ ...failState(e), lastBaseUrl: baseUrl, lastToken: token });
        try {
          await withRegistryLock(async () => {
            // 後から別の connect が始まった・他の操作で状態が変わったら退避しない。
            if (connectSeq !== mine || get().baseUrl !== baseUrl || get().activeServerId != null) return;
            meta = { ...meta, pendingBaseUrl: baseUrl };
            await Promise.all([
              persist(get().servers),
              token
                ? SecureStore.setItemAsync(SERVERS_STORE_KEYS.pendingToken, token)
                : SecureStore.deleteItemAsync(SERVERS_STORE_KEYS.pendingToken),
            ]);
          });
        } catch (persistError) {
          console.warn("[connection] remember failed target failed:", persistError);
        }
        return false;
      }
    },

    addServer: async (rawUrl, token) => {
      const baseUrl = normalizeBaseUrl(rawUrl);
      if (baseUrl === "") return { ok: false, error: "URL を入力してください", errorKind: null };
      const gen = ++opGen;
      const since = removalSeq;
      let health: Health;
      try {
        health = await probe(baseUrl, token);
      } catch (e) {
        // 今の接続はそのまま。退避も再試行もしない（結果だけ返す）。
        return { ok: false, error: describeApiError(e), errorKind: classifyApiError(e) };
      }
      if (gen !== opGen) return { ok: false, error: "別の操作で中断しました", errorKind: null };
      try {
        const ok = await commit({ baseUrl, token, health, fromId: null, manual: true, since, isStale: () => gen !== opGen });
        if (!ok) return { ok: false, error: "別の操作で中断しました", errorKind: null };
      } catch (e) {
        console.warn("[connection] addServer persist failed:", e);
        return { ok: false, error: describeApiError(e), errorKind: classifyApiError(e) };
      }
      return { ok: true };
    },

    switchServer: async (id) => {
      const entry = get().servers[id];
      if (!entry) return { ok: false, error: "サーバーが見つかりません", errorKind: null };
      if (get().activeServerId === id && get().status === "connected") return { ok: true };
      const gen = ++opGen;
      const since = removalSeq;
      set({ switchingTo: id });
      let res: ProbeOutcome;
      try {
        res = await probeServer(entry, true);
      } catch (e) {
        res = { id, ok: false, error: e, mismatch: false };
      }
      if (gen !== opGen) {
        if (get().switchingTo === id) set({ switchingTo: null });
        return { ok: false, error: "別の操作で中断しました", errorKind: null };
      }
      if (!res.ok) {
        // 元のサーバーに留まる（状態は変えない）。
        set({ switchingTo: null });
        return res.mismatch
          ? { ok: false, error: MISMATCH_MESSAGE, errorKind: "network" }
          : { ok: false, error: describeApiError(res.error), errorKind: classifyApiError(res.error) };
      }
      try {
        const ok = await commit({
          baseUrl: res.url,
          token: res.token,
          health: res.health,
          fromId: id,
          since,
          isStale: () => gen !== opGen,
        });
        if (!ok) {
          if (get().switchingTo === id) set({ switchingTo: null });
          return { ok: false, error: "別の操作で中断しました", errorKind: null };
        }
      } catch (e) {
        console.warn("[connection] switchServer persist failed:", e);
        set({ switchingTo: null });
        return { ok: false, error: describeApiError(e), errorKind: classifyApiError(e) };
      }
      return { ok: true };
    },

    removeServer: async (id) => {
      const cur = get();
      if (!cur.servers[id]) return;
      // アクティブ（または切替先）を消すなら進行中の操作を無効にする。それ以外のサーバーの削除は今の接続を
      // 変えないので進行中の操作は止めず、そのサーバーへの commit だけを削除の印で捨てる。
      if (cur.activeServerId === id || cur.switchingTo === id) opGen++;
      markRemoved(id);
      await withRegistryLock(() => removeServerLocked(id));
    },

    renameServer: (id, alias) =>
      withRegistryLock(async () => {
        const cur = get().servers[id];
        if (!cur) return;
        // サーバー名と同じ（変更なしで保存した）なら別名にしない（サーバー側の名前変更に追従させる）。
        const trimmed = alias?.trim() ?? "";
        const next = trimmed !== "" && trimmed !== cur.name ? trimmed : null;
        if (next === cur.alias) return;
        const servers = { ...get().servers, [id]: { ...cur, alias: next } };
        set({ servers });
        await persist(servers);
      }),

    forgetServerUrl: (id, url) =>
      withRegistryLock(async () => {
        const cur = get().servers[id];
        if (!cur) return;
        const urls = serverUrls(cur).filter((u) => u !== url);
        if (urls.length === 0 || urls.length === serverUrls(cur).length) return;
        const pinnedUrls = serverPinnedUrls(cur).filter((u) => u !== url);
        const servers = { ...get().servers, [id]: { ...cur, baseUrl: urls[0], urls, pinnedUrls } };
        set({ servers });
        await persist(servers);
      }),

    disconnect: (opts) => {
      opGen++;
      // 一覧から消す切断なら、ロック待ちの commit がそのサーバーを書き戻さないよう先に印を付ける。
      const pre = get().activeServerId;
      if (pre && !opts?.keepUrl) markRemoved(pre);
      return withRegistryLock(async () => {
        const cur = get();
        const id = cur.activeServerId;
        const entry = id ? cur.servers[id] : null;
        const keepUrl = !!opts?.keepUrl && !!cur.baseUrl;
        const keepToken = keepUrl && !!opts?.keepToken && !!cur.token;
        const servers = { ...cur.servers };
        let legacyServerId = cur.legacyServerId;
        let removedId: string | null = null;
        const legacyOwner = id != null && cur.legacyServerId === id;
        if (entry && id) {
          if (!keepUrl) {
            removedId = id;
            markRemoved(id);
            // 既定: 一覧からもトークンごと消す（従来の「接続先を破棄」）。
            delete servers[id];
            if (legacyServerId === id) legacyServerId = null;
            meta = { lastServerId: null, pendingBaseUrl: null };
          } else {
            servers[id] = { ...entry, hasToken: keepToken };
            meta = { lastServerId: id, pendingBaseUrl: null };
          }
        } else {
          // 登録前の入力（接続失敗の再試行中）を切断: 入力値だけを退避として扱う。
          meta = { lastServerId: null, pendingBaseUrl: keepUrl ? cur.baseUrl : null };
        }
        await writeActive(null);
        await writeRegistry(servers, meta, legacyServerId);
        if (entry && id) {
          if (!keepToken) await deleteToken(id);
          await SecureStore.deleteItemAsync(SERVERS_STORE_KEYS.pendingToken);
        } else if (keepToken) {
          await SecureStore.setItemAsync(SERVERS_STORE_KEYS.pendingToken, cur.token as string);
        } else {
          await SecureStore.deleteItemAsync(SERVERS_STORE_KEYS.pendingToken);
        }
        set({
          servers,
          legacyServerId,
          activeServerId: null,
          baseUrl: null,
          token: null,
          // 今つないでいる URL は代替 URL（mDNS）のことがあるので、登録済みなら登録 URL を残す。
          lastBaseUrl: keepUrl ? (entry?.baseUrl ?? cur.baseUrl) : null,
          lastToken: keepToken ? cur.token : null,
          client: null,
          serverId: null,
          status: "idle",
          error: null,
          errorKind: null,
          checking: false,
          lastOkAt: null,
          switchingTo: null,
        });
        if (removedId) {
          // 一覧から消したサーバーのキュー・ダウンロードを残さない。
          clearPlayerIfOwnedBy(removedId);
          notifyRemoved(removedId, legacyOwner);
        }
      });
    },

    recheck: (opts) => {
      if (recheckInFlight) return recheckInFlight;
      const { baseUrl, token, activeServerId } = get();
      if (!baseUrl) return Promise.resolve(false);
      const silent = !!opts?.silent;
      const since = removalSeq;
      // 接続先（URL・トークン・アクティブ）が変わったかだけを見る（opGen は見ない: 失敗した追加・切替や
      // 別サーバーの削除のような、今の接続を変えない操作で結果を捨てない。削除は commit が確かめる）。
      const changed = () => {
        const cur = get();
        return cur.baseUrl !== baseUrl || cur.token !== token || cur.activeServerId !== activeServerId;
      };
      const run = async (): Promise<boolean> => {
        if (!silent) set({ checking: true });
        try {
          const entry0 = activeServerId ? get().servers[activeServerId] : null;
          let url = baseUrl;
          let tok = token;
          let health: Health;
          if (entry0) {
            // 今の URL を先頭に、既知のアドレス全部と mDNS の候補を一度に確かめる（今の URL が届けば猶予内に
            // それで決まる。届かない・別のサーバーがいる・401 でも、別のアドレスで戻る）。全部並行なので、
            // 全部届かなくても 1 回のタイムアウト（PROBE_TIMEOUT_MS）で決まる。
            const res = await probeServer(entry0, true, { url: baseUrl, token });
            if (changed()) return false;
            if (!res.ok) {
              set(outcomeFailState(res));
              return false;
            }
            url = res.url;
            tok = res.token;
            health = res.health;
          } else {
            health = await probe(baseUrl, token);
          }
          // 確認中に切断/別ホストへ接続し直された場合は結果を捨てる。
          if (changed()) return false;
          const cur = get();
          const entry = activeServerId ? cur.servers[activeServerId] : null;
          const realId = serverIdOf(health);
          if (entry && !sameServer(entry.id, realId)) {
            set(mismatchState());
            return false;
          }
          // 未登録（接続画面での connect が失敗 → オフライン再試行で復帰。round-2 M5）・復帰直後・
          // 名前/id が変わったときだけ保存する（定期的な死活監視では書き直さない）。
          // 今の URL は既知のアドレスに足して先頭へ動かすだけ（他のアドレスは消さない）。
          const needsCommit =
            !entry ||
            url !== baseUrl ||
            tok !== token ||
            cur.status !== "connected" ||
            (realId != null && realId !== entry.id) ||
            (healthName(health) != null && healthName(health) !== entry.name);
          if (needsCommit) {
            try {
              const ok = await commit({
                baseUrl: url,
                token: tok,
                health,
                fromId: activeServerId,
                since,
                isStale: changed,
              });
              return ok;
            } catch (e) {
              // 保存に失敗しても今回の接続は使える（次の復帰時に保存し直す）。
              console.warn("[connection] persist on recheck failed:", e);
              if (changed()) return false;
            }
          }
          // 既に接続済みなら client を作り直さない（全画面の再取得を避ける）。
          set({
            baseUrl: url,
            token: tok,
            client: cur.client && url === baseUrl && tok === token ? cur.client : makeClient(url, tok),
            serverId: realId,
            lastBaseUrl: null,
            lastToken: null,
            status: "connected",
            error: null,
            errorKind: null,
            lastOkAt: Date.now(),
          });
          return true;
        } catch (e) {
          if (changed()) return false;
          set(failState(e));
          return false;
        } finally {
          if (!silent) set({ checking: false });
        }
      };
      recheckInFlight = run().finally(() => {
        recheckInFlight = null;
      });
      return recheckInFlight;
    },

    failover: () => {
      if (failoverInFlight) return failoverInFlight;
      const run = async (): Promise<boolean> => {
        const s = get();
        const activeId = s.activeServerId;
        if (!s.hydrated || !activeId || !selectIsOffline(s) || s.switchingTo != null) return false;
        // キューがある（再生中・一時停止中）ときは別サーバーへは移らない（キューが消える。手動切替の確認と同じ）。
        // アクティブ自身（mDNS の代替 URL）への復帰は同じサーバーなので試す。
        const keepQueue = holdsQueue();
        const gen = opGen;
        const since = removalSeq;
        const entries = Object.values(s.servers).filter((e) => !keepQueue || e.id === activeId);
        const outcomes = await Promise.all(entries.map((e) => probeServer(e, true)));
        const cur = get();
        if (gen !== opGen || cur.activeServerId !== activeId || !selectIsOffline(cur) || cur.switchingTo != null) {
          return false;
        }
        // アクティブが（mDNS の代替 URL などで）届いたならそのまま復帰する。
        const self = outcomes.find((o) => o.id === activeId);
        const target = self?.ok ? self : holdsQueue() ? null : pickReachable(outcomes, activeId);
        if (!target || !target.ok) return false;
        return commit({
          baseUrl: target.url,
          token: target.token,
          health: target.health,
          fromId: target.id,
          since,
          isStale: () => {
            const c = get();
            return gen !== opGen || c.activeServerId !== activeId || !selectIsOffline(c) || c.switchingTo != null;
          },
        });
      };
      failoverInFlight = run()
        .catch((e: unknown) => {
          console.warn("[connection] failover failed:", e);
          return false;
        })
        .finally(() => {
          failoverInFlight = null;
        });
      return failoverInFlight;
    },

    reportDiscovered: (services) => {
      const discovered: DiscoveredCandidate[] = [];
      const seen = new Set<string>();
      for (const s of services) {
        const c = toDiscoveredCandidate(s);
        if (!c) continue;
        const key = `${c.serverId ?? ""}\n${c.baseUrl}`;
        if (seen.has(key)) continue;
        seen.add(key);
        discovered.push(c);
      }
      set({ discovered });
      const cur = get();
      if (selectIsOffline(cur) && cur.activeServerId) {
        void get().failover();
        return;
      }
      // 今の URL で 401 になっているが、同じサーバー（TXT の serverId が一致）が別のアドレスで見つかった:
      // 今の URL には別の Crateforge がいるかもしれないので、全アドレスで確かめ直す（同じなら 401 のまま）。
      if (cur.status === "error" && cur.errorKind === "unauthorized" && cur.activeServerId) {
        const id = cur.activeServerId;
        if (discovered.some((c) => c.serverId === id && c.baseUrl !== cur.baseUrl)) void get().recheck({ silent: true });
      }
    },

    reportError: (e) => {
      const kind = classifyApiError(e);
      if (kind === "unauthorized") {
        const cur = get();
        const by = e instanceof ApiError ? e.serverId : null;
        if (by != null && cur.activeServerId && !sameServer(cur.activeServerId, by)) {
          // 断ったのは別の Crateforge（今のアドレスが別のサーバーに渡った）。トークンの失効ではないので
          // オフライン扱いにして、他のアドレス・他のサーバーで確かめ直す。
          if (cur.status === "connected") set(mismatchState());
          void get().recheck({ silent: true });
          return;
        }
        // トークン失効/取り消し。以後の呼び出しも全部 401 になるので即座に外す。
        if (cur.status !== "error" || cur.errorKind !== "unauthorized") set(failState(e));
        return;
      }
      if (isConnectivityError(e) && get().status === "connected") {
        // 単発の失敗で即オフラインにしない。health で確かめてから遷移する。
        void get().recheck();
      }
    },
  };
});
