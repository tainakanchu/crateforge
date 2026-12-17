// Crateforge ランディングページ — 言語切替・テーマ・Camelot ホイール・最新リリース
// 依存ゼロのバニラ JS。

/* ============================================================
   多言語辞書 (日本語 / English / 繁體中文)
   機能 (f.*) はホイールのスロットと一覧の両方に使う。
   ============================================================ */
const BASE = {
  ja: {
    "nav.theme": "ライト / ダーク切り替え",
    "nav.docs": "ドキュメント",
    "nav.download": "ダウンロード",
    "wheel.label": "機能のホイール",
    "hero.subtitle":
      "iTunes 風 音楽管理デスクトップアプリ。DJ のための解析・類似度選曲・iTunes XML 互換・CD リッピング・ローカル再生まで、この 1 本で完結。",
    "hero.download": "ダウンロード",
    "hero.docs": "ドキュメントを読む",
    "hero.platforms": "Windows · macOS · Linux 対応",
    "f.more": "ドキュメント",
    "ai.title": "AI と組む DJ 選曲",
    "ai.desc":
      "ローカル HTTP API サーバーを内蔵。Claude Code プラグイン dj-curator から「インプット → コンセプト → DJ 選曲の叩き台」を生成します。AI は候補プールの選定に集中し、曲順は GUI で人間が詰める方針です。",
    "ai.step1": "# プラグインマーケットプレイスを追加",
    "ai.step2": "# dj-curator プラグインを導入",
    "ai.step3": "# コンセプトから選曲の叩き台を生成",
    "ai.readme": "dj-curator の詳細を見る",
    "download.title": "ダウンロード",
    "download.win.desc": ".exe / portable .zip / .msi / setup .exe",
    "download.mac.desc": ".dmg (Apple Silicon)",
    "download.linux.desc": ".AppImage / .deb",
    "download.cta": "最新リリースをダウンロード",
    "download.docs": "インストール手順を読む",
    "download.note": "ビルドは Nix (flake.nix) で完結します。",
    "footer.license": "MIT License © 2026 tainakanchu",
  },
  en: {
    "nav.theme": "Toggle light / dark",
    "nav.docs": "Docs",
    "nav.download": "Download",
    "wheel.label": "Feature wheel",
    "hero.subtitle":
      "An iTunes-style music manager for desktop. DJ analysis, similarity-based selection, iTunes XML compatibility, CD ripping, and local playback — all in one app.",
    "hero.download": "Download",
    "hero.docs": "Read the docs",
    "hero.platforms": "Available for Windows · macOS · Linux",
    "f.more": "Docs",
    "ai.title": "DJ curation, paired with AI",
    "ai.desc":
      "A built-in local HTTP API server lets the dj-curator Claude Code plugin turn an input into a concept and then a DJ starting set. The AI focuses on selecting the candidate pool, while you refine the track order in the GUI.",
    "ai.step1": "# Add the plugin marketplace",
    "ai.step2": "# Install the dj-curator plugin",
    "ai.step3": "# Generate a starting set from a concept",
    "ai.readme": "Learn more about dj-curator",
    "download.title": "Download",
    "download.win.desc": ".exe / portable .zip / .msi / setup .exe",
    "download.mac.desc": ".dmg (Apple Silicon)",
    "download.linux.desc": ".AppImage / .deb",
    "download.cta": "Download Latest Release",
    "download.docs": "Read the install guide",
    "download.note": "Builds are fully handled by Nix (flake.nix).",
    "footer.license": "MIT License © 2026 tainakanchu",
  },
  "zh-Hant": {
    "nav.theme": "切換淺色 / 深色",
    "nav.docs": "文件",
    "nav.download": "下載",
    "wheel.label": "功能轉盤",
    "hero.subtitle":
      "iTunes 風格的音樂管理桌面應用程式。DJ 分析、相似度選曲、iTunes XML 相容、CD 擷取到本機播放，一套全包。",
    "hero.download": "下載",
    "hero.docs": "閱讀文件",
    "hero.platforms": "支援 Windows · macOS · Linux",
    "f.more": "文件",
    "ai.title": "與 AI 協作的 DJ 選曲",
    "ai.desc":
      "內建本機 HTTP API 伺服器，讓 Claude Code 外掛 dj-curator 將輸入轉化為概念，再產生 DJ 選曲草稿。AI 專注於挑選候選曲庫，而曲目順序則由你在 GUI 中細修。",
    "ai.step1": "# 新增外掛市集",
    "ai.step2": "# 安裝 dj-curator 外掛",
    "ai.step3": "# 從概念產生選曲草稿",
    "ai.readme": "深入了解 dj-curator",
    "download.title": "下載",
    "download.win.desc": ".exe / 可攜式 .zip / .msi / setup .exe",
    "download.mac.desc": ".dmg (Apple Silicon)",
    "download.linux.desc": ".AppImage / .deb",
    "download.cta": "下載最新版本",
    "download.docs": "閱讀安裝指南",
    "download.note": "建置完全由 Nix (flake.nix) 處理。",
    "footer.license": "MIT License © 2026 tainakanchu",
  },
};
const FEATURES = {
  "ja": {
    "f.library.t": "大きなライブラリでも軽い",
    "f.library.s": "ライブラリ",
    "f.library.d": "SQLite (WAL) + 索引で 10,000+ トラックでも快適。リストは仮想化して軽くスクロール。",
    "f.import.t": "取り込み",
    "f.import.s": "取り込み",
    "f.import.d": "iTunes / Music の Library.xml とフォルダ・ファイルを取り込み。FLAC / MP3 / M4A / WAV / Ogg / Opus / AIFF のタグを読み取ります。",
    "f.cd.t": "CD リッピング",
    "f.cd.s": "CD",
    "f.cd.d": "cdparanoia + flac / lame / ffmpeg。MusicBrainz で曲情報、Cover Art Archive でジャケットを自動取得。",
    "f.convert.t": "フォーマット変換",
    "f.convert.s": "変換",
    "f.convert.d": "ffmpeg で MP3 / AAC / Opus / FLAC / ALAC / WAV に変換。タグとカバーアートを引き継ぎます。",
    "f.similar.t": "類似度選曲",
    "f.similar.s": "類似度",
    "f.similar.d": "解析値から似た雰囲気の曲を提案。ハーモニックな次の一手を手繰り寄せます。",
    "f.usb.t": "USB 書き出し（CDJ）",
    "f.usb.s": "USB",
    "f.usb.d": "プレイリストを CDJ / XDJ で読める USB に書き出し。Traktor のキューとグリッドも取り込みます。実験的機能。",
    "f.analysis.t": "DJ 解析",
    "f.analysis.s": "DJ 解析",
    "f.analysis.d": "純 Rust の DSP で BPM / Key (Camelot) / Energy / ラウドネスを解析。",
    "f.api.t": "内蔵 API サーバー",
    "f.api.s": "API",
    "f.api.d": "ローカル HTTP API（トークン / ペアリング）。iPad などから操作できるリモコン Web UI 付き。",
    "f.playback.t": "再生・キュー・Crate",
    "f.playback.s": "再生",
    "f.playback.d": "rodio (symphonia) で各種フォーマットを直接デコード。Up Next キューと DJ 選曲用の Crate。",
    "f.ai.t": "AI 選曲",
    "f.ai.s": "AI",
    "f.ai.d": "Claude Code プラグイン dj-curator が内蔵 API からライブラリを読み、選曲の叩き台をプレイリストにします。",
    "f.playlists.t": "プレイリスト",
    "f.playlists.s": "プレイリスト",
    "f.playlists.d": "フォルダ階層・並べ替え・複数選択で追加。条件で中身が決まるスマートプレイリスト。",
    "f.mobile.t": "モバイル",
    "f.mobile.s": "モバイル",
    "f.mobile.d": "QR で接続して端末で再生・リモコン。オフライン DL / 閲覧 / 再生にも対応。",
    "f.customize.t": "表示と検索",
    "f.customize.s": "表示",
    "f.customize.d": "列・行高・カバーを調整。検索構文とキーボードショートカット。"
  },
  "en": {
    "f.library.t": "Stays light with large libraries",
    "f.library.s": "Library",
    "f.library.d": "SQLite (WAL) + indexes stay smooth past 10,000+ tracks. Rows are virtualized for light scrolling.",
    "f.import.t": "Import",
    "f.import.s": "Import",
    "f.import.d": "Import an iTunes / Music Library.xml, folders and files. Reads tags from FLAC / MP3 / M4A / WAV / Ogg / Opus / AIFF.",
    "f.cd.t": "CD ripping",
    "f.cd.s": "CD",
    "f.cd.d": "cdparanoia + flac / lame / ffmpeg. Track info from MusicBrainz, cover art from the Cover Art Archive.",
    "f.convert.t": "Format conversion",
    "f.convert.s": "Convert",
    "f.convert.d": "Convert to MP3 / AAC / Opus / FLAC / ALAC / WAV with ffmpeg. Tags and cover art carry over.",
    "f.similar.t": "Similar tracks",
    "f.similar.s": "Similar",
    "f.similar.d": "Suggests tracks with a similar feel from the analysis, so the next harmonic move is close at hand.",
    "f.usb.t": "USB export (CDJ)",
    "f.usb.s": "USB",
    "f.usb.d": "Write playlists to a USB stick that CDJ / XDJ players can read, with Traktor cues and grids. Experimental.",
    "f.analysis.t": "DJ analysis",
    "f.analysis.s": "Analysis",
    "f.analysis.d": "Pure-Rust DSP for BPM / Key (Camelot) / Energy / loudness.",
    "f.api.t": "Built-in API server",
    "f.api.s": "API",
    "f.api.d": "A local HTTP API (token / pairing), with a remote-control web UI for an iPad and the like.",
    "f.playback.t": "Playback, queue & crate",
    "f.playback.s": "Playback",
    "f.playback.d": "Decodes formats directly via rodio (symphonia). An Up Next queue and a Crate for DJ picks.",
    "f.ai.t": "AI curation",
    "f.ai.s": "AI",
    "f.ai.d": "The dj-curator Claude Code plugin reads your library through the built-in API and drafts a set as a playlist.",
    "f.playlists.t": "Playlists",
    "f.playlists.s": "Playlists",
    "f.playlists.d": "Folders, reordering and multi-select add, plus smart playlists whose contents follow your rules.",
    "f.mobile.t": "Mobile",
    "f.mobile.s": "Mobile",
    "f.mobile.d": "Connect with a QR code to play on the phone or use it as a remote. Offline download, browse and play.",
    "f.customize.t": "View & search",
    "f.customize.s": "View",
    "f.customize.d": "Tune columns, row height and cover size. Search syntax and keyboard shortcuts."
  },
  "zh-Hant": {
    "f.library.t": "音樂庫再大也輕快",
    "f.library.s": "音樂庫",
    "f.library.d": "SQLite (WAL) + 索引，超過 10,000 首曲目也順暢。列表虛擬化，捲動輕快。",
    "f.import.t": "匯入",
    "f.import.s": "匯入",
    "f.import.d": "匯入 iTunes / Music 的 Library.xml、資料夾與檔案。讀取 FLAC / MP3 / M4A / WAV / Ogg / Opus / AIFF 的標籤。",
    "f.cd.t": "CD 擷取",
    "f.cd.s": "CD",
    "f.cd.d": "cdparanoia + flac / lame / ffmpeg。透過 MusicBrainz 取得曲目資訊，Cover Art Archive 自動取得封面。",
    "f.convert.t": "格式轉換",
    "f.convert.s": "轉換",
    "f.convert.d": "以 ffmpeg 轉換為 MP3 / AAC / Opus / FLAC / ALAC / WAV，保留標籤與封面。",
    "f.similar.t": "相似度選曲",
    "f.similar.s": "相似度",
    "f.similar.d": "依分析數值推薦氛圍相近的曲目，快速找到和聲相容的下一首。",
    "f.usb.t": "USB 匯出（CDJ）",
    "f.usb.s": "USB",
    "f.usb.d": "將播放清單寫入 CDJ / XDJ 可讀取的 USB，並匯入 Traktor 的 Cue 與節拍格線。實驗性功能。",
    "f.analysis.t": "DJ 分析",
    "f.analysis.s": "分析",
    "f.analysis.d": "以純 Rust DSP 分析 BPM / Key (Camelot) / Energy / 響度。",
    "f.api.t": "內建 API 伺服器",
    "f.api.s": "API",
    "f.api.d": "本機 HTTP API（權杖 / 配對），附可從 iPad 等裝置操作的遙控 Web UI。",
    "f.playback.t": "播放・佇列・Crate",
    "f.playback.s": "播放",
    "f.playback.d": "以 rodio (symphonia) 直接解碼多種格式。Up Next 佇列與 DJ 選曲用的 Crate。",
    "f.ai.t": "AI 選曲",
    "f.ai.s": "AI",
    "f.ai.d": "Claude Code 外掛 dj-curator 透過內建 API 讀取音樂庫，將選曲草稿做成播放清單。",
    "f.playlists.t": "播放清單",
    "f.playlists.s": "播放清單",
    "f.playlists.d": "資料夾階層、重新排序與多選加入，以及依條件自動決定內容的智慧播放清單。",
    "f.mobile.t": "行動裝置",
    "f.mobile.s": "行動",
    "f.mobile.d": "以 QR 連線，在裝置上播放或當作遙控器。支援離線下載 / 瀏覽 / 播放。",
    "f.customize.t": "顯示與搜尋",
    "f.customize.s": "顯示",
    "f.customize.d": "調整欄位、列高與封面。搜尋語法與鍵盤快捷鍵。"
  }
};
const I18N = {};
for (const lang of Object.keys(BASE)) I18N[lang] = { ...BASE[lang], ...FEATURES[lang] };

