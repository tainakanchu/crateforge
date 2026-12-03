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
