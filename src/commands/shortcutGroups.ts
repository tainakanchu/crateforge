// キーボードショートカット一覧 (ShortcutHelp) の表示データ。React を読まない (テストで中身を確かめる)。
//
// コマンドとして登録してある操作 (commands/registry.ts) は shortcutRows でラベルとキー表記を引く。
// コマンドパレットの横に出すキー表記 (commandKeyCombos) と同じ源なので、表示が食い違わない。
// 一覧にしかない操作 (Audition のジャンプ・リスト操作・Triage 中のキーなど) はここに直接書く。
// 実装は App.tsx / TrackTable.tsx / AlbumsView.tsx / TrackContextMenu.tsx / TriagePanel.tsx と対応。

import { MOD_KEY, shortcutRows } from "./registry.ts";
import { MENU_ACCELERATORS } from "../lib/contextMenuKeys.ts";

export interface Shortcut {
  keys: string[];
  label: string;
}
export interface ShortcutGroup {
  title: string;
  items: Shortcut[];
}

export const SHORTCUT_GROUPS: ShortcutGroup[] = [
  {
    title: "再生",
    items: [
      ...shortcutRows("togglePlay"),
      ...shortcutRows("play", "選択した曲を再生"),
      ...shortcutRows("prevTrack"),
      ...shortcutRows("nextTrack"),
      { keys: ["Shift", "←"], label: "5 秒戻る" },
      { keys: ["Shift", "→"], label: "5 秒進む" },
      ...shortcutRows("toggleShuffle"),
      ...shortcutRows("cycleRepeat"),
      { keys: [MOD_KEY, "↑"], label: "音量を上げる" },
      { keys: [MOD_KEY, "↓"], label: "音量を下げる" },
    ],
  },
  {
    title: "Audition / Preview",
    items: [
      ...shortcutRows("toggleAudition"),
      { keys: ["1"], label: "25% 位置へジャンプ (Audition 時)" },
      { keys: ["2"], label: "50% 位置へジャンプ (Audition 時)" },
      { keys: ["3"], label: "75% 位置へジャンプ (Audition 時)" },
      { keys: ["Home"], label: "曲の先頭へ (Audition 時)" },
      { keys: ["End"], label: "曲の終盤 (末尾−3秒) へ (Audition 時)" },
      { keys: ["Alt", "←"], label: "15 秒戻る (Audition 時)" },
      { keys: ["Alt", "→"], label: "15 秒進む (Audition 時)" },
      { keys: ["Esc"], label: "Preview 終了して元の曲へ復帰" },
    ],
  },
  {
    title: "ナビゲーション・検索",
    items: [
      ...shortcutRows("openCommandPalette", "コマンドパレット (機能を検索して実行)"),
      ...shortcutRows("focusSearch"),
      ...shortcutRows("goLibrary", "ライブラリへ戻る（検索クリア）"),
      { keys: ["Esc"], label: "検索/入力を抜ける・ダイアログを閉じる" },
      {
        keys: ["検索"],
        label:
          "artist: album: albumartist: genre: comment: year:2015-2020 rating:4-5 rating:>=3.5 bpm:120-128 key:8A（1m / Am も可） key:compat:8A energy:60-100 analyzed:yes missing:yes（リンク切れ）（値は \"…\" で囲める・空白区切りは AND）",
      },
      {
        keys: ["スコープ"],
        label:
          "プレイリスト表示中は検索ボックス横で「このプレイリスト」/「ライブラリ全体」を切り替え",
      },
    ],
  },
  {
    title: "リスト操作",
    items: [
      { keys: ["↑", "↓"], label: "選択を上下に移動" },
      { keys: ["PageUp", "PageDown"], label: "選択を 1 画面ぶん上下に移動" },
      { keys: ["Home", "End"], label: "一覧の先頭 / 末尾の曲を選択" },
      { keys: ["Shift", "↑"], label: "選択範囲を拡張 (↓ / PageUp / PageDown / Home / End も同じ)" },
      { keys: [MOD_KEY, "A"], label: "すべて選択 (一覧の全曲)" },
      ...shortcutRows("getInfo"),
      { keys: ["F2"], label: "カーソルの曲の曲名をその場で編集 (Enter で保存 / Esc で取り消し)" },
      {
        keys: ["Tab"],
        label: "編集中: 保存して右の編集できる列へ (Shift+Tab で左へ。端の列では留まる)",
      },
      { keys: [MOD_KEY, "C"], label: "選択した曲の曲名をコピー (表示順・改行区切り)" },
      ...shortcutRows("deleteTracks", "選択した曲をライブラリから削除（確認あり）"),
      {
        keys: ["Alt", "↑"],
        label: "選択曲を 1 つ上へ (プレイリストを Playlist Order で表示中)",
      },
      {
        keys: ["Alt", "↓"],
        label: "選択曲を 1 つ下へ (プレイリストを Playlist Order で表示中)",
      },
      {
        keys: ["D&D"],
        label: "行をドラッグ: プレイリスト内で並べ替え / サイドバーのプレイリスト・Crate へ追加",
      },
      { keys: ["≣"], label: "コンテキストメニュー（アプリケーションキー）" },
      {
        keys: ["0", "…", "5"],
        label:
          "コンテキストメニューでレーティング設定（Shift+1〜5 で 0.5〜4.5、Rating 行で ←/→ は 0.5 星ずつ）",
      },
    ],
  },
  {
    title: "Albums 表示",
    items: [
      { keys: ["←", "→", "↑", "↓"], label: "アルバムのカードを移動 (Home / End で先頭 / 末尾)" },
      { keys: ["Enter"], label: "カード: 曲一覧の展開 / 閉じる・曲: その曲から再生" },
      { keys: ["↓"], label: "展開中のカードの行から曲一覧へ (↑ ↓ で曲を選択、Shift で範囲)" },
      { keys: ["Esc"], label: "曲一覧からカードへ戻る" },
      { keys: [MOD_KEY, "A"], label: "展開中のアルバムの全曲を選択 (曲一覧で)" },
      { keys: ["F2"], label: "曲名をその場で編集 (曲一覧で)" },
      { keys: [MOD_KEY, "C"], label: "選択した曲の曲名をコピー (曲一覧で)" },
      { keys: ["Delete"], label: "選択した曲をライブラリから削除 (曲一覧で・確認あり)" },
      { keys: ["≣"], label: "コンテキストメニュー (曲 / カード)" },
    ],
  },
  {
    title: "コンテキストメニュー",
    // キーと項目名は lib/contextMenuKeys.ts の表から (メニューの表示・キー操作と同じ定義)。
    items: MENU_ACCELERATORS.map((a) => ({ keys: [a.hint], label: a.label })),
  },
  {
    title: "選曲ワークベンチ",
    items: [
      ...shortcutRows("toggleRightPane"),
      ...shortcutRows("railNow"),
      ...shortcutRows("railNext"),
      ...shortcutRows("railCrate"),
      ...shortcutRows("railSimilar"),
      ...shortcutRows("findSimilar", "選択曲を似た曲の基準に"),
      ...shortcutRows("addToCrate", "選択曲を Crate に追加"),
      {
        keys: ["UI"],
        label: "Crate: Anchor / § Section / セット (Arc·Lint) / 整列",
      },
    ],
  },
  {
    title: "Inbox / Triage",
    items: [
      { keys: ["T"], label: "Inbox で Triage を開始" },
      { keys: ["Space"], label: "プレビュー再生 / 一時停止 (Triage 中)" },
      { keys: ["J", "↓"], label: "次の曲 (Triage 中)" },
      { keys: ["K", "↑"], label: "前の曲 (Triage 中)" },
      { keys: ["1", "…", "5"], label: "レーティング (Triage 中)" },
      { keys: ["Shift", "1", "…", "5"], label: "半星レーティング 0.5〜4.5 (Triage 中)" },
      { keys: ["C"], label: "Crate に追加 (Triage 中)" },
      { keys: ["D", "Enter"], label: "処理済みにして次へ (Triage 中)" },
      { keys: ["S"], label: "あとで（スキップ） (Triage 中)" },
      { keys: ["Esc"], label: "Triage 終了 → Inbox リスト" },
    ],
  },
  {
    title: "ヘルプ・設定",
    // ラベルとキー表記は commands/registry から引く (ツールバー・サイドバー・パレットと同じ定義)。
    items: [
      ...shortcutRows("openShortcutHelp"),
      ...shortcutRows("openSettings", "設定を開く"),
      ...shortcutRows("undo", "直前の操作を元に戻す (入力欄の外で)"),
    ],
  },
];