/* ============================================================
   言語の決定・適用
   ============================================================ */
const SUPPORTED = ["ja", "en", "zh-Hant"];
const STORAGE_KEY = "crateforge-lang";
// LP の言語 → ドキュメントのロケール（ja はルート）
const DOCS_PREFIX = { ja: "./docs/", en: "./docs/en/", "zh-Hant": "./docs/zh-tw/" };

const store = {
  get(k) {
    try {
      return localStorage.getItem(k);
    } catch {
      return null;
    }
  },
  set(k, v) {
    try {
      localStorage.setItem(k, v);
    } catch {}
  },
};

let currentLang = "ja";
const listeners = [];

function detectLang() {
  const saved = store.get(STORAGE_KEY);
  if (saved && SUPPORTED.includes(saved)) return saved;
  const nav = (navigator.language || "en").toLowerCase();
  if (nav.startsWith("ja")) return "ja";
  if (nav.startsWith("zh")) return "zh-Hant";
  return "en";
}

function applyLang(lang) {
  if (!SUPPORTED.includes(lang)) lang = "en";
  currentLang = lang;
  const dict = I18N[lang];
  document.documentElement.lang = lang;
  document.querySelectorAll("[data-i18n]").forEach((el) => {
    const val = dict[el.getAttribute("data-i18n")];
    if (val !== undefined) el.textContent = val;
  });
  document.querySelectorAll("[data-i18n-label]").forEach((el) => {
    const val = dict[el.getAttribute("data-i18n-label")];
    if (val !== undefined) el.setAttribute("aria-label", val);
  });
  document.querySelectorAll("[data-lang]").forEach((btn) => {
    const active = btn.getAttribute("data-lang") === lang;
    btn.classList.toggle("is-active", active);
    btn.setAttribute("aria-pressed", active ? "true" : "false");
  });
  // ドキュメントへのリンクは同じ言語のページへ
  document.querySelectorAll("[data-docs-link]").forEach((a) => {
    a.setAttribute("href", DOCS_PREFIX[lang] + (a.getAttribute("data-docs-link") || ""));
  });
  store.set(STORAGE_KEY, lang);
  listeners.forEach((fn) => fn(lang));
}

