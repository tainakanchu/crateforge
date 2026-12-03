/**
 * 曲のドラッグの実行部 (DOM・Tauri 側)。docs/drag-out/design.md §6 / §7。
 *
 * - 状態は `SelfDragMachine` (純粋。selfDrag.ts) が持ち、ここは入出力をつなぐだけ。
 * - ドロップ先は `data-drop-kind` の DOM 属性で見つけ、処理は登録表 (`registerDropTarget`) で引く。
 * - ホバー判定は requestAnimationFrame で 1 フレーム 1 回。自動スクロールは `data-drag-autoscroll` の
 *   付いたスクロール領域で、leave / drop / 終了 / 端から外れるまで最後の位置で続ける。そのドラッグを受け付ける
 *   ドロップ先がある領域 (領域自身か、その中の行) だけ動かす。
 * - Tauri の drag-drop イベントの振り分けは `handleNativeDragEvent` (useFileDropImport から呼ぶ)。
 */
import * as dragOutApi from "../api/dragOut";
import { useStore } from "../store/useStore";
import {
  autoScrollStep,
  detectDragPlatform,
  dragPointToClient,
  resolveDropTarget,
} from "./dragGeometry";
import type { DragSource, DropTarget, DropTargetKind } from "./dragGeometry";
import { SelfDragMachine } from "./selfDrag";
import type { DragOutEvent, SelfDragEffect, SelfDragSession } from "./selfDrag";
import { STARTING_TIMEOUT_MS } from "./selfDrag";
import { dragImagePng } from "./dragImage";

export type Point = { x: number; y: number };

/** ドロップ先の処理。コンポーネントが `useSelfDropTarget` で登録する。 */
export interface DropHandler {
  accepts(target: DropTarget, session: SelfDragSession): boolean;
  /** ホバー中 (位置が変わるたび・スクロールのたび)。state の更新は変わったときだけにすること。 */
  hover?(target: DropTarget, el: HTMLElement, point: Point, session: SelfDragSession): void;
  /** ホバーが外れた (別のドロップ先へ移った・leave・ドロップ・終了)。 */
  leave?(): void;
  drop(target: DropTarget, el: HTMLElement, point: Point, session: SelfDragSession): void;
  /** セッションが閉じた (ドロップの有無に関わらず。プレビューを戻すなど)。 */
  end?(session: SelfDragSession): void;
}

const machine = new SelfDragMachine();
const platform = detectDragPlatform(typeof navigator !== "undefined" ? navigator.userAgent : "");
const handlers = new Map<DropTargetKind, DropHandler>();
const listeners = new Set<() => void>();

let lastPoint: Point | null = null;
let startPoint: Point | null = null;
let firstEnterChecked = false;
let hoverRaf = 0;
let scrollRaf = 0;
let hovered: { handler: DropHandler; key: string; el: HTMLElement } | null = null;
let lastEndAt = -Infinity;
/** 最後に drag-drop イベント (または Started) が届いた時刻。見張りの逃げ道 (forceEnd) の条件。 */
let lastNativeAt = -Infinity;
let startingTimer: ReturnType<typeof setTimeout> | undefined;
let pointerReleased: Point | null = null;
let notCarriedToastId: { sessionId: number; toastId: number } | null = null;
/** 直前の enter が取り込めそうなパスを持っていたか (見張りでセッションを捨てたときのオーバーレイ用)。 */
let pendingExternalEnter: string[] | null = null;
let onExternalEnter: ((paths: string[]) => void) | null = null;

function notify() {
  for (const l of listeners) l();
}

export function subscribeSelfDrag(fn: () => void): () => void {
  listeners.add(fn);
  return () => listeners.delete(fn);
}

export function getSelfDragSession(): SelfDragSession | null {
  return machine.session;
}

export function isSelfDragActive(): boolean {
  return machine.session !== null;
}

/** ドロップ先の処理を登録する。戻り値で登録を外す (同じ kind を後から登録したものが勝つ)。 */
export function registerDropTarget(kind: DropTargetKind, handler: DropHandler): () => void {
  handlers.set(kind, handler);
  return () => {
    if (handlers.get(kind) === handler) handlers.delete(kind);
  };
}

/** 見張りでセッションを捨てたとき、直前の外部ドラッグの enter をオーバーレイへ回すためのフック。 */
export function setExternalEnterHandler(fn: ((paths: string[]) => void) | null) {
  onExternalEnter = fn;
}

// ---------------------------------------------------------------------------
// ドロップ先の判定とホバー表示

