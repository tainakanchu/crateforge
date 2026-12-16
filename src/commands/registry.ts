// アプリのコマンドの静的メタデータ (#254, #130)。
// ラベル・アイコン・ショートカット表記・検索用の別名だけを持ち、ハンドラは持たない。
// Toolbar / Sidebar / ShortcutHelp / コマンドパレットは id で引いて表示に使う。
// こうしておくと、メニューのラベルやショートカット表記が画面ごとに手書きで食い違わない。
//
// 「有効かどうか」と「実行」は commands/actions.ts (ctx を受ける純粋な関数) が持つ。
// キー入力の受け付けそのものは App.tsx の keydown ハンドラが担い、処理は actions の run を呼ぶ。
// ここは React / Tauri を読まない (node 環境のテストから読むため)。

/** macOS では Cmd、それ以外は Ctrl と表記する。 */
export const IS_MAC: boolean =
  typeof navigator !== "undefined" && /Mac/i.test(navigator.userAgent);

/** 修飾キーの表記 (ショートカット一覧の kbd 用)。 */
export const MOD_KEY: string = IS_MAC ? "Cmd" : "Ctrl";

/** コマンドパレットでの見出し (並び順もこの順)。 */
export type CommandGroup = "track" | "playback" | "navigation" | "set" | "library" | "app";

export const COMMAND_GROUP_LABEL: Record<CommandGroup, string> = {
  track: "選択した曲",
  playback: "再生",
  navigation: "移動",
  set: "セット / 同期",
  library: "取り込み / 書き出し",
  app: "アプリ",
};

export interface CommandMeta {
  id: CommandId;
  label: string;
  /** Icon コンポーネントの name。 */
  icon: string;
  /**
   * ショートカットのキー列 (表示用)。"Mod" は Ctrl / Cmd に置き換えて表示する。
   * 例: ["Mod", ","]
   */
  keys?: string[];
  /** 同じ操作の別のキー列 (例: 検索は "/" と Ctrl+F)。 */
  altKeys?: string[][];
  /** パレットの検索で引く別名 (英語名・読み)。 */
  keywords?: string[];
  group: CommandGroup;
  /** パレットの候補に出さない (パレット自身を開くコマンドなど)。 */
  hiddenInPalette?: boolean;
}

export type CommandId =
  // 取り込み / 書き出し (ツールバー)
  | "importFiles"
  | "importFolders"
  | "ripCd"
  | "syncProvision"
  | "importItunesXml"
  | "restoreSmart"
  | "importM3u"
  | "usbExport"
  | "exportItunesXml"
  | "exportM3u"
  | "rescanFiles"
  // アプリ
  | "toggleRightPane"
  | "hideRightPane"
  | "openSettings"
  | "openShortcutHelp"
  | "openActivity"
  | "undo"
  | "openCommandPalette"
  | "newPlaylist"
  | "newSmartPlaylist"
  | "saveSearchAsSmart"
  | "newFolder"
  | "openRules"
  | "openAssist"
  // 選択した曲
  | "play"
  | "preview"
  | "rate"
  | "addToCrate"
  | "addToPlaylist"
  | "playNext"
  | "enqueue"
  | "analyze"
  | "findSimilar"
  | "getInfo"
  | "addTag"
  | "convert"
  | "convertReplace"
  | "deleteTracks"
  // 再生
  | "togglePlay"
  | "prevTrack"
  | "nextTrack"
  | "toggleShuffle"
  | "cycleRepeat"
  | "toggleAudition"
  // 移動
  | "goLibrary"
  | "goInbox"
  | "goHistory"
  | "goArtists"
  | "goRecent"
  | "openPlaylist"
  | "focusSearch"
  | "showList"
  | "showAlbums"
  | "showTrackWall"
  | "railNow"
  | "railNext"
  | "railCrate"
  | "railSimilar"
  // セット
  | "smoothCrate"
  | "gigReadiness";

