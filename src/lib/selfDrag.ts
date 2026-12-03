/**
 * 自己ドラッグセッション (アプリの曲を OS ドラッグしている間の状態) の純粋な状態機械。
 * docs/drag-out/design.md §7.1。DOM・Tauri に触らない (tests/desktop/selfDrag.test.ts)。
 *
 * - ドラッグ中かどうかは Rust の `ACTIVE` が正。セッションがある間に来た drag-drop イベントは
 *   すべて自己ドラッグとみなす (パスの照合はしない)。
 * - 終わり (`ended`) は drop と同じキューを通って届くので、自己ドロップは必ず drop → ended の順に見える。
 *   セッションは drop では閉じず、ended で閉じる。
 */
import type { DragSource } from "./dragGeometry";

/** Rust の `DragOutEvent` (src-tauri/src/drag_out/mod.rs) と対応。 */
export type DragOutEvent =
  | { kind: "started"; fileCount: number; noPath: number; overCap: number; knownMissing: number }
  | {
      kind: "notStarted";
      reason: "noLocalFiles" | "buttonReleased" | "busy" | "error";
      message?: string | null;
    }
  | { kind: "missing"; count: number }
  | { kind: "ended"; result: "dropped" | "cancel" };

export interface NotCarried {
  noPath: number;
  overCap: number;
  knownMissing: number;
  /** 実在確認の結果。確認が終わるまで null。 */
  missing: number | null;
}

export interface SelfDragSession {
  id: number;
  /** 表示順。アプリ内のドロップ先へはこれを渡す (件数の上限なし、ファイルの無い曲も含む)。 */
  trackIds: number[];
  source: DragSource;
  /** Crate / Up Next の並べ替え用 (掴んだ行の位置)。 */
  sourceIndex?: number;
  /** os = OS のファイルドラッグ、pointer = ローカルのファイルが無い選択のアプリ内ドラッグ (§6.4)。 */
  transport: "os" | "pointer";
  /** starting = 開始を頼んだ・Started 待ち。 */
  phase: "starting" | "active";
  /** 自己ドロップを処理したか (ended のときに外へのドロップかを見分ける)。 */
  droppedInApp: boolean;
  notCarried: NotCarried;
  startedAt: number;
}

/** 状態機械が呼び出し側に頼むこと。 */
export type SelfDragEffect =
  /** セッションを閉じた (ホバー表示・自動スクロール・薄表示を片付ける)。 */
  | { type: "closed"; sessionId: number; reason: "ended" | "notStarted" | "watchdog" | "timeout" | "pointer" | "replaced" }
  /**
   * starting の時間切れで閉じたセッションに、後から Rust が Started を返した: セッションを開き直した
   * (ドラッグ中かどうかは Rust の ACTIVE が正。開き直さないと自分のドラッグを外部のドラッグとして取り込んでしまう)。
   */
  | { type: "reopened"; sessionId: number }
  /** PointerEvent によるアプリ内ドラッグに切り替えた。 */
  | { type: "switchToPointer"; sessionId: number }
  /** 運べなかった曲のトーストを出す (同じセッションのトーストが出ていれば差し替える)。 */
  | { type: "notCarriedToast"; sessionId: number; message: string }
  /** エラーのトースト。 */
  | { type: "errorToast"; message: string };

/** Started / NotStarted が来ないまま starting を続ける上限 (Rust が応答しない場合の保険)。 */
export const STARTING_TIMEOUT_MS = 3000;

const fmt = (n: number) => n.toLocaleString("en-US");

/** 運べなかった曲の数 (確認が終わっていない分は 0 として数える)。 */
export function notCarriedTotal(n: NotCarried): number {
  return n.noPath + n.overCap + n.knownMissing + (n.missing ?? 0);
}

/**
 * 「N 曲はアプリの外へ運べませんでした (ファイルなし x / 1,000 曲を超えたぶん y / 見つからない z)」。
 * 0 の項目は出さない。全部 0 なら null。
 */
export function notCarriedMessage(n: NotCarried, cap = 1000): string | null {
  const total = notCarriedTotal(n);
  if (total <= 0) return null;
  const parts: string[] = [];
  if (n.noPath > 0) parts.push(`ファイルなし ${fmt(n.noPath)}`);
  if (n.overCap > 0) parts.push(`${fmt(cap)} 曲を超えたぶん ${fmt(n.overCap)}`);
  const missing = n.knownMissing + (n.missing ?? 0);
  if (missing > 0) parts.push(`見つからない ${fmt(missing)}`);
  return `${fmt(total)} 曲はアプリの外へ運べませんでした (${parts.join(" / ")})`;
}

interface EndedRecord {
  id: number;
  notCarried: NotCarried;
  /** 外へドロップした (トーストの対象)。 */
  external: boolean;
}

export interface BeginOptions {
  trackIds: number[];
  source: DragSource;
  sourceIndex?: number;
  transport?: "os" | "pointer";
}

export class SelfDragMachine {
  session: SelfDragSession | null = null;
  /** 直前に閉じたセッション (ended の後に missing が来たときにトーストを更新するため)。 */
  private lastEnded: EndedRecord | null = null;
  /** starting の時間切れで閉じたセッション (後から Started が来たら開き直す)。 */
  private lastTimedOut: SelfDragSession | null = null;
  private nextId = 1;