function targetAt(point: Point, session: SelfDragSession) {
  const hit = document.elementFromPoint(point.x, point.y);
  let el = hit instanceof HTMLElement ? hit.closest<HTMLElement>("[data-drop-kind]") : null;
  // 内側から順に、受け付けるドロップ先を探す (Crate の行が受けなければ Crate のリスト全体、など)。
  while (el) {
    const target = resolveDropTarget(el.dataset);
    const handler = target ? handlers.get(target.kind) : undefined;
    if (target && handler && handler.accepts(target, session)) return { target, handler, el };
    el = el.parentElement?.closest<HTMLElement>("[data-drop-kind]") ?? null;
  }
  return null;
}

function clearHover() {
  if (hovered) {
    const h = hovered.handler;
    hovered = null;
    h.leave?.();
  }
}

/** いまの位置でホバー判定をして、ドロップ先の表示を更新する。 */
function hoverNow() {
  const session = machine.session;
  if (!session || !lastPoint) return clearHover();
  const found = targetAt(lastPoint, session);
  if (!found) return clearHover();
  if (hovered && hovered.handler !== found.handler) clearHover();
  hovered = { handler: found.handler, key: found.target.kind, el: found.el };
  found.handler.hover?.(found.target, found.el, lastPoint, session);
}

function evaluateHover() {
  hoverRaf = 0;
  hoverNow();
  ensureAutoScroll();
}

function scheduleHover() {
  if (!hoverRaf) hoverRaf = requestAnimationFrame(evaluateHover);
}

function acceptsEl(el: HTMLElement, session: SelfDragSession): boolean {
  const target = resolveDropTarget(el.dataset);
  const handler = target ? handlers.get(target.kind) : undefined;
  return !!(target && handler && handler.accepts(target, session));
}

/**
 * 自動スクロールしてよい領域か: 領域自身がこのドラッグを受け付けるドロップ先 (並べ替えの一覧・Crate) か、
 * 中に受け付けるドロップ先 (プレイリストの行など) がある。受け付けない一覧 (並べ替えできない表示の一覧など) は
 * 端でドラッグを始めても動かさない。
 */
function autoScrollAccepts(box: HTMLElement, session: SelfDragSession): boolean {
  if (box.dataset.dropKind !== undefined && acceptsEl(box, session)) return true;
  if (hovered && box.contains(hovered.el)) return true;
  for (const el of box.querySelectorAll<HTMLElement>("[data-drop-kind]")) {
    if (acceptsEl(el, session)) return true;
  }
  return false;
}

function scrollContainerAt(point: Point): HTMLElement | null {
  const session = machine.session;
  const hit = document.elementFromPoint(point.x, point.y);
  const box = hit instanceof HTMLElement ? hit.closest<HTMLElement>("[data-drag-autoscroll]") : null;
  return box && session && autoScrollAccepts(box, session) ? box : null;
}

function autoScrollFrame() {
  scrollRaf = 0;
  if (!machine.session || !lastPoint) return;
  const box = scrollContainerAt(lastPoint);
  if (!box) return;
  const r = box.getBoundingClientRect();
  const step = autoScrollStep(lastPoint.y, r.top, r.bottom);
  if (step === 0) return;
  const before = box.scrollTop;
  box.scrollTop = before + step;
  if (box.scrollTop === before) return; // 端まで来た
  // 行が動いたので、同じ位置でホバー判定をやり直す (挿入線を追従させる)。
  hoverNow();
  scrollRaf = requestAnimationFrame(autoScrollFrame);
}

function ensureAutoScroll() {
  if (scrollRaf || !lastPoint) return;
  const box = scrollContainerAt(lastPoint);
  if (!box) return;
  const r = box.getBoundingClientRect();
  if (autoScrollStep(lastPoint.y, r.top, r.bottom) !== 0) {
    scrollRaf = requestAnimationFrame(autoScrollFrame);
  }
}

function stopAutoScroll() {
  if (scrollRaf) cancelAnimationFrame(scrollRaf);
  scrollRaf = 0;
}

function stopHoverLoop() {
  if (hoverRaf) cancelAnimationFrame(hoverRaf);
  hoverRaf = 0;
  stopAutoScroll();
  clearHover();
}

/**
 * その位置のドロップ先で処理する。ドロップ先が無ければ何もしない (取り込みもしない)。
 *
 * 順序: ドロップ位置で hover → drop → leave。`leave` を drop より先に呼ばない (一覧の並べ替えは hover で決めた
 * 挿入位置を drop で使い、leave で消す。先に leave すると挿入位置が消えてドロップが何もしなくなる)。
 * hover はフレームごとにまとめているので、最後の hover の位置とドロップ位置がずれていることもある。
 * ドロップ位置で hover をやり直してから drop する。
 */
