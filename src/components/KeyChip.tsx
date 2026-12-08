import type { CSSProperties } from "react";
import { describeKey, formatKey, type KeyNotation } from "../lib/keyNotation";
import { keyChipVars } from "../lib/camelotColor";

interface KeyChipProps {
  /** 実効キー (Camelot)。 */
  camelot: string | null | undefined;
  notation: KeyNotation;
  /** 手動上書きの値なら `*` を付ける。 */
  overridden?: boolean;
  /** 再生中の曲と相性の良いキー (うっすら強調)。 */
  match?: boolean;
  size?: "sm";
  /** 既定は 3 表記の説明 ("8A · 1m · Am")。 */
  title?: string;
}

/** キーを Camelot の色のチップで出す (#321)。色はキーで決まり、表記の設定には依らない。 */
export function KeyChip({ camelot, notation, overridden, match, size, title }: KeyChipProps) {
  const label = formatKey(camelot, notation);
  if (!label) return null;
  const vars = keyChipVars(camelot);
  const desc = describeKey(camelot) ?? label;
  return (
    <span
      className={
        "cb-keychip" + (vars ? "" : " plain") + (match ? " match" : "") + (size ? ` ${size}` : "")
      }
      style={(vars ?? undefined) as CSSProperties | undefined}
      title={title ?? (overridden ? `${desc}（手動設定）` : desc)}
    >
      {label}
      {overridden && "*"}
    </span>
  );
}