const COMMANDS: Record<CommandId, Omit<CommandMeta, "id">> = {
  importFiles: {
    label: "ファイルを追加…",
    icon: "filePlus",
    group: "library",
    keywords: ["import files", "add files", "取り込み"],
  },
  importFolders: {
    label: "フォルダを追加…",
    icon: "folder",
    group: "library",
    keywords: ["import folder", "add folder", "取り込み"],
  },
  ripCd: { label: "CD を取り込む…", icon: "disc", group: "library", keywords: ["rip cd", "リッピング"] },
  syncProvision: {
    label: "サーバーから取り寄せ…",
    icon: "download",
    group: "set",
    keywords: ["sync", "fetch from server", "send to mothership", "push", "送信", "同期"],
  },
  importItunesXml: {
    label: "iTunes XML を取り込む…",
    icon: "music",
    group: "library",
    keywords: ["import itunes xml", "migrate"],
  },
  restoreSmart: {
    label: "スマートプレイリストを復元…",
    icon: "sliders",
    group: "library",
    keywords: ["restore smart playlist", "itunes"],
  },
  importM3u: {
    label: "M3U プレイリストを取り込む…",
    icon: "playlistFile",
    group: "library",
    keywords: ["import m3u", "m3u8", "playlist file", "プレイリストファイル"],
  },
  usbExport: { label: "USB に書き出し", icon: "usb", group: "library", keywords: ["usb export", "cdj", "rekordbox"] },
  exportItunesXml: {
    label: "iTunes XML に書き出し",
    icon: "upload",
    group: "library",
    keywords: ["export itunes xml"],
  },
  exportM3u: {
    label: "M3U8 に書き出し…",
    icon: "playlistFile",
    group: "library",
    keywords: ["export m3u", "m3u8", "playlist file", "プレイリストファイル"],
  },
  rescanFiles: {
    label: "リンク切れを再チェック",
    icon: "warning",
    group: "library",
    keywords: ["rescan files", "missing", "broken links"],
  },
  toggleRightPane: {
    label: "右ペインを表示",
    icon: "panelRight",
    keys: ["Mod", "]"],
    group: "app",
    keywords: ["toggle right rail", "show right pane", "workbench"],
  },
  hideRightPane: {
    label: "右ペインを隠す",
    icon: "panelRight",
    group: "app",
    keywords: ["toggle right rail", "hide right pane"],
  },
  openSettings: {
    label: "設定",
    icon: "settings",
    keys: ["Mod", ","],
    group: "app",
    keywords: ["open settings", "preferences"],
  },
  openShortcutHelp: {
    label: "キーボードショートカット一覧",
    icon: "info",
    keys: ["?"],
    group: "app",
    keywords: ["keyboard shortcuts", "help", "keys"],
  },
  openActivity: {
    label: "履歴",
    icon: "clock",
    group: "app",
    keywords: ["activity", "history", "undo", "操作履歴", "元に戻す"],
  },
  // 直近の戻せる操作 (このアプリの操作) を取り消す (#126)。入力欄の中では効かない (文字の取り消しを奪わない)。
  undo: {
    label: "元に戻す",
    icon: "undo",
    keys: ["Mod", "Z"],
    group: "app",
    keywords: ["undo", "revert", "取り消し", "もとにもどす"],
  },
  openCommandPalette: {
    label: "コマンドパレット",
    icon: "search",
    keys: ["Mod", "K"],
    group: "app",
    keywords: ["command palette"],
    hiddenInPalette: true,
  },
  newPlaylist: { label: "新規プレイリスト", icon: "plus", group: "app" },
  newSmartPlaylist: {
    label: "新規スマートプレイリスト",
    icon: "sliders",
    group: "app",
    keywords: ["new smart playlist"],
  },
  // 表示中の検索 (検索欄 + 絞り込みチップ) を同じ条件のスマートプレイリストにする (#127)。
  saveSearchAsSmart: {
    label: "検索をスマートプレイリストとして保存…",
    icon: "sliders",
    group: "app",
    keywords: ["save search", "smart playlist", "検索を保存"],
  },
  newFolder: { label: "新規フォルダ", icon: "folderPlus", group: "app" },
  openRules: {
    label: "Rules でスマートプレイリストを定義…",
    icon: "layers",
    group: "app",
    keywords: ["rules", "yaml"],
  },
  openAssist: {
    label: "DJ アシストを開く",
    icon: "sparkle",
    group: "set",
    keywords: ["dj assist", "now playing", "suggest next"],
  },

  // ---- 選択した曲 ----
  play: { label: "再生", icon: "play", keys: ["Enter"], group: "track", keywords: ["play"] },
  preview: {
    label: "試聴 (Preview)",
    icon: "eye",
    group: "track",
    keywords: ["preview", "audition", "しちょう"],
  },
  rate: {
    label: "レーティング…",
    icon: "star",
    group: "track",
    keywords: ["rate", "rating", "stars", "星"],
  },
  addToCrate: {
    label: "Crate に追加",
    icon: "plus",
    keys: ["Mod", "Shift", "C"],
    group: "track",
    keywords: ["add to crate", "set"],
  },
  addToPlaylist: {
    label: "プレイリストに追加…",
    icon: "list",
    group: "track",
    keywords: ["add to playlist"],
  },
  playNext: { label: "次に再生", icon: "next", group: "track", keywords: ["play next", "queue"] },
  enqueue: { label: "キューに追加", icon: "queue", group: "track", keywords: ["add to queue", "enqueue"] },
  analyze: {
    label: "解析 (BPM / Key / Energy)",
    icon: "waveform",
    group: "track",
    keywords: ["analyze", "bpm", "key", "energy"],
  },
  findSimilar: {
    label: "似た曲を探す",
    icon: "sparkle",
    keys: ["Mod", "Shift", "S"],
    group: "track",
    keywords: ["find similar", "similar", "にたきょく"],
  },
  getInfo: {
    label: "情報を見る / 編集",
    icon: "info",
    keys: ["Mod", "I"],
    group: "track",
    keywords: ["get info", "edit", "tags", "metadata"],
  },
  addTag: {
    label: "ジャンルタグを追加…",
    icon: "tag",
    group: "track",
    keywords: ["add tag", "genre"],
  },
  convert: { label: "形式を変換…", icon: "refresh", group: "track", keywords: ["convert", "export"] },
  convertReplace: {
    label: "変換して置き換え…",
    icon: "refresh",
    group: "track",
    keywords: ["convert", "replace"],
  },
  deleteTracks: {
    label: "ライブラリから削除…",
    icon: "trash",
    keys: ["Delete"],
    group: "track",
    keywords: ["delete", "remove from library"],
  },

  // ---- 再生 ----
  togglePlay: {
    label: "再生 / 一時停止",
    icon: "pause",
    keys: ["Space"],
    group: "playback",
    keywords: ["play", "pause", "resume"],
  },
  prevTrack: { label: "前の曲", icon: "prev", keys: ["J"], group: "playback", keywords: ["previous track"] },
  nextTrack: { label: "次の曲", icon: "next", keys: ["K"], group: "playback", keywords: ["next track", "skip"] },
  toggleShuffle: {
    label: "シャッフル切り替え",
    icon: "shuffle",
    keys: ["S"],
    group: "playback",
    keywords: ["shuffle"],
  },
  cycleRepeat: { label: "リピート切り替え", icon: "repeat", keys: ["R"], group: "playback", keywords: ["repeat"] },
  toggleAudition: {
    label: "Audition モード切り替え",
    icon: "waveform",
    keys: ["A"],
    group: "playback",
    keywords: ["audition", "preview mode"],
  },

  // ---- 移動 ----
  // 表記は Sidebar の NAV / Toolbar の VIEW_TITLE と揃える (D8)。
  goLibrary: {
    label: "すべての曲",
    icon: "music",
    keys: ["Mod", "L"],
    group: "navigation",
    keywords: ["go to all tracks", "library", "ライブラリ"],
  },
  goInbox: { label: "Inbox", icon: "inbox", group: "navigation", keywords: ["go to inbox", "triage"] },
  goHistory: {
    label: "セット履歴",
    icon: "history",
    group: "navigation",
    keywords: ["set history"],
  },
  goArtists: { label: "アーティスト", icon: "mic", group: "navigation", keywords: ["go to artists"] },
  goRecent: {
    label: "最近再生した曲",
    icon: "clock",
    group: "navigation",
    keywords: ["recently played", "recent"],
  },
  openPlaylist: {
    label: "プレイリストを開く…",
    icon: "list",
    group: "navigation",
    keywords: ["open playlist", "go to playlist"],
  },
  focusSearch: {
    label: "検索にフォーカス",
    icon: "search",
    keys: ["/"],
    altKeys: [["Mod", "F"]],
    group: "navigation",
    keywords: ["focus search", "find"],
  },
  showList: { label: "リスト表示", icon: "list", group: "navigation", keywords: ["list view"] },
  showAlbums: {
    label: "アルバム表示",
    icon: "grid",
    group: "navigation",
    keywords: ["albums", "album view"],
  },
  showTrackWall: {
    label: "トラックウォール表示",
    icon: "disc",
    group: "navigation",
    keywords: ["track wall", "covers"],
  },
  railNow: { label: "再生中タブ", icon: "play", keys: ["Mod", "1"], group: "navigation", keywords: ["now playing"] },
  railNext: { label: "次に再生タブ", icon: "queue", keys: ["Mod", "2"], group: "navigation", keywords: ["up next", "queue"] },
  railCrate: {
    label: "Crate タブ",
    icon: "layers",
    keys: ["Mod", "3"],
    group: "set",
    keywords: ["open current set", "crate"],
  },
  railSimilar: {
    label: "似た曲タブ",
    icon: "sparkle",
    keys: ["Mod", "4"],
    group: "navigation",
    keywords: ["similar tab"],
  },

  // ---- セット ----
  smoothCrate: {
    label: "Crate を整列 (Smooth)",
    icon: "waveform",
    group: "set",
    keywords: ["smooth", "smooth selected range", "arrange", "整列"],
  },
  gigReadiness: {
    label: "本番前チェック",
    icon: "checkCircle",
    group: "set",
    keywords: ["prepare for gig", "gig readiness", "ほんばんまえ"],
  },
};

