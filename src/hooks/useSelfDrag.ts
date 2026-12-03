import { useCallback, useEffect, useRef, useSyncExternalStore } from "react";
import {
  getSelfDragSession,
  isSelfDragActive,
  registerDropTarget,
  startTrackDrag,
  subscribeSelfDrag,
} from "../lib/selfDragController";
import type { DropHandler } from "../lib/selfDragController";
import { NO_TRACK_DRAG_SELECTOR, exceedsDragThreshold } from "../lib/dragGeometry";
import type { DragSource, DropTargetKind } from "../lib/dragGeometry";
import type { SelfDragSession } from "../lib/selfDrag";

/** いまの自己ドラッグセッション (無ければ null)。変わったときだけ再描画する。 */
export function useSelfDragSession(): SelfDragSession | null {
  return useSyncExternalStore(subscribeSelfDrag, getSelfDragSession, () => null);
}

/**
 * アプリ内のドロップ先の処理を登録する (docs/drag-out/design.md §7.3)。判定は DOM の `data-drop-kind`、
 * 処理はこの登録表。handler は毎回の描画の最新を ref 経由で呼ぶので、依存配列を気にしなくてよい。
 */
export function useSelfDropTarget(kinds: DropTargetKind | DropTargetKind[], handler: DropHandler): void {
  const ref = useRef(handler);
  ref.current = handler;
  const key = Array.isArray(kinds) ? kinds.join(",") : kinds;
  useEffect(() => {
    const proxy: DropHandler = {
      accepts: (t, s) => ref.current.accepts(t, s),
      hover: (t, el, p, s) => ref.current.hover?.(t, el, p, s),
      leave: () => ref.current.leave?.(),
      drop: (t, el, p, s) => ref.current.drop(t, el, p, s),
      end: (s) => ref.current.end?.(s),
    };
    const offs = (key.split(",") as DropTargetKind[]).map((k) => registerDropTarget(k, proxy));
    return () => offs.forEach((off) => off());
  }, [key]);
}

export interface TrackDragGrab {
  source: DragSource;
  /** 掴んだ行の位置 (Crate / Up Next の並べ替え用)。 */
  sourceIndex?: number;
  /** ドラッグを始めると決まったときに、運ぶ trackId 列 (表示順) を決める。選択の移動もここで行う。 */
  resolveIds: () => number[];
  /** インライン編集中の行など、ドラッグを始めない。 */
  disabled?: boolean;
}

const isMac = typeof navigator !== "undefined" && navigator.userAgent.includes("Mac");

/**
 * 行のドラッグのジェスチャ (docs/drag-out/design.md §6.1)。返す関数を行 (またはコンテナ) の `onPointerDown` から呼ぶ。
 * 押した位置から 5 CSS px 動いたら `startTrackDrag`。それまでは何もしない (クリック・フォーカスはそのまま)。
 */
export function useTrackDragGesture(): (e: React.PointerEvent, grab: TrackDragGrab) => void {
  const cleanupRef = useRef<(() => void) | null>(null);
  useEffect(() => () => cleanupRef.current?.(), []);

  return useCallback((e: React.PointerEvent, grab: TrackDragGrab) => {
    if (e.button !== 0 || e.pointerType === "touch") return;
    if (isMac && e.ctrlKey) return; // macOS の Ctrl + クリックは右クリック扱い
    if (grab.disabled || isSelfDragActive()) return;
    const target = e.target as Element | null;
    if (target?.closest?.(NO_TRACK_DRAG_SELECTOR)) return;
    cleanupRef.current?.();

    const sx = e.clientX;
    const sy = e.clientY;
    const cleanup = () => {
      window.removeEventListener("pointermove", onMove, true);
      window.removeEventListener("pointerup", cleanup, true);
      window.removeEventListener("pointercancel", cleanup, true);
      window.removeEventListener("blur", cleanup);
      window.removeEventListener("keydown", onKey, true);
      if (cleanupRef.current === cleanup) cleanupRef.current = null;
    };
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key === "Escape") cleanup();
    };
    const onMove = (ev: PointerEvent) => {
      if ((ev.buttons & 1) === 0) return cleanup(); // pointerup を取りこぼした
      if (!exceedsDragThreshold(ev.clientX - sx, ev.clientY - sy)) return;
      cleanup();
      const trackIds = grab.resolveIds();
      if (trackIds.length === 0) return;
      // テキストの範囲選択が始まっていたら消す。
      window.getSelection()?.removeAllRanges();
      startTrackDrag({
        trackIds,
        source: grab.source,
        sourceIndex: grab.sourceIndex,
        startPoint: { x: sx, y: sy },
      });
    };
    window.addEventListener("pointermove", onMove, true);
    window.addEventListener("pointerup", cleanup, true);
    window.addEventListener("pointercancel", cleanup, true);
    window.addEventListener("blur", cleanup);
    window.addEventListener("keydown", onKey, true);
    cleanupRef.current = cleanup;
  }, []);
}

/** 行コンテナの `onDragStart`: ブラウザ自身の HTML5 ドラッグ (行内の画像・選択文字) を始めさせない。 */
export const preventNativeDrag = (e: React.DragEvent) => e.preventDefault();