function dropAt(point: Point | null) {
  const session = machine.session;
  if (hoverRaf) cancelAnimationFrame(hoverRaf);
  hoverRaf = 0;
  stopAutoScroll();
  const found = session && point ? targetAt(point, session) : null;
  if (found && session && point) {
    if (hovered && hovered.handler !== found.handler) clearHover();
    hovered = { handler: found.handler, key: found.target.kind, el: found.el };
    found.handler.hover?.(found.target, found.el, point, session);
    found.handler.drop(found.target, found.el, point, session);
  }
  clearHover();
}

// ---------------------------------------------------------------------------
// セッションの効果

function applyEffects(effects: SelfDragEffect[], closedSession?: SelfDragSession | null) {
  for (const e of effects) {
    switch (e.type) {
      case "closed":
        onClosed(closedSession ?? null, e.reason);
        break;
      case "reopened":
        onReopened();
        break;
      case "switchToPointer":
        switchToPointer();
        break;
      case "notCarriedToast": {
        const st = useStore.getState();
        if (notCarriedToastId && notCarriedToastId.sessionId === e.sessionId) {
          st.dismissToast(notCarriedToastId.toastId);
        }
        notCarriedToastId = { sessionId: e.sessionId, toastId: st.pushToast("info", e.message, 6000) };
        break;
      }
      case "errorToast":
        useStore.getState().pushToast("error", e.message);
        break;
    }
  }
  notify();
}

/** ドラッグ直後のクリックを捨てるのは、実際にドラッグしたセッションの後だけ (OS ドラッグの Ended / 見張り・アプリ内の pointer)。 */
const SUPPRESS_CLICK_AFTER = new Set(["ended", "watchdog", "pointer"]);

function onClosed(session: SelfDragSession | null, reason: string) {
  stopHoverLoop();
  lastPoint = null;
  if (SUPPRESS_CLICK_AFTER.has(reason)) lastEndAt = performance.now();
  clearTimeout(startingTimer);
  removeWindowListeners();
  if (session) for (const h of new Set(handlers.values())) h.end?.(session);
}

/** 時間切れで閉じたセッションに Started が来た: 開き直す (以後の drag-drop イベントは自分のドラッグ)。 */
function onReopened() {
  lastNativeAt = performance.now();
  lastPoint = null;
  firstEnterChecked = true;
  addWindowListeners();
}

// ---------------------------------------------------------------------------
// ウィンドウのリスナー (PointerEvent のアプリ内ドラッグ、ボタンを離したかの記録)

/** 最後に分かっているポインタの位置 (OS ドラッグの開始待ちの間も。pointer の経路へ切り替えたときの最初の位置)。 */
let lastPointer: Point | null = null;

function onWinPointerMove(e: PointerEvent) {
  lastPointer = { x: e.clientX, y: e.clientY };
  const s = machine.session;
  if (s && s.transport === "os" && (e.buttons & 1) === 0) {
    // OS のドラッグ中はウィンドウにボタンを離した pointermove は来ない (OS がマウスを持っている)。
    forceEndIfStuck();
    return;
  }
  if (!s || s.transport !== "pointer") return;
  if ((e.buttons & 1) === 0) {
    // pointerup を取りこぼした: 離したものとして扱う。
    finishPointer({ x: e.clientX, y: e.clientY }, true);
    return;
  }
  lastPoint = { x: e.clientX, y: e.clientY };
  scheduleHover();
}

function onWinPointerUp(e: PointerEvent) {
  const s = machine.session;
  if (!s) return;
  const p = { x: e.clientX, y: e.clientY };
  if (s.transport === "pointer") finishPointer(p, true);
  else pointerReleased = p; // OS ドラッグの開始待ちの間に離した (noLocalFiles になったらここで落とす)
}

function onWinCancel() {
  const s = machine.session;
  if (s && s.transport === "pointer") finishPointer(null, false);
}

function onWinKeyDown(e: KeyboardEvent) {
  const s = machine.session;
  if (e.key === "Escape" && s && s.transport === "pointer") {
    e.preventDefault();
    e.stopPropagation();
    finishPointer(null, false);
  }
}

