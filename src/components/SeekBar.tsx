import { memo, useCallback, useRef, useState } from "react";
import { useStore } from "../store/useStore";
import * as playbackApi from "../api/playback";
import { WaveBars } from "./WaveBars";
import { formatPlaybackTime, formatRemainingTime } from "../lib/format";

const JUMP_MARKERS = [0.25, 0.5, 0.75] as const;

interface SeekBarProps {
  /** 波形のバーの高さ (参照が変わると canvas を描き直す)。 */
  bars: number[];
  auditionMode: boolean;
  /** 再生中の曲があるか (無ければドラッグシークしない)。 */
  hasTrack: boolean;
  /** 再生中の曲が未解析で、波形の代わりに平坦なバーを出している。 */
  unanalyzed: boolean;
}

/**
 * プレイヤーバー中央の「経過時間・波形シークバー・残り時間」。
 * 再生位置 (playback.positionMs) は 250ms ごとに変わるので、それを購読するのはこの部品だけにして、
 * PlayerBar や一覧などが再生中に毎回描き直されないようにする (#293)。
 */
export const SeekBar = memo(function SeekBar({
  bars,
  auditionMode,
  hasTrack,
  unanalyzed,
}: SeekBarProps) {
  const positionMs = useStore((s) => s.playback.positionMs);
  const durationMs = useStore((s) => s.playback.durationMs);
  const showRemainingTime = useStore((s) => s.showRemainingTime);
  const toggleRemainingTime = useStore((s) => s.toggleRemainingTime);

  const progress = durationMs > 0 ? positionMs / durationMs : 0;

  // ドラッグシーク用: null=非ドラッグ中, 0〜1=ドラッグ中プレビュー位置。
  const [dragRatio, setDragRatio] = useState<number | null>(null);
  const waveRef = useRef<HTMLDivElement>(null);

  // バー上の clientX から 0〜1 の比率を計算。
  const getRatioFromX = useCallback((clientX: number): number => {
    if (!waveRef.current) return 0;
    const rect = waveRef.current.getBoundingClientRect();
    return Math.min(1, Math.max(0, (clientX - rect.left) / rect.width));
  }, []);

  const handleWavePointerDown = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      if (!hasTrack || durationMs <= 0) return;
      e.currentTarget.setPointerCapture(e.pointerId);
      const ratio = getRatioFromX(e.clientX);
      setDragRatio(ratio);
    },
    [hasTrack, durationMs, getRatioFromX],
  );

  const handleWavePointerMove = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      if (dragRatio === null) return;
      setDragRatio(getRatioFromX(e.clientX));
    },
    [dragRatio, getRatioFromX],
  );

  const handleWavePointerUp = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      if (dragRatio === null || durationMs <= 0) return;
      const ratio = getRatioFromX(e.clientX);
      playbackApi.seek(Math.floor(ratio * durationMs));
      setDragRatio(null);
    },
    [dragRatio, durationMs, getRatioFromX],
  );

  const seekToRatio = useCallback(
    (ratio: number) => {
      if (durationMs <= 0) return;
      const r = Math.min(1, Math.max(0, ratio));
      playbackApi.seek(Math.floor(r * durationMs));
    },
    [durationMs],
  );

  // 1 時間以上の曲は再生位置が 59:59 → 1:00:00 で 2 文字増える。時間表示の幅を先に確保して、
  // その瞬間に波形の幅が変わらないようにする (等幅フォントなので ch で足りる)。
  const longTrack = durationMs >= 3_600_000;
  const timeMinWidth = longTrack ? "7ch" : undefined; // 1:15:03
  const remainMinWidth = longTrack ? "8ch" : undefined; // -1:15:03

  return (
    <div className="cb-seek">
      <span style={{ minWidth: timeMinWidth, textAlign: "right" }}>
        {formatPlaybackTime(positionMs)}
      </span>
      {/* ドラッグシーク対応: pointerDown/Move/Up + setPointerCapture でドラッグを捕捉 */}
      <div
        ref={waveRef}
        className={
          "cb-wave" + (auditionMode ? " audition" : "") + (unanalyzed ? " unanalyzed" : "")
        }
        style={{ touchAction: "none", cursor: "pointer" }}
        title={
          unanalyzed
            ? "未解析のため波形はありません（右クリック →「解析」で表示されます）"
            : undefined
        }
        onPointerDown={handleWavePointerDown}
        onPointerMove={handleWavePointerMove}
        onPointerUp={handleWavePointerUp}
        onPointerCancel={() => setDragRatio(null)}
      >
        {/* ドラッグ中はプレビュー位置、通常は再生位置で塗り分け (canvas は再描画せず clip のみ更新)。 */}
        <WaveBars bars={bars} audition={auditionMode} ratio={dragRatio !== null ? dragRatio : progress} />
        {auditionMode &&
          JUMP_MARKERS.map((r) => (
            <button
              key={r}
              type="button"
              className="cb-wave-mark"
              style={{ left: `${r * 100}%` }}
              title={`${Math.round(r * 100)}%`}
              onPointerDown={(e) => {
                // 波形ドラッグと競合しないようマーカー操作を独立させる
                e.stopPropagation();
              }}
              onClick={(e) => {
                e.stopPropagation();
                seekToRatio(r);
              }}
            />
          ))}
      </div>
      {/* クリックで経過時間 ↔ 残り時間をトグル */}
      <span
        onClick={toggleRemainingTime}
        style={{ cursor: "pointer", userSelect: "none", minWidth: remainMinWidth }}
        title="クリックで残り時間/経過時間を切替"
      >
        {showRemainingTime
          ? formatRemainingTime(positionMs, durationMs)
          : formatPlaybackTime(durationMs)}
      </span>
    </div>
  );
});
