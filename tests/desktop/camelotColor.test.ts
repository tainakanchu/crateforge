import { test } from "vitest";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import {
  harmonicRelation,
  isHarmonicMatch,
  keyChipVars,
  keyColorParts,
} from "../../src/lib/camelotColor.ts";
import { ALL_CAMELOT_KEYS, camelotCompatible } from "../../src/lib/keyNotation.ts";

// ---- 色の割当 (#321) ----

test("色は番号で色相、A/B で明度が決まる (8A と 8B は同じ色相)", () => {
  assert.deepEqual(keyChipVars("8A"), {
    "--key-h": "var(--ck-h-8)",
    "--key-l": "var(--ck-a-l)",
    "--key-c": "var(--ck-a-c)",
  });
  assert.deepEqual(keyChipVars("8B"), {
    "--key-h": "var(--ck-h-8)",
    "--key-l": "var(--ck-b-l)",
    "--key-c": "var(--ck-b-c)",
  });
  assert.equal(keyChipVars("12A")?.["--key-h"], "var(--ck-h-12)");
  assert.equal(keyChipVars("1B")?.["--key-h"], "var(--ck-h-1)");
});

test("色はキーで決まり、書き方の揺れ (小文字・空白) に左右されない", () => {
  assert.deepEqual(keyChipVars(" 8a "), keyChipVars("8A"));
  assert.deepEqual(keyColorParts("11b"), { num: 11, ring: "B" });
});

test("解釈できないキーは色なし", () => {
  assert.equal(keyChipVars(null), null);
  assert.equal(keyChipVars(""), null);
  assert.equal(keyChipVars("13A"), null);
  assert.equal(keyChipVars("Am"), null);
});

// ---- 相性キー ----

test("相性の良いキー: 同じ・同じ輪で ±1 (12 と 1 は隣)・A⇄B", () => {
  assert.equal(harmonicRelation("8A", "8A"), "same");
  assert.equal(harmonicRelation("8A", "8B"), "relative");
  assert.equal(harmonicRelation("8A", "7A"), "adjacent");
  assert.equal(harmonicRelation("8A", "9A"), "adjacent");
  assert.equal(harmonicRelation("12B", "1B"), "adjacent");
  assert.equal(harmonicRelation("1A", "12A"), "adjacent");
});

test("相性の良くないキー: 反対の輪の ±1、2 つ以上離れたキー、不明", () => {
  assert.equal(harmonicRelation("8A", "9B"), null);
  assert.equal(harmonicRelation("8A", "7B"), null);
  assert.equal(harmonicRelation("8A", "10A"), null);
  assert.equal(harmonicRelation("8A", "2A"), null);
  assert.equal(harmonicRelation(null, "8A"), null);
  assert.equal(harmonicRelation("8A", undefined), null);
  assert.equal(harmonicRelation("8A", "X"), null);
});

test("1 つのキーと相性が良いのは自分を含めて 4 キー", () => {
  for (const base of ALL_CAMELOT_KEYS) {
    const hits = ALL_CAMELOT_KEYS.filter((k) => isHarmonicMatch(base, k));
    assert.equal(hits.length, 4, base);
  }
});

test("判定は似た曲の「キー互換」(camelotCompatible) と一致する", () => {
  for (const a of ALL_CAMELOT_KEYS) {
    for (const b of ALL_CAMELOT_KEYS) {
      assert.equal(isHarmonicMatch(a, b), camelotCompatible(a, b), `${a} ${b}`);
    }
  }
});

// ---- 色の値はサイトと同じ ----

const appCss = readFileSync(new URL("../../src/styles/camelot-keys.css", import.meta.url), "utf8");
const siteCss = readFileSync(new URL("../../site/camelot-tokens.css", import.meta.url), "utf8");

/** `selector { ... }` の最初のブロックから --ck-* の値を読む。 */
function tokens(css: string, selector: string): Record<string, number> {
  const start = css.indexOf(`${selector} {`);
  assert.ok(start >= 0, selector);
  const body = css.slice(start, css.indexOf("}", start));
  const out: Record<string, number> = {};
  for (const m of body.matchAll(/(--ck-[a-z0-9-]+):\s*([\d.]+);/g)) out[m[1]] = Number(m[2]);
  return out;
}

