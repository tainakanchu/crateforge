// The docs as a Camelot wheel. Every guide page owns one key (1A–12B), set on
// its sidebar entry in astro.config.mjs (`attrs: { "data-key": "4B" }`). Pages
// on harmonically compatible keys (±1 on the same ring, or the same number on
// the other ring) cover related topics. The key colours the page, the sidebar
// row, the hot cues and the "harmonic" links at the bottom.

/** Minimal shape of Starlight's sidebar entries that we rely on. */
type Badge = { text: string; variant?: string; class?: string } | undefined;
export type SidebarLink = {
  type: "link";
  label: string;
  href: string;
  isCurrent: boolean;
  badge: Badge;
  attrs: Record<string, unknown>;
};
type SidebarGroup = { type: "group"; label: string; entries: SidebarEntry[] };
type SidebarEntry = SidebarLink | SidebarGroup;

export type Key = { n: number; ring: "A" | "B" };
export type KeyedLink = SidebarLink & { key: Key; code: string };

export function parseKey(code: unknown): Key | undefined {
  const m = typeof code === "string" ? code.match(/^(1[0-2]|[1-9])([AB])$/) : null;
  return m ? { n: Number(m[1]), ring: m[2] as "A" | "B" } : undefined;
}

export const keyCode = (k: Key) => `${k.n}${k.ring}`;

/** n steps round the wheel (1–12, wrapping). */
export const wrap = (n: number) => ((((n - 1) % 12) + 12) % 12) + 1;

/** Keys you can mix into from `k`: ±1 on the same ring, and the relative key. */
export const harmonicKeys = (k: Key): Key[] => [
  { n: wrap(k.n - 1), ring: k.ring },
  { n: wrap(k.n + 1), ring: k.ring },
  { n: k.n, ring: k.ring === "A" ? "B" : "A" },
];

/** Guide pages in sidebar order, with their keys. External links are dropped. */
export function keyedLinks(sidebar: SidebarEntry[]): KeyedLink[] {
  const out: KeyedLink[] = [];
  const walk = (entries: SidebarEntry[]) => {
    for (const e of entries) {
      if (e.type === "group") walk(e.entries);
      else if (!/^https?:\/\//.test(e.href)) {
        const key = parseKey(e.attrs?.["data-key"]);
        if (key) out.push({ ...e, key, code: keyCode(key) });
      }
    }
  };
  walk(sidebar);
  return out;
}

export function currentLink(sidebar: SidebarEntry[]): KeyedLink | undefined {
  return keyedLinks(sidebar).find((l) => l.isCurrent);
}

/** Other pages that sit on a key compatible with the current page. */
export function harmonicLinks(sidebar: SidebarEntry[]): KeyedLink[] {
  const links = keyedLinks(sidebar);
  const cur = links.find((l) => l.isCurrent);
  if (!cur) return [];
  const want = harmonicKeys(cur.key).map(keyCode);
  return want.flatMap((c) => links.filter((l) => !l.isCurrent && l.code === c));
}

/** CSS that puts the page key on :root (injected into <head> by routeData.ts). */
export const rootKeyCss = (k: Key) => {
  const ring = k.ring.toLowerCase();
  const harm = harmonicKeys(k)
    .map((h) => `[data-key="${keyCode(h)}"]`)
    .join(",");
  return (
    `:root:root{--key-h:var(--ck-h-${k.n});--key-l:var(--ck-${ring}-l);--key-c:var(--ck-${ring}-c)}` +
    // pages you can mix into from here get a ring in the sidebar
    `.sidebar-content a:is(${harm}){--cm-harm:1}`
  );
};

/* ------------------------------------------------------------------------ *
 * Waveform. Drawn from the page's own Markdown so it never changes between
 * builds: each block (paragraph, list, code, heading…) takes horizontal space
 * in proportion to how long it is, and its kind sets the amplitude — a
 * heading hits like a kick, a code block is a flat breakdown, prose rides in
 * the middle. The h2 headings become hot cues A, B, C…
 * ------------------------------------------------------------------------ */

type Block = { kind: "h2" | "h3" | "p" | "list" | "code" | "table" | "quote"; len: number; lines: number };