/* ============================================================
   テーマ — ドキュメント (Starlight) と同じ localStorage キーを共有
   ============================================================ */
function initTheme() {
  const btn = document.querySelector("[data-theme-toggle]");
  if (!btn) return;
  btn.addEventListener("click", () => {
    const next = document.documentElement.dataset.theme === "light" ? "dark" : "light";
    document.documentElement.dataset.theme = next;
    store.set("starlight-theme", next);
  });
}

/* ============================================================
   最新リリース — docs の release.json (= CHANGELOG.md)
   ============================================================ */
function initRelease() {
  fetch("./docs/release.json")
    .then((r) => (r.ok ? r.json() : null))
    .then((rel) => {
      if (!rel || !rel.version) return;
      document.querySelectorAll("[data-release-version]").forEach((el) => (el.textContent = rel.version));
      document.querySelectorAll("[data-release-date]").forEach((el) => {
        el.textContent = rel.date || "";
        if (rel.date) el.setAttribute("datetime", rel.date);
      });
      if (rel.url) document.querySelectorAll("[data-release-link]").forEach((a) => (a.href = rel.url));
    })
    .catch(() => {});
}

/* ============================================================
   Camelot ホイール
   機能の一覧 (<ol data-keys>) がそのままデータ。JS があるときだけ
   その一覧から 24 スロットの輪を組み、12 時の位置に来た機能を
   中央に出す。±1 と A/B 反転の機能 (相性のいいキー) を光らせる。
   ============================================================ */