const pick = (t: Record<string, number>, names: string[]) =>
  Object.fromEntries(names.map((n) => [n, t[n]]));
const HUES = Array.from({ length: 12 }, (_, i) => `--ck-h-${i + 1}`);
const RINGS = ["--ck-a-l", "--ck-a-c", "--ck-b-l", "--ck-b-c", "--ck-ink-l", "--ck-ink-c"];

test("アプリの色はサイト (site/camelot-tokens.css) と同じ値", () => {
  const appDark = tokens(appCss, ":root");
  const siteDark = tokens(siteCss, ":root");
  assert.deepEqual(pick(appDark, HUES), pick(siteDark, HUES));
  assert.deepEqual(pick(appDark, RINGS), pick(siteDark, RINGS));
  const sel = ':root[data-theme="light"]';
  assert.deepEqual(pick(tokens(appCss, sel), RINGS), pick(tokens(siteCss, sel), RINGS));
});

// ---- 文字のコントラスト ----

/** OKLCH → sRGB (0..1, ガマット外は切り詰め)。 */
function oklchToRgb(l: number, c: number, hDeg: number): [number, number, number] {
  const h = (hDeg * Math.PI) / 180;
  const a = c * Math.cos(h);
  const b = c * Math.sin(h);
  const l_ = (l + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m_ = (l - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s_ = (l - 0.0894841775 * a - 1.291485548 * b) ** 3;
  const lin = [
    4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_,
    -1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_,
    -0.0041960863 * l_ - 0.7034186147 * m_ + 1.707614701 * s_,
  ];
  const enc = (x: number) => {
    const v = Math.min(1, Math.max(0, x));
    return v <= 0.0031308 ? 12.92 * v : 1.055 * v ** (1 / 2.4) - 0.055;
  };
  return [enc(lin[0]), enc(lin[1]), enc(lin[2])];
}
const hex = (h: string): [number, number, number] => [
  parseInt(h.slice(1, 3), 16) / 255,
  parseInt(h.slice(3, 5), 16) / 255,
  parseInt(h.slice(5, 7), 16) / 255,
];
const lum = ([r, g, b]: [number, number, number]) => {
  const f = (v: number) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
  return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
};
const contrast = (x: [number, number, number], y: [number, number, number]) => {
  const [a, b] = [lum(x), lum(y)].sort((p, q) => q - p);
  return (a + 0.05) / (b + 0.05);
};
const over = (
  fg: [number, number, number],
  alpha: number,
  bg: [number, number, number],
): [number, number, number] => [
  fg[0] * alpha + bg[0] * (1 - alpha),
  fg[1] * alpha + bg[1] * (1 - alpha),
  fg[2] * alpha + bg[2] * (1 - alpha),
];

test("全 24 キーのチップで文字が読める (ライト / ダーク、強調時も 4.5:1 以上)", () => {
  const dark = tokens(appCss, ":root");
  const light = { ...dark, ...tokens(appCss, ':root[data-theme="light"]') };
  // 背景: ダークはアプリの一覧 (--bg #0e1113)、ライトはサイトの白。
  const themes = [
    { name: "dark", t: dark, bg: hex("#0e1113") },
    { name: "light", t: light, bg: hex("#ffffff") },
  ];
  for (const { name, t, bg } of themes) {
    for (const key of ALL_CAMELOT_KEYS) {
      const p = keyColorParts(key)!;
      const h = t[`--ck-h-${p.num}`];
      const r = p.ring.toLowerCase();
      const fill = oklchToRgb(t[`--ck-${r}-l`], t[`--ck-${r}-c`], h);
      // チップの文字はアプリ側の --ck-chip-ink-l (無ければサイトの --ck-ink-l)。
      const ink = oklchToRgb(t["--ck-chip-ink-l"] ?? t["--ck-ink-l"], t["--ck-ink-c"], h);
      for (const alpha of [t["--ck-chip-a"], t["--ck-chip-match-a"]]) {
        const ratio = contrast(ink, over(fill, alpha, bg));
        assert.ok(ratio >= 4.5, `${name} ${key} α${alpha}: ${ratio.toFixed(2)}`);
      }
    }
  }
});