let windowListening = false;
function addWindowListeners() {
  if (windowListening) return;
  windowListening = true;
  window.addEventListener("pointermove", onWinPointerMove, true);
  window.addEventListener("pointerup", onWinPointerUp, true);
  window.addEventListener("pointercancel", onWinCancel, true);
  window.addEventListener("blur", onWinCancel);
  window.addEventListener("keydown", onWinKeyDown, true);
}
function removeWindowListeners() {
  if (!windowListening) return;
  windowListening = false;
  window.removeEventListener("pointermove", onWinPointerMove, true);
  window.removeEventListener("pointerup", onWinPointerUp, true);
  window.removeEventListener("pointercancel", onWinCancel, true);
  window.removeEventListener("blur", onWinCancel);
  window.removeEventListener("keydown", onWinKeyDown, true);
}

function switchToPointer() {
  document.body.classList.add("cb-self-dragging");
  if (pointerReleased) {
    // OS ドラッグの開始を待つ間にボタンを離していた: 離した位置へのドロップとして扱う。
    finishPointer(pointerReleased, true);
    return;
  }
  lastPoint = lastPointer ?? startPoint;
  scheduleHover();
}

function finishPointer(point: Point | null, drop: boolean) {
  const session = machine.session;
  if (!session || session.transport !== "pointer") return;
  if (drop) dropAt(point);
  document.body.classList.remove("cb-self-dragging");
  applyEffects(machine.endPointer(), session);
}

// ---------------------------------------------------------------------------
// 開始

export interface StartTrackDragOptions {
  trackIds: number[];
  source: DragSource;
  sourceIndex?: number;
  /** ドラッグを始めた位置 (CSS px)。座標の換算の確認と、pointer 経路の最初の位置。 */
  startPoint: Point;
}

/** 曲のドラッグを始める (しきい値を超えた pointermove から呼ぶ)。 */
export function startTrackDrag(opts: StartTrackDragOptions): void {
  if (opts.trackIds.length === 0) return;
  const now = performance.now();
  const prev = machine.session;
  const { session, effects } = machine.begin(
    { trackIds: opts.trackIds, source: opts.source, sourceIndex: opts.sourceIndex },
    now,
  );
  if (effects.length > 0) applyEffects(effects, prev);
  startPoint = opts.startPoint;
  lastPointer = null;
  pointerReleased = null;
  pendingExternalEnter = null;
  firstEnterChecked = false;
  lastPoint = null;
  addWindowListeners();
  notify();
  clearTimeout(startingTimer);
  startingTimer = setTimeout(() => {
    const s = machine.session;
    applyEffects(machine.tick(performance.now()), s);
  }, STARTING_TIMEOUT_MS + 50);

  const sessionId = session.id;
  const onEvent = (ev: DragOutEvent) => {
    if (ev.kind === "started") lastNativeAt = performance.now();
    const s = machine.session;
    const effs = machine.onChannel(sessionId, ev);
    if (ev.kind === "started" || ev.kind === "notStarted") clearTimeout(startingTimer);
    if (effs.length > 0) applyEffects(effs, s && s.id === sessionId ? s : null);
    else notify();
  };
  void (async () => {
    let png: Uint8Array | null = null;
    try {
      png = await dragImagePng(opts.trackIds.length, platform === "macos");
    } catch {
      png = null; // Rust 側の組み込みアイコンを使う
    }
    // 画像を作っている間に取り消された (pointer の経路などはここまで来ない)。
    if (machine.session?.id !== sessionId) return;
    try {
      await dragOutApi.startTrackDrag(opts.trackIds, png, onEvent);
    } catch (err) {
      onEvent({ kind: "notStarted", reason: "error", message: String(err) });
    }
  })();
}

// ---------------------------------------------------------------------------
// Tauri の drag-drop イベント (useFileDropImport から全部ここを通す)

export type NativeDragEvent =
  | { type: "enter"; paths: string[]; position: Point }
  | { type: "over"; position: Point }
  | { type: "drop"; paths: string[]; position: Point }
  | { type: "leave" };

function watchdog() {
  const s = machine.session;
  if (!s || s.transport !== "os") return;
  const id = s.id;
  dragOutApi
    .isDragActive()
    .then((active) => {
      const before = machine.session;
      const effs = machine.onActiveAnswer(id, active);
      if (effs.length === 0) return;
      applyEffects(effs, before);
      // 捨てたセッションの代わりに、直前の enter を外部のドラッグとして扱う
      // (その enter のドラッグがまだウィンドウの上にあるときだけ。leave / drop の後や、
      // pointerdown / focus の見張りで捨てたときに、前のドラッグのパスでオーバーレイを出さない)。
      const paths = pendingExternalEnter;
      pendingExternalEnter = null;
      if (paths && onExternalEnter) onExternalEnter(paths);
    })
    .catch(() => {});
}

