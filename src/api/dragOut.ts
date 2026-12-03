import { Channel, invoke } from "@tauri-apps/api/core";
import type { DragOutEvent } from "../lib/selfDrag";

/**
 * 曲の OS ドラッグを頼む (docs/drag-out/design.md §5)。すぐ戻り、状態は `onEvent` に届く。
 * パスは渡さない (trackId から Rust が引く)。`imagePng` はドラッグ画像 (無ければ組み込みのアイコン)。
 */
export async function startTrackDrag(
  trackIds: number[],
  imagePng: Uint8Array | null,
  onEvent: (ev: DragOutEvent) => void,
): Promise<void> {
  const channel = new Channel<DragOutEvent>();
  channel.onmessage = onEvent;
  return invoke("start_track_drag", {
    trackIds,
    imagePng: imagePng ? Array.from(imagePng) : null,
    onEvent: channel,
  });
}

/** Rust 側でドラッグ中か (見張り用。ドラッグ中かどうかは Rust が正)。 */
export async function isDragActive(): Promise<boolean> {
  return invoke("is_drag_active");
}

/** OS に渡したまま終わっていないドラッグの id (無ければ null)。`forceEndDrag` に渡す。 */
export async function activeDragId(): Promise<number | null> {
  return invoke("active_drag_id");
}

/**
 * OS が終わりを知らせないまま残ったドラッグを Ended(cancel) で終える (docs/drag-out/design.md §16.5)。
 * 「OS のドラッグ中ではありえない」証拠 (ウィンドウ内の pointerdown / ボタンを離した pointermove) があるときだけ呼ぶ。
 */
export async function forceEndDrag(id: number): Promise<boolean> {
  return invoke("force_end_drag", { id });
}