/** 登録済みのコマンド ID (定義順)。 */
export const COMMAND_IDS = Object.keys(COMMANDS) as CommandId[];

export function command(id: CommandId): CommandMeta {
  return { id, ...COMMANDS[id] };
}

const displayKey = (k: string) => (k === "Mod" ? MOD_KEY : k);

/** 表示用のキー列 ("Mod" を Ctrl / Cmd に置き換える)。 */
export function commandKeys(id: CommandId): string[] {
  return (COMMANDS[id].keys ?? []).map(displayKey);
}

/** 主のキー列と別のキー列をすべて (表示用)。ショートカットが無ければ []。 */
export function commandKeyCombos(id: CommandId): string[][] {
  const meta = COMMANDS[id];
  const combos = meta.keys ? [meta.keys, ...(meta.altKeys ?? [])] : (meta.altKeys ?? []);
  return combos.map((c) => c.map(displayKey));
}

/** title 属性やメニューの kbd ヒント用の 1 行表記 (例: "Ctrl+,")。無ければ undefined。 */
export function commandShortcut(id: CommandId): string | undefined {
  const keys = commandKeys(id);
  return keys.length > 0 ? keys.join("+") : undefined;
}

/**
 * ショートカット一覧 (ShortcutHelp) の行: キー列ごとに 1 行。ラベルは registry のもの。
 * パレットの横に出すキー表記 (commandKeyCombos) と同じ源から作る。
 */
export function shortcutRows(id: CommandId, label?: string): { keys: string[]; label: string }[] {
  const text = label ?? COMMANDS[id].label;
  return commandKeyCombos(id).map((keys) => ({ keys, label: text }));
}