/**
 * 自己ドラッグなら処理して true を返す (呼び出し側は取り込み・オーバーレイを行わない)。
 * セッションが無ければ false (従来どおりファイルの取り込みへ)。
 */
export function handleNativeDragEvent(ev: NativeDragEvent): boolean {
  if (!machine.isSelfDrag()) return false;
  lastNativeAt = performance.now();
  switch (ev.type) {
    case "enter":
    case "over": {
      const p = dragPointToClient(ev.position, platform, window.devicePixelRatio || 1);
      if (ev.type === "enter") {
        pendingExternalEnter = ev.paths;
        watchdog();
        if (!firstEnterChecked && startPoint) {
          firstEnterChecked = true;
          const d = Math.hypot(p.x - startPoint.x, p.y - startPoint.y);
          if (import.meta.env.DEV && d > 5) {
            console.warn(
              `[drag-out] 最初の enter が開始位置から ${d.toFixed(1)}px ずれています。座標の換算 (dragPointToClient) を確認してください`,
              { position: ev.position, client: p, start: startPoint, platform },
            );
          }
        }
      }
      lastPoint = p;
      scheduleHover();
      return true;
    }
    case "leave":
      pendingExternalEnter = null;
      lastPoint = null;
      stopHoverLoop();
      return true;
    case "drop": {
      const p = dragPointToClient(ev.position, platform, window.devicePixelRatio || 1);
      pendingExternalEnter = null;
      machine.markDroppedInApp();
      dropAt(p);
      lastPoint = null;
      return true;
    }
  }
}

/** drag-drop イベントがこれだけ来ていなければ、残ったドラッグを疑う。 */
export const STUCK_AFTER_MS = 1500;
let forceInFlight = false;

/**
 * 見張りの逃げ道 (design §16.5): OS が終わりを知らせないまま Rust の ACTIVE が残ると、次のドラッグが busy になり、
 * 外からのファイルの取り込みも自分のドラッグとして捨て続ける。
 *
 * 呼ぶのは「OS のドラッグ中ではありえない」証拠があるときだけ: ウィンドウ内の pointerdown、またはボタンを離した
 * pointermove (OS のドラッグ中は OS がマウスを持つので、ウィンドウにはどちらも来ない)。ポインタがウィンドウの外に
 * あるときは何も来ないので、時間だけでは終えない。さらに:
 * - OS ドラッグのセッションがあれば、Started 済みで drag-drop イベントが STUCK_AFTER_MS 来ていないこと。
 *   開始待ち (starting) の間は終えない (Rust でも準備中のドラッグは終えない)。
 * - Rust に残ったドラッグの id を聞き、その id だけを終える (間に次のドラッグが始まっていても、それは終えない)。
 * 終えたら Rust が Ended(cancel) を 1 回送る。届かなくても、ここでセッションを閉じる。
 */
function forceEndIfStuck() {
  if (forceInFlight) return;
  const s = machine.session;
  if (s) {
    if (s.transport !== "os" || s.phase !== "active") return;
    if (performance.now() - lastNativeAt < STUCK_AFTER_MS) return;
  }
  const sid = s?.id;
  forceInFlight = true;
  void (async () => {
    try {
      const id = await dragOutApi.activeDragId();
      if (id === null || id === undefined) return;
      // 聞いている間にドラッグの気配があったらやめる。
      if (machine.session && performance.now() - lastNativeAt < STUCK_AFTER_MS) return;
      await dragOutApi.forceEndDrag(id);
      if (sid !== undefined) {
        const before = machine.session;
        const effs = machine.onActiveAnswer(sid, false);
        if (effs.length > 0) applyEffects(effs, before);
      }
    } catch {
      // 見張りは次の機会にやり直す
    } finally {
      forceInFlight = false;
    }
  })();
}

// ---------------------------------------------------------------------------
// ドラッグ直後のクリックを捨てる・見張り

const CLICK_SUPPRESS_MS = 300;

/** ドラッグを終えてすぐのクリックか (環境によってドロップ後に click が届くことがある)。 */
export function justEndedDrag(): boolean {
  return performance.now() - lastEndAt < CLICK_SUPPRESS_MS;
}

if (typeof window !== "undefined") {
  window.addEventListener(
    "click",
    (e) => {
      if (justEndedDrag()) {
        e.preventDefault();
        e.stopPropagation();
      }
    },
    true,
  );
  window.addEventListener(
    "pointerdown",
    () => {
      watchdog();
      forceEndIfStuck();
    },
    true,
  );
  window.addEventListener("focus", () => watchdog());
}