  /** 新しいセッション。既存のセッションは捨てる。 */
  begin(opts: BeginOptions, now: number): { session: SelfDragSession; effects: SelfDragEffect[] } {
    const effects: SelfDragEffect[] = [];
    if (this.session) effects.push({ type: "closed", sessionId: this.session.id, reason: "replaced" });
    const transport = opts.transport ?? "os";
    this.session = {
      id: this.nextId++,
      trackIds: opts.trackIds.slice(),
      source: opts.source,
      sourceIndex: opts.sourceIndex,
      transport,
      phase: transport === "pointer" ? "active" : "starting",
      droppedInApp: false,
      notCarried: { noPath: 0, overCap: 0, knownMissing: 0, missing: null },
      startedAt: now,
    };
    return { session: this.session, effects };
  }

  /** いまの drag-drop イベントを自己ドラッグとして扱うか (OS ドラッグのセッションがある間)。 */
  isSelfDrag(): boolean {
    return this.session !== null && this.session.transport === "os";
  }

  /** Channel のイベント。古いセッション (sessionId 違い) のものは ended 後の missing 以外は無視。 */
  onChannel(sessionId: number, ev: DragOutEvent): SelfDragEffect[] {
    const s = this.session;
    if (ev.kind === "missing") {
      if (s && s.id === sessionId) {
        s.notCarried.missing = ev.count;
        return [];
      }
      const rec = this.lastEnded;
      if (rec && rec.id === sessionId) {
        rec.notCarried = { ...rec.notCarried, missing: ev.count };
        if (rec.external && ev.count > 0) {
          const message = notCarriedMessage(rec.notCarried);
          if (message) return [{ type: "notCarriedToast", sessionId, message }];
        }
      }
      return [];
    }
    if (!s || s.id !== sessionId) {
      const t = this.lastTimedOut;
      if (!t || t.id !== sessionId) return [];
      if (ev.kind !== "started") {
        this.lastTimedOut = null; // NotStarted / Ended: Rust 側でも終わった
        return [];
      }
      // 別のセッションが始まっていれば開き直さない (そちらは Rust で busy になって閉じる)。
      if (s) return [];
      this.lastTimedOut = null;
      t.phase = "active";
      t.notCarried = {
        noPath: ev.noPath,
        overCap: ev.overCap,
        knownMissing: ev.knownMissing,
        missing: t.notCarried.missing,
      };
      this.session = t;
      return [{ type: "reopened", sessionId: t.id }];
    }
    switch (ev.kind) {
      case "started":
        s.phase = "active";
        s.notCarried = {
          noPath: ev.noPath,
          overCap: ev.overCap,
          knownMissing: ev.knownMissing,
          missing: s.notCarried.missing,
        };
        return [];
      case "notStarted":
        if (ev.reason === "noLocalFiles") {
          s.transport = "pointer";
          s.phase = "active";
          return [{ type: "switchToPointer", sessionId: s.id }];
        }
        this.session = null;
        return [
          { type: "closed", sessionId: s.id, reason: "notStarted" },
          ...(ev.reason === "error"
            ? [{ type: "errorToast" as const, message: `ドラッグを始められませんでした${ev.message ? `: ${ev.message}` : ""}` }]
            : []),
        ];
      case "ended": {
        if (s.transport === "pointer") return []; // pointer へ切り替えた後の ended は関係ない
        this.session = null;
        const external = ev.result === "dropped" && !s.droppedInApp;
        this.lastEnded = { id: s.id, notCarried: { ...s.notCarried }, external };
        const effects: SelfDragEffect[] = [{ type: "closed", sessionId: s.id, reason: "ended" }];
        if (external) {
          const message = notCarriedMessage(s.notCarried);
          if (message) effects.push({ type: "notCarriedToast", sessionId: s.id, message });
        }
        return effects;
      }
    }
  }

  /** 自己ドロップを処理した (ドロップ先があったかどうかに関わらず、アプリの上へのドロップ)。セッションは閉じない。 */
  markDroppedInApp(): void {
    if (this.session) this.session.droppedInApp = true;
  }

  /** PointerEvent のアプリ内ドラッグを終えた (ドロップ / 取り消し)。 */
  endPointer(): SelfDragEffect[] {
    const s = this.session;
    if (!s || s.transport !== "pointer") return [];
    this.session = null;
    return [{ type: "closed", sessionId: s.id, reason: "pointer" }];
  }

  /**
   * 見張り: `is_drag_active` の答え。false でセッションが active なら捨てる (Ended の取りこぼし)。
   * starting の間は Rust がまだ ACTIVE を立てていない / 立て終わった直後かもしれないので捨てない
   * (starting は時間切れで閉じる)。
   */
  onActiveAnswer(sessionId: number, active: boolean): SelfDragEffect[] {
    const s = this.session;
    if (!s || s.id !== sessionId || active || s.transport !== "os" || s.phase !== "active") return [];
    this.session = null;
    return [{ type: "closed", sessionId: s.id, reason: "watchdog" }];
  }

  /**
   * starting のまま STARTING_TIMEOUT_MS を過ぎたら閉じる。Rust の準備が遅れただけで後から Started が来たら、
   * そのセッションを開き直す (`reopened`)。
   */
  tick(now: number): SelfDragEffect[] {
    const s = this.session;
    if (!s || s.phase !== "starting" || now - s.startedAt < STARTING_TIMEOUT_MS) return [];
    this.session = null;
    this.lastTimedOut = s;
    return [{ type: "closed", sessionId: s.id, reason: "timeout" }];
  }
}
