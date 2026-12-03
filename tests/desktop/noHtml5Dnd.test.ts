import { test } from "vitest";
import assert from "node:assert/strict";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative } from "node:path";

// アプリ内で HTML5 DnD (draggable / dataTransfer / onDrop など) を使わない (docs/drag-out/design.md §8)。
// Tauri のネイティブ drag-drop ハンドラがある Windows / macOS では、ページ内の dragover / drop が届かないため。
// 曲のドラッグは OS のファイルドラッグ (selfDragController)、それ以外の並べ替えは PointerEvent で行う。

const ROOT = join(__dirname, "..", "..", "src");

function files(dir: string): string[] {
  const out: string[] = [];
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) out.push(...files(p));
    else if (/\.(ts|tsx)$/.test(name)) out.push(p);
  }
  return out;
}

/** コメントを空白に置き換える (行番号は保つ)。説明文の中の単語を誤検知しないため。 */
export function stripComments(src: string): string {
  return src
    .replace(/\/\*[\s\S]*?\*\//g, (m) => m.replace(/[^\n]/g, " "))
    .replace(/(^|[^:"'`\\])\/\/.*$/gm, (_m, pre: string) => pre);
}

/** 違反を返す。許可しているもの:
 * - `draggable={false}`: ドラッグを止める側の指定 (Cover.tsx の画像など)。
 * - `onDragStart`: ハンドラが preventDefault するものだけ (行コンテナの `preventNativeDrag`、InlineEditInput の入力欄)。
 *   ブラウザ自身の HTML5 ドラッグ (画像・選択文字) を始めさせないための指定で、DnD を使うものではない。
 */
export function html5DndViolations(code: string): string[] {
  const out: string[] = [];
  const lines = code.split("\n");
  lines.forEach((line, i) => {
    const at = `line ${i + 1}`;
    if (/\bdataTransfer\b/.test(line)) out.push(`${at}: dataTransfer`);
    if (/\bon(Drop|DragOver|DragEnter|DragLeave|DragEnd|Drag|DragExit)\s*=/.test(line)) {
      out.push(`${at}: ${line.trim()}`);
    }
    if (/addEventListener\(\s*["'](drop|dragover|dragenter|dragleave|dragstart|dragend|drag)["']/.test(line)) {
      out.push(`${at}: addEventListener(drag*)`);
    }
    for (const m of line.matchAll(/\bdraggable\b(\s*=\s*(\{[^}]*\}|"[^"]*"|'[^']*'))?/g)) {
      if (!/^\s*=\s*\{\s*false\s*\}$/.test(m[1] ?? "")) out.push(`${at}: ${m[0]}`);
    }
    if (/\bonDragStart\s*=/.test(line)) {
      const window = lines.slice(i, i + 5).join("\n");
      const ok =
        /onDragStart\s*=\s*\{\s*preventNativeDrag\s*\}/.test(line) || /preventDefault\(\)/.test(window);
      if (!ok) out.push(`${at}: onDragStart without preventDefault`);
    }
  });
  return out;
}

test("src/ に HTML5 DnD が残っていない", () => {
  const bad: string[] = [];
  for (const f of files(ROOT)) {
    const v = html5DndViolations(stripComments(readFileSync(f, "utf8")));
    for (const x of v) bad.push(`${relative(ROOT, f)} ${x}`);
  }
  assert.deepEqual(bad, []);
});

test("検査そのもの: draggable={false} と preventDefault だけの onDragStart は許可、それ以外は検出", () => {
  assert.deepEqual(html5DndViolations(`<img draggable={false} />`), []);
  assert.deepEqual(html5DndViolations(`<div onDragStart={preventNativeDrag} />`), []);
  assert.deepEqual(
    html5DndViolations(`<input onDragStart={(e) => {\n  e.stopPropagation();\n  e.preventDefault();\n}} />`),
    [],
  );
  assert.equal(html5DndViolations(`<div draggable />`).length, 1);
  assert.equal(html5DndViolations(`<div draggable={!editing} />`).length, 1);
  assert.equal(html5DndViolations(`<div draggable="true" />`).length, 1);
  assert.equal(html5DndViolations(`<div onDrop={f} />`).length, 1);
  assert.equal(html5DndViolations(`<div onDragOver={(e) => e.preventDefault()} />`).length, 1);
  assert.equal(html5DndViolations(`e.dataTransfer.setData("x", "y")`).length, 1);
  assert.equal(html5DndViolations(`<div onDragStart={(e) => setIdx(1)} />`).length, 1);
  assert.equal(html5DndViolations(`el.addEventListener("dragover", f)`).length, 1);
  // Tauri の onDragDropEvent は対象外。
  assert.deepEqual(html5DndViolations(`webview.onDragDropEvent(async (event) => {})`), []);
  // コメントの中の単語は数えない。
  assert.deepEqual(html5DndViolations(stripComments(`// draggable は使わない (dataTransfer も)\nconst a = 1;`)), []);
});
