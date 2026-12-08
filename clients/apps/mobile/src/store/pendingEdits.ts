// オフライン中のレーティング / タグ編集キュー（zustand + SecureStore 永続化）。
// 接続復帰時に flushPending でホストへ書き戻し、真の衝突は conflicts に残す。
//
// 複数サーバー（#92）: trackId はサーバーごとの番号なので、各編集に「どのサーバーの曲か」（serverId =
// 登録 id。useConnection.activeServerId と同じ値）を記録し、そのサーバーに接続しているときだけ送る。
// - serverId が undefined の編集は #92 以前に積まれたもの。当時は単一サーバーだったので、移行元サーバー
//   （useConnection.legacyServerId）のものとみなす。legacyServerId が無い（移行元を削除した等）なら
//   どこにも送らない（別サーバーの同じ番号の曲を書き換える方が、編集が残るより害が大きいため）。
// - serverId が null の編集は持ち主が分からないもの（接続先が一度も決まっていない間に積んだ）。送らない。
// - 合成 id（serverId を返さない旧サーバー）は、そのサーバーが serverId を返すようになると core が本物の id に
//   付け替える。キューの記録も remapServerId で追従させる（serverScope.ts が onServerIdRemap で配線）。

import * as SecureStore from "expo-secure-store";
import { create } from "zustand";

import { getDataOwnerId, useConnection, useDownloads } from "@crateforge/core";

import { REVIEW_LATER_TAG } from "@/features/triage/commonTags";

const KEY_OPS = "crateforge.pendingEdits";
const KEY_CONFLICTS = "crateforge.pendingEditConflicts";

/** キューに載せる編集オペレーション。 */
export type PendingOp =
  | {
      id: string;
      kind: "rating";
      trackId: number;
      rating: number;
      baseRating: number | null;
      trackName?: string | null;
      createdAt: string;
      /** 編集した曲のサーバー（登録 id）。undefined=#92 以前の旧データ、null=不明。 */
      serverId?: string | null;
    }
  | {
      id: string;
      kind: "tag-add";
      trackId: number;
      tag: string;
      trackName?: string | null;
      createdAt: string;
      /** 編集した曲のサーバー（登録 id）。undefined=#92 以前の旧データ、null=不明。 */
      serverId?: string | null;
    }
  | {
      id: string;
      kind: "tag-remove";
      trackId: number;
      tag: string;
      trackName?: string | null;
      createdAt: string;
      /** 編集した曲のサーバー（登録 id）。undefined=#92 以前の旧データ、null=不明。 */
      serverId?: string | null;
    }
  | {
      id: string;
      kind: "review-later";
      trackId: number;
      trackName?: string | null;
      createdAt: string;
      /** 編集した曲のサーバー（登録 id）。undefined=#92 以前の旧データ、null=不明。 */
      serverId?: string | null;
    };

/** サーバ側と衝突した rating op（黙って上書きしない）。 */
export type EditConflict = {
  id: string;
  op: Extract<PendingOp, { kind: "rating" }>;
  /** 衝突検出時点のサーバ rating。 */
  serverRating: number | null;
  detectedAt: string;
};

/** serverId は省略すると enqueue が今のサーバー（currentEditOwner）を記録する。 */
export type PendingOpInput =
  | Omit<Extract<PendingOp, { kind: "rating" }>, "id" | "createdAt">
  | Omit<Extract<PendingOp, { kind: "tag-add" }>, "id" | "createdAt">
  | Omit<Extract<PendingOp, { kind: "tag-remove" }>, "id" | "createdAt">
  | Omit<Extract<PendingOp, { kind: "review-later" }>, "id" | "createdAt">;

/**
 * 編集の持ち主サーバー（送ってよい唯一のサーバー）。null ならどこにも送らない。
 * legacyServerId は useConnection の値（旧データの持ち主）。
 */
export function editOwner(op: Pick<PendingOp, "serverId">, legacyServerId: string | null): string | null {
  if (op.serverId === undefined) return legacyServerId;
  return op.serverId;
}

/** このサーバーへ送ってよい編集か（serverId が null なら常に false）。 */
export function belongsTo(
  op: Pick<PendingOp, "serverId">,
  serverId: string | null,
  legacyServerId: string | null,
): boolean {
  if (serverId == null) return false;
  return editOwner(op, legacyServerId) === serverId;
}