function blocks(body: string): Block[] {
  const src = body.replace(/^---[\s\S]*?---/, "").replace(/\r\n/g, "\n");
  const out: Block[] = [];
  const parts: string[] = [];
  // keep fenced code blocks whole, split the rest on blank lines
  const fence = /```[\s\S]*?```/g;
  let last = 0;
  for (const m of src.matchAll(fence)) {
    parts.push(...src.slice(last, m.index).split(/\n\s*\n/));
    parts.push(m[0]);
    last = (m.index ?? 0) + m[0].length;
  }
  parts.push(...src.slice(last).split(/\n\s*\n/));
  for (const raw of parts) {
    const s = raw.trim();
    if (!s || /^import\s/.test(s) || /^<\/?[A-Z]/.test(s)) continue;
    const lines = s.split("\n").length;
    const len = s.replace(/\[([^\]]*)\]\([^)]*\)/g, "$1").length;
    if (s.startsWith("```")) out.push({ kind: "code", len, lines: lines + 1 });
    else if (/^## /.test(s)) {
      out.push({ kind: "h2", len, lines: 2 });
      const rest = s.split("\n").slice(1).join("\n").trim();
      if (rest) out.push({ kind: "p", len: rest.length, lines: Math.ceil(rest.length / 60) });
    } else if (/^###+ /.test(s)) out.push({ kind: "h3", len, lines: 2 });
    else if (/^\|/.test(s)) out.push({ kind: "table", len, lines: lines * 1.4 });
    else if (/^>/.test(s)) out.push({ kind: "quote", len, lines: Math.ceil(len / 60) + 1 });
    else if (/^(\s*[-*]|\s*\d+\.)\s/.test(s)) out.push({ kind: "list", len, lines: lines + Math.ceil(len / 120) });
    else out.push({ kind: "p", len, lines: Math.ceil(len / 60) + 0.5 });
  }
  return out;
}

/** Small deterministic "noise" so bars have texture without randomness. */
const grain = (i: number, b: number) => (((i * 7919 + b * 104729 + 17) % 101) / 101);

export type Wave = { bars: number[]; cues: number[] };

export function waveform(body: string | undefined, count = 300): Wave {
  const bl = blocks(body ?? "");
  if (bl.length === 0) return { bars: [], cues: [] };
  const total = bl.reduce((a, b) => a + b.lines, 0);
  const cues: number[] = [];
  const starts: number[] = [];
  let acc = 0;
  for (const b of bl) {
    starts.push(acc / total);
    if (b.kind === "h2") cues.push(acc / total);
    acc += b.lines;
  }
  const bars: number[] = [];
  let bi = 0;
  for (let i = 0; i < count; i++) {
    const x = (i + 0.5) / count;
    while (bi < bl.length - 1 && starts[bi + 1] <= x) bi++;
    const b = bl[bi];
    const g = grain(i, bi);
    let a: number;
    switch (b.kind) {
      case "h2":
        a = 0.92 + 0.08 * g;
        break;
      case "h3":
        a = 0.7 + 0.15 * g;
        break;
      case "code":
        a = 0.18 + 0.1 * g;
        break;
      case "table":
        a = 0.45 + 0.25 * ((i % 3) / 2);
        break;
      case "list":
        a = 0.4 + 0.35 * g;
        break;
      case "quote":
        a = 0.3 + 0.2 * g;
        break;
      default:
        a = 0.3 + 0.4 * Math.min(1, b.len / 360) + 0.22 * g;
    }
    bars.push(Math.round(Math.min(1, a) * 100) / 100);
  }
  return { bars, cues };
}

export const cueLetter = (i: number) => String.fromCharCode(65 + (i % 26));

type Lang = "ja" | "en" | "zh-TW";
const pick = (lang: string): Lang =>
  lang.startsWith("zh") ? "zh-TW" : lang.startsWith("en") ? "en" : "ja";

const STRINGS = {
  ja: { key: "キー", harmonic: "ハーモニック", cue: "ホットキュー", wheel: "ガイドのキー" },
  en: { key: "Key", harmonic: "Harmonic", cue: "Hot cue", wheel: "Guide keys" },
  "zh-TW": { key: "調性", harmonic: "和聲相容", cue: "熱點", wheel: "指南的調性" },
} as const;

export const t = (lang: string) => STRINGS[pick(lang)];

export type Release = { version: string; date: string; ja: string[]; en: string[]; url: string };

/** Release data injected at build time by astro.config.mjs (from CHANGELOG.md). */
export const release: Release = __CF_RELEASE__;
