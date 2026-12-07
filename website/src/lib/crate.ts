// Helpers for the "crate" frame around the docs: every guide page is a
// divider card in the bin (the sidebar), and its title area reads like a row
// in a DJ library. Everything shown there is derived from real data — the
// sidebar order, the page's headings and its text length — never invented.

/** Minimal shape of Starlight's sidebar entries that we rely on. */
type Badge = { text: string; variant?: string; class?: string } | undefined;
type SidebarLink = {
  type: "link";
  label: string;
  href: string;
  isCurrent: boolean;
  badge: Badge;
};
type SidebarGroup = { type: "group"; label: string; entries: SidebarEntry[] };
type SidebarEntry = SidebarLink | SidebarGroup;

/**
 * Guide pages in sidebar order. External links (the "← Crateforge" link back
 * to the LP) are not part of the bin, so they are dropped.
 */
export function guideLinks(sidebar: SidebarEntry[]): SidebarLink[] {
  const out: SidebarLink[] = [];
  const walk = (entries: SidebarEntry[]) => {
    for (const e of entries) {
      if (e.type === "group") walk(e.entries);
      else if (!/^https?:\/\//.test(e.href)) out.push(e);
    }
  };
  walk(sidebar);
  return out;
}

export const pad2 = (n: number) => String(n).padStart(2, "0");

/**
 * Rough reading time in seconds. CJK text is counted per character and other
 * text per word; fenced code is skipped (it is copied, not read). Rounded to
 * 15 s so it reads like a track length without pretending to be precise.
 */
export function readingSeconds(body: string | undefined, lang: string): number {
  if (!body) return 0;
  const text = body
    .replace(/^---[\s\S]*?---/, "")
    .replace(/```[\s\S]*?```/g, " ")
    .replace(/<[^>]+>/g, " ")
    .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/[#>*_`|:-]/g, " ");
  const cjk = (text.match(/[぀-ヿ㐀-鿿豈-﫿]/g) || []).length;
  const words = (text.replace(/[぀-ヿ㐀-鿿豈-﫿]/g, " ").match(/[A-Za-z0-9][\w'./-]*/g) || []).length;
  const cjkPerMin = lang.startsWith("zh") ? 450 : 550;
  const minutes = cjk / cjkPerMin + words / 220;
  return Math.max(15, Math.round((minutes * 60) / 15) * 15);
}

export const mmss = (s: number) => `${Math.floor(s / 60)}:${pad2(s % 60)}`;

type Lang = "ja" | "en" | "zh-TW";
const pick = (lang: string): Lang =>
  lang.startsWith("zh") ? "zh-TW" : lang.startsWith("en") ? "en" : "ja";

const STRINGS = {
  ja: {
    track: "トラック",
    cues: "見出しの数",
    read: "読了の目安",
    min: (s: number) => `約 ${Math.max(1, Math.round(s / 60))} 分`,
    bin: "ガイドの一覧",
    peel: "シールをめくる",
    peeled: "シールを戻す",
    release: "最新リリース",
    allChanges: "変更点をすべて見る",
    more: (n: number) => `ほか ${n} 件`,
    notesLang: "",
    nowPlaying: "NOW PLAYING",
  },
  en: {
    track: "Track",
    cues: "Sections",
    read: "Reading time",
    min: (s: number) => `about ${Math.max(1, Math.round(s / 60))} min`,
    bin: "All guides",
    peel: "Peel the sticker",
    peeled: "Stick it back",
    release: "Latest release",
    allChanges: "See every change",
    more: (n: number) => `+${n} more`,
    notesLang: "",
    nowPlaying: "NOW PLAYING",
  },
  "zh-TW": {
    track: "曲目",
    cues: "章節數",
    read: "閱讀時間",
    min: (s: number) => `約 ${Math.max(1, Math.round(s / 60))} 分鐘`,
    bin: "所有指南",
    peel: "撕開貼紙",
    peeled: "貼回去",
    release: "最新版本",
    allChanges: "查看所有變更",
    more: (n: number) => `另有 ${n} 項`,
    // CHANGELOG has ja and en blocks only; zh-TW shows the English one.
    notesLang: "English",
    nowPlaying: "NOW PLAYING",
  },
} as const;

export const t = (lang: string) => STRINGS[pick(lang)];

export type Release = {
  version: string;
  date: string;
  ja: string[];
  en: string[];
  url: string;
};

/** Release data injected at build time by astro.config.mjs (from CHANGELOG.md). */
export const release: Release = __CF_RELEASE__;

export const releaseNotes = (lang: string) =>
  pick(lang) === "ja" ? release.ja : release.en;