/**
 * いま積む編集の持ち主。アクティブ → （切断中は）その曲のダウンロードを記録したサーバー →
 * core の「データの持ち主」（直前のサーバー）の順。登録に無い・分からなければ null。
 * 切断中に見えているダウンロードが直前のサーバーの分とは限らない（スコープ外の記録・旧データ等）ので、
 * 曲の記録の serverId を優先する。
 */
export function currentEditOwner(trackId?: number): string | null {
  const s = useConnection.getState();
  if (s.activeServerId) return s.activeServerId;
  if (trackId != null) {
    const recorded = useDownloads.getState().entries[trackId]?.serverId;
    if (recorded != null) return s.servers[recorded] ? recorded : null;
  }
  const owner = getDataOwnerId();
  return owner && s.servers[owner] ? owner : null;
}

/** 同じサーバーの曲の編集か（同一曲の置き換え判定用。trackId はサーバーごとの番号）。 */
function sameOwner(a: Pick<PendingOp, "serverId">, b: Pick<PendingOp, "serverId">): boolean {
  const legacy = useConnection.getState().legacyServerId;
  return editOwner(a, legacy) === editOwner(b, legacy);
}

function newId(): string {
  return `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 9)}`;
}

function persistOps(ops: PendingOp[]): void {
  void SecureStore.setItemAsync(KEY_OPS, JSON.stringify(ops)).catch(() => {});
}

function persistConflicts(conflicts: EditConflict[]): void {
  void SecureStore.setItemAsync(KEY_CONFLICTS, JSON.stringify(conflicts)).catch(() => {});
}

function parseOps(raw: string | null): PendingOp[] {
  if (!raw) return [];
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(isPendingOp);
  } catch {
    return [];
  }
}

function parseConflicts(raw: string | null): EditConflict[] {
  if (!raw) return [];
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(isEditConflict);
  } catch {
    return [];
  }
}

function isPendingOp(v: unknown): v is PendingOp {
  if (typeof v !== "object" || v === null) return false;
  const o = v as Record<string, unknown>;
  if (typeof o.id !== "string" || typeof o.kind !== "string" || typeof o.trackId !== "number") {
    return false;
  }
  if (o.serverId !== undefined && o.serverId !== null && typeof o.serverId !== "string") return false;
  if (o.kind === "rating") {
    return typeof o.rating === "number";
  }
  if (o.kind === "tag-add" || o.kind === "tag-remove") {
    return typeof o.tag === "string";
  }
  if (o.kind === "review-later") return true;
  return false;
}

function isEditConflict(v: unknown): v is EditConflict {
  if (typeof v !== "object" || v === null) return false;
  const o = v as Record<string, unknown>;
  return typeof o.id === "string" && isPendingOp(o.op) && (o.op as PendingOp).kind === "rating";
}

export interface PendingEditsState {
  ops: PendingOp[];
  conflicts: EditConflict[];
  /** flush 実行中フラグ（再入防止）。 */
  flushing: boolean;
  hydrated: boolean;

  hydrate: () => Promise<void>;
  /** キューに追加。同一 track の rating は最新で置き換える。 */
  enqueue: (input: PendingOpInput) => PendingOp;
  remove: (id: string) => void;
  clearOps: () => void;

  /** 衝突として記録し、対応する pending op をキューから外す。 */
  markConflict: (op: Extract<PendingOp, { kind: "rating" }>, serverRating: number | null) => void;
  /** 衝突を破棄（サーバ側を採用）。 */
  dismissConflict: (id: string) => void;
  /** 衝突を解決済みとして削除（Keep mine 適用後など）。 */
  resolveConflict: (id: string) => void;
  setFlushing: (v: boolean) => void;
  /** サーバー id の付け替え（合成 id → 本物の serverId）に編集・衝突の記録を追従させる。 */
  remapServerId: (from: string, to: string) => void;
}