const NS = "http://www.w3.org/2000/svg";
const parseKey = (code) => {
  const m = /^(1[0-2]|[1-9])([AB])$/.exec(code || "");
  return m ? { n: +m[1], ring: m[2] } : null;
};
const wrap12 = (n) => ((((n - 1) % 12) + 12) % 12) + 1;
const harmonic = (k) => [
  `${wrap12(k.n - 1)}${k.ring}`,
  `${wrap12(k.n + 1)}${k.ring}`,
  `${k.n}${k.ring === "A" ? "B" : "A"}`,
];

// radii as a share of the dial radius
const RING = { B: [0.765, 0.995], A: [0.525, 0.745] };

function sectorPath(n, r0, r1) {
  const rad = (d) => (d * Math.PI) / 180;
  const p = (r, d) => `${(r * Math.sin(rad(d))).toFixed(3)} ${(-r * Math.cos(rad(d))).toFixed(3)}`;
  const a0 = n * 30 - 14.3;
  const a1 = n * 30 + 14.3;
  return `M${p(r1, a0)}A${r1} ${r1} 0 0 1 ${p(r1, a1)}L${p(r0, a1)}A${r0} ${r0} 0 0 0 ${p(r0, a0)}Z`;
}

function initWheel() {
  const root = document.querySelector("[data-wheel]");
  if (!root) return;
  const list = root.querySelector("[data-keys]");
  const wrapEl = root.querySelector("[data-dial-wrap]");
  const dial = root.querySelector("[data-dial]");
  const hub = root.querySelector("[data-hub]");
  const items = [...list.querySelectorAll("li[data-key]")];
  const byCode = new Map(items.map((li) => [li.dataset.key, li]));
  // clockwise order of the filled slots: 1B, 2A, 2B, 3A …
  const order = items
    .map((li) => li.dataset.key)
    .sort((a, b) => {
      const ka = parseKey(a);
      const kb = parseKey(b);
      return ka.n - kb.n || (ka.ring === "B" ? -1 : 1) - (kb.ring === "B" ? -1 : 1);
    });
  const reduce = matchMedia("(prefers-reduced-motion: reduce)");

  // ---- build the rings ----
  const svg = document.createElementNS(NS, "svg");
  svg.setAttribute("viewBox", "-1 -1 2 2");
  svg.setAttribute("aria-hidden", "true");
  svg.classList.add("dial-svg");
  const slots = new Map();
  for (let n = 1; n <= 12; n++) {
    for (const ring of ["B", "A"]) {
      const code = `${n}${ring}`;
      const path = document.createElementNS(NS, "path");
      path.setAttribute("d", sectorPath(n, ...RING[ring]));
      path.dataset.key = code;
      path.classList.add("sector");
      const li = byCode.get(code);
      if (!li) path.classList.add("is-empty");
      svg.appendChild(path);

      const mid = (RING[ring][0] + RING[ring][1]) / 2;
      const el = document.createElement(li ? "button" : "span");
      el.className = "slot" + (li ? "" : " is-empty");
      el.dataset.key = code;
      el.style.setProperty("--a", `${n * 30}deg`);
      el.style.setProperty("--r", String(mid));
      el.innerHTML = `<span class="slot-in"><b translate="no">${code}</b>${li ? '<span class="slot-name"></span>' : ""}</span>`;
      if (li) {
        el.type = "button";
        el.setAttribute("role", "radio");
        el.tabIndex = -1;
      } else {
        el.setAttribute("aria-hidden", "true");
      }
      dial.appendChild(el);
      slots.set(code, { path, el });
    }
  }
  dial.prepend(svg);

  function labelSlots() {
    for (const [code, li] of byCode) {
      const { el } = slots.get(code);
      const name = li.querySelector(".short").textContent;
      el.querySelector(".slot-name").textContent = name;
      el.setAttribute("aria-label", `${code} ${li.querySelector("h3").textContent}`);
    }
  }

  // ---- state ----
  let current = "4B";
  let rot = 0; // degrees; the slot at the top has angle n*30 + rot ≡ 0

  function setRot(deg, animate) {
    rot = deg;
    dial.classList.toggle("is-snapping", !!animate && !reduce.matches);
    dial.style.setProperty("--rot", `${rot}deg`);
  }

  function select(code, { animate = true, focus = false } = {}) {
    const k = parseKey(code);
    if (!k || !byCode.has(code)) return;
    current = code;
    // shortest way round to put number n at 12 o'clock
    const target = -k.n * 30;
    let delta = (((target - rot) % 360) + 540) % 360 - 180;
    setRot(rot + delta, animate);

    const glow = new Set(harmonic(k));
    for (const [c, { path, el }] of slots) {
      const on = c === code;
      const near = glow.has(c);
      path.classList.toggle("is-current", on);
      path.classList.toggle("is-harmonic", near);
      el.classList.toggle("is-current", on);
      el.classList.toggle("is-harmonic", near);
      if (el.tagName === "BUTTON") {
        el.setAttribute("aria-checked", on ? "true" : "false");
        el.tabIndex = on ? 0 : -1;
      }
    }
    for (const li of items) {
      const on = li.dataset.key === code;
      li.classList.toggle("is-current", on);
      li.classList.toggle("is-harmonic", glow.has(li.dataset.key));
    }
    hub.textContent = code;
    // the whole page takes the key at the top of the wheel
    document.documentElement.dataset.key = code;
    if (focus) slots.get(code).el.focus({ preventScroll: true });
  }

  const step = (dir) => {
    const i = order.indexOf(current);
    return order[(i + dir + order.length) % order.length];
  };

  // ---- keyboard ----
  dial.addEventListener("keydown", (e) => {
    const k = parseKey(current);
    let next = null;
    if (e.key === "ArrowRight") next = step(1);
    else if (e.key === "ArrowLeft") next = step(-1);
    else if (e.key === "ArrowUp" || e.key === "ArrowDown") {
      const other = `${k.n}${e.key === "ArrowUp" ? "B" : "A"}`;
      next = byCode.has(other) ? other : e.key === "ArrowUp" ? step(-1) : step(1);
    } else if (e.key === "Home") next = order[0];
    else if (e.key === "End") next = order[order.length - 1];
    if (!next) return;
    e.preventDefault();
    select(next, { focus: true });
  });

  // ---- click a slot ----
  let dragged = false;
  dial.addEventListener("click", (e) => {
    const el = e.target.closest("button.slot");
    if (!el || dragged) return;
    select(el.dataset.key);
  });

  // ---- drag to turn ----
  const angleAt = (e) => {
    const r = dial.getBoundingClientRect();
    return (Math.atan2(e.clientY - (r.top + r.height / 2), e.clientX - (r.left + r.width / 2)) * 180) / Math.PI;
  };
  let drag = null;
  dial.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    drag = { id: e.pointerId, last: angleAt(e), moved: 0 };
    dragged = false;
  });
  dial.addEventListener("pointermove", (e) => {
    if (!drag || e.pointerId !== drag.id) return;
    const a = angleAt(e);
    let d = a - drag.last;
    if (d > 180) d -= 360;
    if (d < -180) d += 360;
    drag.last = a;
    drag.moved += Math.abs(d);
    if (drag.moved > 4 && !dragged) {
      dragged = true;
      dial.setPointerCapture(e.pointerId);
      dial.classList.add("is-dragging");
    }
    if (dragged) setRot(rot + d, false);
  });
  const endDrag = (e) => {
    if (!drag || e.pointerId !== drag.id) return;
    drag = null;
    dial.classList.remove("is-dragging");
    if (!dragged) return;
    // snap to the filled slot nearest to 12 o'clock
    const top = wrap12(Math.round(-rot / 30));
    const k = parseKey(current);
    let best = null;
    let bestDist = 99;
    for (const code of order) {
      const c = parseKey(code);
      let dist = Math.abs(c.n - top);
      dist = Math.min(dist, 12 - dist) + (c.ring === k.ring ? 0 : 0.1);
      if (dist < bestDist) [best, bestDist] = [code, dist];
    }
    select(best);
    setTimeout(() => (dragged = false), 0);
  };
  dial.addEventListener("pointerup", endDrag);
  dial.addEventListener("pointercancel", endDrag);

  // ---- scroll wheel over the dial ----
  let acc = 0;
  let lastWheel = 0;
  dial.addEventListener(
    "wheel",
    (e) => {
      // 縦ホイールはページのスクロールに任せる。回すのは横入力か Shift+ホイールだけ。
      const d = e.shiftKey ? e.deltaX || e.deltaY : Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : 0;
      if (!d) return;
      e.preventDefault();
      const now = performance.now();
      if (now - lastWheel > 400) acc = 0;
      lastWheel = now;
      acc += d;
      if (Math.abs(acc) >= 60) {
        select(step(acc > 0 ? 1 : -1));
        acc = 0;
      }
    },
    { passive: false },
  );

  root.classList.add("is-wheel");
  wrapEl.hidden = false;
  labelSlots();
  listeners.push(labelSlots);
  select(current, { animate: false });
}

/* ============================================================
   初期化
   ============================================================ */
document.addEventListener("DOMContentLoaded", () => {
  initTheme();
  initWheel();
  initRelease();
  applyLang(detectLang());
  document.querySelectorAll("[data-lang]").forEach((btn) => {
    btn.addEventListener("click", () => applyLang(btn.getAttribute("data-lang")));
  });
});
