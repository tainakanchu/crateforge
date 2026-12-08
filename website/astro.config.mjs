// @ts-check
import { defineConfig } from "astro/config";
import starlight from "@astrojs/starlight";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

// The docs frame shows the latest release (header read-out, and the middle of
// the wheel on the splash page). Read it from the repo's CHANGELOG.md at build
// time so it never drifts from the real release.
const REPO = "https://github.com/tainakanchu/crateforge";
function readRelease() {
  const root = fileURLToPath(new URL("..", import.meta.url));
  let version = "";
  try {
    version = JSON.parse(readFileSync(root + "package.json", "utf8")).version ?? "";
  } catch {}
  const empty = { version: version ? `v${version}` : "", date: "", ja: [], en: [], url: `${REPO}/releases/latest` };
  let log = "";
  try {
    log = readFileSync(root + "CHANGELOG.md", "utf8");
  } catch {
    return empty;
  }
  // First released section: "## [v0.24.0] - 2026-12-07" (skips [Unreleased]).
  const m = log.match(/^## \[(v[\d.]+[^\]]*)\] - (\S+)\s*$([\s\S]*?)(?=^## \[|(?![\s\S]))/m);
  if (!m) return empty;
  const [, tag, date, body] = m;
  const titles = (block) =>
    [...(block ?? "").matchAll(/^- \*\*(.+?)\*\*/gm)].map((x) => x[1].replace(/`/g, ""));
  const ja = body.split(/^### English\s*$/m)[0];
  const en = body.split(/^### English\s*$/m)[1];
  return { version: tag, date, ja: titles(ja), en: titles(en), url: `${REPO}/releases/tag/${tag}` };
}
const release = readRelease();

// GitHub Pages serves the LP (site/) at the repo root
// (https://tainakanchu.github.io/crateforge/) and these docs live under
// /crateforge/docs/. So site = the user/org origin and base = /crateforge/docs.
export default defineConfig({
  site: "https://tainakanchu.github.io",
  base: "/crateforge/docs",
  vite: {
    define: { __CF_RELEASE__: JSON.stringify(release) },
    // camelot-tokens.css lives in ../site (shared with the LP).
    server: { fs: { allow: [".."] } },
  },
  integrations: [
    starlight({
      title: "Crateforge Docs",
      defaultLocale: "root",
      locales: {
        root: { label: "日本語", lang: "ja" },
        en: { label: "English", lang: "en" },
        "zh-tw": { label: "繁體中文", lang: "zh-TW" },
      },
      social: [
        {
          icon: "github",
          label: "GitHub",
          href: "https://github.com/tainakanchu/crateforge",
        },
      ],
      editLink: {
        baseUrl:
          "https://github.com/tainakanchu/crateforge/edit/main/website/",
      },
      // Camelot frame: each page owns a key (data-key on its sidebar entry
      // below); the key's colour runs through the page. Reading column, search
      // and code stay as Starlight draws them.
      // (Local full-text search via pagefind is enabled by default.)
      customCss: ["../site/camelot-tokens.css", "./src/styles/camelot.css"],
      routeMiddleware: "./src/routeData.ts",
      components: {
        SiteTitle: "./src/components/SiteTitle.astro",
        Header: "./src/components/Header.astro",
        PageTitle: "./src/components/PageTitle.astro",
        Pagination: "./src/components/Pagination.astro",
        MobileTableOfContents: "./src/components/MobileTableOfContents.astro",
        Hero: "./src/components/Hero.astro",
      },
      expressiveCode: {
        themes: ["github-dark", "github-light"],
        styleOverrides: {
          borderRadius: "4px",
          borderColor: "var(--cm-line-2)",
          codeFontFamily: "var(--__sl-font-mono)",
          uiFontFamily: "var(--__sl-font-mono)",
          frames: {
            shadowColor: "transparent",
            editorActiveTabIndicatorTopColor: "var(--key)",
            editorActiveTabIndicatorBottomColor: "transparent",
            terminalTitlebarDotsOpacity: "0.35",
          },
        },
      },
      // Each page's Camelot key (1A–12B). Related pages sit on compatible keys
      // (±1 on the same ring, or the same number on the other ring); the LP's
      // wheel (site/index.html) uses the same keys for the same topics.
      sidebar: [
        {
          // Link back to the LP at the site root. Use an absolute URL so
          // Starlight treats it as external and does NOT prepend the docs
          // base (/crateforge/docs) or the locale segment.
          label: "← Crateforge",
          link: "https://tainakanchu.github.io/crateforge/",
          attrs: { target: "_self" },
          translations: {
            en: "← Crateforge",
            "zh-TW": "← Crateforge",
          },
        },
        {
          label: "ガイド",
          translations: {
            en: "Guide",
            "zh-TW": "指南",
          },
          items: [
            {
              slug: "index",
              attrs: { "data-key": "1B" },
              label: "はじめに",
              translations: { en: "Introduction", "zh-TW": "開始使用" },
            },
            {
              slug: "guide/install",
              attrs: { "data-key": "1A" },
              label: "インストール",
              translations: { en: "Install", "zh-TW": "安裝" },
            },
            {
              slug: "guide/import",
              attrs: { "data-key": "2A" },
              label: "ライブラリ取り込み",
              translations: { en: "Import library", "zh-TW": "匯入音樂庫" },
            },
            {
              slug: "guide/playback",
              attrs: { "data-key": "5B" },
              label: "再生・キュー・Crate",
              translations: {
                en: "Playback, queue & crate",
                "zh-TW": "播放・佇列・Crate",
              },
            },
            {
              slug: "guide/smart-playlists",
              attrs: { "data-key": "6B" },
              label: "スマートプレイリスト",
              translations: {
                en: "Smart playlists",
                "zh-TW": "智慧播放清單",
              },
            },
            {
              slug: "guide/customize",
              attrs: { "data-key": "7B" },
              label: "表示のカスタマイズ",
              translations: {
                en: "Customize the view",
                "zh-TW": "自訂顯示",
              },
            },
            {
              slug: "guide/dj-analysis",
              attrs: { "data-key": "4B" },
              label: "DJ 解析",
              translations: { en: "DJ analysis", "zh-TW": "DJ 解析" },
            },
            {
              slug: "guide/activity",
              label: "操作履歴と元に戻す",
              translations: {
                en: "Activity history & undo",
                "zh-TW": "操作歷史與復原",
              },
            },
            {
              slug: "guide/api-server",
              attrs: { "data-key": "5A" },
              label: "内蔵 API サーバー",
              translations: {
                en: "Built-in API server",
                "zh-TW": "內建 API 伺服器",
              },
            },
            {
              slug: "guide/mobile",
              attrs: { "data-key": "7A" },
              label: "モバイル",
              translations: { en: "Mobile", "zh-TW": "行動裝置" },
            },
            {
              slug: "guide/convert",
              attrs: { "data-key": "3A" },
              label: "フォーマット変換",
              translations: {
                en: "Format conversion",
                "zh-TW": "格式轉換",
              },
            },
            {
              slug: "guide/usb-export",
              attrs: { "data-key": "4A" },
              label: "USB 書き出し（CDJ）",
              badge: { text: { ja: "実験的", en: "Experimental", "zh-TW": "實驗性" }, variant: "caution" },
              translations: {
                en: "USB export (CDJ)",
                "zh-TW": "USB 匯出（CDJ）",
              },
            },
          ],
        },
      ],
    }),
  ],
});