export const usePendingEdits = create<PendingEditsState>((set, get) => ({
  ops: [],
  conflicts: [],
  flushing: false,
  hydrated: false,

  hydrate: async () => {
    try {
      const [opsRaw, conflictsRaw] = await Promise.all([
        SecureStore.getItemAsync(KEY_OPS),
        SecureStore.getItemAsync(KEY_CONFLICTS),
      ]);
      set({
        ops: parseOps(opsRaw),
        conflicts: parseConflicts(conflictsRaw),
        hydrated: true,
      });
    } catch {
      set({ hydrated: true });
    }
  },

  enqueue: (input) => {
    const op = {
      ...input,
      serverId:
        "serverId" in input && input.serverId !== undefined ? input.serverId : currentEditOwner(input.trackId),
      id: newId(),
      createdAt: new Date().toISOString(),
    } as PendingOp;

    set((state) => {
      let next = state.ops;
      // 同一曲の rating は最新 1 件にまとめる（古い base を捨てる）。
      if (op.kind === "rating") {
        next = next.filter((o) => !(o.kind === "rating" && o.trackId === op.trackId && sameOwner(o, op)));
        // 未解決の衝突も新しい編集で上書きする意図なら衝突側も落とす（同じサーバーの曲だけ）。
        const conflicts = state.conflicts.filter(
          (c) => !(c.op.trackId === op.trackId && sameOwner(c.op, op)),
        );
        if (conflicts.length !== state.conflicts.length) {
          persistConflicts(conflicts);
          // set は一度にまとめるため下で ops と一緒に返す。
          const ops = [...next, op];
          persistOps(ops);
          return { ops, conflicts };
        }
      }
      // 同一曲・同一タグの add/remove は最新で置き換え。
      if (op.kind === "tag-add" || op.kind === "tag-remove") {
        next = next.filter(
          (o) =>
            !(
              (o.kind === "tag-add" || o.kind === "tag-remove") &&
              o.trackId === op.trackId &&
              o.tag === op.tag &&
              sameOwner(o, op)
            ),
        );
      }
      // review-later は曲ごとに 1 件。以前の版がタグメニュー経由で積んだ tag-add(review:later) も
      // 同じ内容（同期時はどちらも review:later タグの追加）なので、まとめて置き換える。
      if (op.kind === "review-later") {
        next = next.filter(
          (o) =>
            !(
              o.trackId === op.trackId &&
              sameOwner(o, op) &&
              (o.kind === "review-later" || (o.kind === "tag-add" && o.tag === REVIEW_LATER_TAG))
            ),
        );
      }
      const ops = [...next, op];
      persistOps(ops);
      return { ops };
    });

    return op;
  },

  remove: (id) => {
    set((state) => {
      const ops = state.ops.filter((o) => o.id !== id);
      persistOps(ops);
      return { ops };
    });
  },

  clearOps: () => {
    persistOps([]);
    set({ ops: [] });
  },

  markConflict: (op, serverRating) => {
    set((state) => {
      const ops = state.ops.filter((o) => o.id !== op.id);
      const conflicts = [
        ...state.conflicts.filter((c) => !(c.op.trackId === op.trackId && sameOwner(c.op, op))),
        {
          id: op.id,
          op,
          serverRating,
          detectedAt: new Date().toISOString(),
        },
      ];
      persistOps(ops);
      persistConflicts(conflicts);
      return { ops, conflicts };
    });
  },

  dismissConflict: (id) => {
    set((state) => {
      const conflicts = state.conflicts.filter((c) => c.id !== id);
      persistConflicts(conflicts);
      return { conflicts };
    });
  },

  resolveConflict: (id) => {
    get().dismissConflict(id);
  },

  setFlushing: (v) => set({ flushing: v }),

  remapServerId: (from, to) => {
    if (from === to) return;
    set((state) => {
      const hit = state.ops.some((o) => o.serverId === from) || state.conflicts.some((c) => c.op.serverId === from);
      if (!hit) return {};
      const ops = state.ops.map((o) => (o.serverId === from ? { ...o, serverId: to } : o));
      const conflicts = state.conflicts.map((c) =>
        c.op.serverId === from ? { ...c, op: { ...c.op, serverId: to } } : c,
      );
      persistOps(ops);
      persistConflicts(conflicts);
      return { ops, conflicts };
    });
  },
}));

/** キュー + 衝突の件数サマリ（Settings バナー用）。 */
export function pendingSummary(state: Pick<PendingEditsState, "ops" | "conflicts">): {
  pending: number;
  conflicts: number;
} {
  return { pending: state.ops.length, conflicts: state.conflicts.length };
}
