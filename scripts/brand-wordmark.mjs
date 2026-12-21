// Crateforge のロゴタイプ「Index」(Codex A) のグリフ原本。
//
// 形はデザインどおり (線の太さ・2 つの e の斜めの横棒も含めて) — 描き直さない・細らせない。
// 座標系: キャップの高さ 100 (上端 y=0・ベースライン y=100)、x ハイト 76。丸い字は上下に 2 はみ出す。
// f の肩が y=-5、g のディセンダーが y=130 まで下りる。各グリフの x は字送り (offset) で並べる。
//
// scripts/gen-icon-svg.mjs がここから assets/brand/*.svg・アプリ (src/brand/wordmark.ts)・
// LP (site/index.html, site/assets/wordmark.svg)・ドキュメント (website/src/brand/wordmark.ts)・
// OG 画像を書き出す。形を変えるときはここだけを直して `pnpm gen:og`。

/** 各グリフ: [字送り x, path d (絶対座標のコマンドだけ)]。 */
const C = "M95 24 76.5 34.7C71.4 25 62.5 19 50.8 19 33.6 19 22 32.4 22 50S33.6 81 50.8 81C62.5 81 71.4 75 76.5 65.3L95 76C86.7 92.1 70.2 102 50.8 102 21.9 102 0 79.3 0 50S21.9 -2 50.8 -2C70.2 -2 86.7 7.9 95 24Z";
const r = "M0 24H20V38C24.6 27.5 33.4 22 47 22L43 43H40C26.4 43 21 51 21 64V100H0Z";
const a = "M60 24H80V100H60V91C54.6 98 46.5 102 36 102 15.1 102 0 84.6 0 62S15.1 22 36 22C46.5 22 54.6 26 60 33ZM40.4 41C29 41 21 50 21 62S29 83 40.4 83 60 74 60 62 51.8 41 40.4 41Z";
const t = "M11 11 32 -1V24H51V42H32V70C32 79 35.4 82 44.5 82H51V100H39C19 100 11 91.6 11 72V42H0V24H11Z";
const e = "M21.5 73C25.2 81.3 32 85 41.4 85 50.2 85 56.5 81.6 61 75L77 84.2C69.8 95.7 57.4 102 41 102 16.9 102 0 85.6 0 62 0 39 16.6 22 39.6 22 62.8 22 78 38.2 78 61ZM19.5 58.5 57.8 50.4C54.9 42.5 48.2 37.5 39.6 37.5 28.5 37.5 20.6 45.5 19.5 58.5Z";
const f = "M11 100V42H0V24H11V22C11 4.5 21.3 -5 40.8 -5H53V13H43C35.7 13 32 16 32 22V24H51V42H32V100Z";
const o = "M40.5 22C63.4 22 81 39.4 81 62S63.4 102 40.5 102 0 84.6 0 62 17.6 22 40.5 22ZM40.5 41C29.3 41 21 50 21 62S29.3 83 40.5 83 60 74 60 62 51.7 41 40.5 41Z";
const g = "M60 24H80V92C80 116.4 64.1 130 39.4 130 22.3 130 9.4 123.4 2.6 111.7L20 101.7C24 108.1 30.2 112 39.8 112 52 112 59.5 105.4 59.5 93V88C54.4 94.8 46.3 98.5 36.1 98.5 15.6 98.5 0 82 0 60.2S15.6 22 36.1 22C46.3 22 54.4 25.7 60 32.5ZM40.4 40.5C29 40.5 21 49 21 60.2S29 80 40.4 80 60 71.5 60 60.2 51.8 40.5 40.4 40.5Z";

const GLYPHS = [
  [0, C],
  [103, r],
  [152, a],
  [242, t],
  [300, e],
  [384, f],
  [436, o],
  [526, r],
  [575, g],
  [664, e],
];

/** 文字の外接矩形 (グリフの座標系)。右端は最後の e (664 + 78)。 */
export const WORDMARK_BOX = { x: 0, y: -5, w: 742, h: 135 };
/** キャップの高さ (ベースラインは y=100)。 */
export const WORDMARK_CAP = 100;
export const WORDMARK_VIEWBOX = `${WORDMARK_BOX.x} ${WORDMARK_BOX.y} ${WORDMARK_BOX.w} ${WORDMARK_BOX.h}`;

const fmt = (n) => String(Math.round(n * 1000) / 1000);

/** 絶対座標の path d を x 方向に dx ずらす (コマンドは M L C S Q T H V Z のみ。A は使っていない)。 */
function shiftX(d, dx) {
  const tokens = d.match(/[A-Za-z]|-?\d*\.?\d+(?:e-?\d+)?/g);
  let out = "";
  let cmd = "";
  let i = 0; // コマンド内の数値の通し番号
  for (const tk of tokens) {
    if (/[A-Za-z]/.test(tk)) {
      if (tk !== tk.toUpperCase() || "MLCSQTHVZ".indexOf(tk) < 0) {
        throw new Error(`unsupported path command: ${tk}`);
      }
      cmd = tk;
      i = 0;
      out += tk;
      continue;
    }
    let v = Number(tk);
    if (cmd === "H") v += dx;
    else if (cmd !== "V" && i % 2 === 0) v += dx;
    i++;
    const s = fmt(v);
    out += (/[\dZ.]$/.test(out) && !/^-/.test(s) ? " " : "") + s;
  }
  return out;
}

/** ロゴタイプ全体を 1 本の path d にしたもの (fill-rule: evenodd)。 */
export const WORDMARK_PATH = GLYPHS.map(([dx, d]) => shiftX(d, dx)).join("");

/** <svg> 要素 (fill は呼び出し側で。既定は currentColor)。 */
export function wordmarkSvg({ fill = "currentColor", attrs = "", title = "Crateforge" } = {}) {
  const t = title ? `<title>${title}</title>` : "";
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${WORDMARK_VIEWBOX}"${attrs ? " " + attrs : ""}>${t}<path fill="${fill}" fill-rule="evenodd" d="${WORDMARK_PATH}"/></svg>`;
}
