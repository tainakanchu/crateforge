import { WORDMARK_PATH, WORDMARK_VIEWBOX } from "../brand/wordmark";

/**
 * Crateforge のロゴタイプ「Index」。色は currentColor (テーマに追従)。
 * 高さは CSS (className) で決める — viewBox の高さはキャップの高さの 1.35 倍 (g のディセンダー込み)。
 * ドラッグ領域の中に置いても邪魔しないよう pointer-events: none。
 */
export function Wordmark({ className, title = "Crateforge" }: { className?: string; title?: string }) {
  return (
    <svg
      className={"wordmark" + (className ? " " + className : "")}
      viewBox={WORDMARK_VIEWBOX}
      role="img"
      aria-label={title}
      focusable="false"
    >
      <path fill="currentColor" fillRule="evenodd" d={WORDMARK_PATH} />
    </svg>
  );
}
