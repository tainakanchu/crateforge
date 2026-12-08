// Camelot キーの色分けと相性キーの判定 (#321) — 純関数のみ。
//
// 色はキー (Camelot 番号と A/B) だけで決まり、Key 表記の設定 (Camelot / Open Key /
// Classic) には依らない。番号 → 色相、A (マイナー・内輪) は暗め、B (メジャー・外輪) は明るめ。
// 値そのものは src/styles/camelot-keys.css の CSS 変数 (--ck-h-N / --ck-a-l など) にあり、
// その値は site/camelot-tokens.css (LP とドキュメントの配色) と同じ。ここでは
// 「どのキーがどの変数を使うか」だけを決める。

import { camelotCompatible, parseCamelot } from "./keyNotation";

export type KeyRing = "A" | "B";

/** Camelot キーの色の素: 色相の番号 (1..=12) と輪 (A/B)。解釈できない値は null。 */
export function keyColorParts(
  camelot: string | null | undefined,
): { num: number; ring: KeyRing } | null {
  if (!camelot) return null;
  const p = parseCamelot(camelot);
  if (!p) return null;
  return { num: p.num, ring: p.isMinor ? "A" : "B" };
}

/**
 * キーチップに載せる CSS 変数。番号の色相 (--ck-h-N) と、輪ごとの明度・彩度
 * (--ck-a-l / --ck-b-l など) を指す。解釈できない値は null (色を付けない)。
 */
export function keyChipVars(camelot: string | null | undefined): Record<string, string> | null {
  const p = keyColorParts(camelot);
  if (!p) return null;
  const ring = p.ring.toLowerCase();
  return {
    "--key-h": `var(--ck-h-${p.num})`,
    "--key-l": `var(--ck-${ring}-l)`,
    "--key-c": `var(--ck-${ring}-c)`,
  };
}

/** 相性の種類: 同じキー / 同じ番号の反対の輪 (A⇄B) / 同じ輪で ±1。 */
export type HarmonicRelation = "same" | "relative" | "adjacent";

/**
 * `base` (再生中の曲のキー) から見た `key` の相性。相性が良くなければ null。
 * 判定は lib/keyNotation の camelotCompatible (似た曲の「キー互換」と同じ) に合わせる。
 */
export function harmonicRelation(
  base: string | null | undefined,
  key: string | null | undefined,
): HarmonicRelation | null {
  if (!base || !key) return null;
  const a = parseCamelot(base);
  const b = parseCamelot(key);
  if (!a || !b || !camelotCompatible(base, key)) return null;
  if (a.num === b.num) return a.isMinor === b.isMinor ? "same" : "relative";
  return "adjacent";
}

/** `base` と `key` が相性の良いキーか (同じ・±1・A⇄B)。 */
export function isHarmonicMatch(
  base: string | null | undefined,
  key: string | null | undefined,
): boolean {
  return harmonicRelation(base, key) != null;
}
