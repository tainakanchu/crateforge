import { useEffect, useRef } from "react";
import { command, commandKeys } from "../commands/registry";
import { MENU_ACCELERATORS } from "../lib/contextMenuKeys";

interface Shortcut {
  keys: string[];
  label: string;
}
interface Group {
  title: string;
  items: Shortcut[];
}

// 実装済みショートカットの一覧（App.tsx / TrackTable.tsx / AlbumsView.tsx / TrackContextMenu.tsx と対応）。
const GROUPS: Group[] = [
  {
    title: "再生",
    items: [
      { keys: ["Space"], label: "再生 / 一時停止" },
      { keys: ["Enter"], label: "選択した曲を再生" },
      { keys: ["J"], label: "前の曲" },
      { keys: ["K"], label: "次の曲" },
      { keys: ["Shift", "←"], label: "5 秒戻る" },
      { keys: ["Shift", "→"], label: "5 秒進む" },
      { keys: ["S"], label: "シャッフル切り替え" },
      { keys: ["R"], label: "リピート切り替え" },
      { keys: ["Ctrl", "↑"], label: "音量を上げる" },
      { keys: ["Ctrl", "↓"], label: "音量を下げる" },
    ],
  },
  {
    title: "Audition / Preview",
    items: [
      { keys: ["A"], label: "Audition モード切り替え" },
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
      { keys: ["/"], label: "検索にフォーカス" },
      { keys: ["Ctrl", "F"], label: "検索にフォーカス" },
      { keys: ["Ctrl", "L"], label: "ライブラリへ戻る（検索クリア）" },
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
      { keys: ["Ctrl", "A"], label: "すべて選択 (一覧の全曲)" },
      { keys: ["Ctrl", "I"], label: "選択した曲を編集" },
      { keys: ["F2"], label: "カーソルの曲の曲名をその場で編集 (Enter で保存 / Esc で取り消し)" },
      {
        keys: ["Tab"],
        label: "編集中: 保存して右の編集できる列へ (Shift+Tab で左へ。端の列では留まる)",
      },
      { keys: ["Ctrl", "C"], label: "選択した曲の曲名をコピー (表示順・改行区切り)" },
      { keys: ["Delete"], label: "選択した曲をライブラリから削除（確認あり）" },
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
        label:
          "行をドラッグ: プレイリスト内で並べ替え / サイドバーのプレイリスト・Crate へ追加 / エクスプローラー・Finder へコピー、Traktor などの DJ ソフトへ読み込み",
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
      { keys: ["Ctrl", "A"], label: "展開中のアルバムの全曲を選択 (曲一覧で)" },
      { keys: ["F2"], label: "曲名をその場で編集 (曲一覧で)" },
      { keys: ["Ctrl", "C"], label: "選択した曲の曲名をコピー (曲一覧で)" },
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
      { keys: commandKeys("toggleRightPane"), label: command("toggleRightPane").label },
      { keys: ["Ctrl", "1"], label: "再生中タブ" },
      { keys: ["Ctrl", "2"], label: "次に再生タブ" },
      { keys: ["Ctrl", "3"], label: "Crate タブ" },
      { keys: ["Ctrl", "4"], label: "似た曲タブ" },
      { keys: ["Ctrl", "Shift", "S"], label: "選択曲を似た曲の基準に" },
      { keys: ["Ctrl", "Shift", "C"], label: "選択曲を Crate に追加" },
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
    // ラベルとキー表記は commands/registry から引く (ツールバー・サイドバーと同じ定義)。
    items: [
      { keys: commandKeys("openShortcutHelp"), label: command("openShortcutHelp").label },
      { keys: commandKeys("openSettings"), label: `${command("openSettings").label}を開く` },
    ],
  },
];

export function ShortcutHelp({ onClose }: { onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    ref.current?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose]);

  return (
    <div className="modal-overlay" onMouseDown={onClose}>
      <div
        className="modal shortcut-help"
        ref={ref}
        tabIndex={-1}
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h2>キーボードショートカット</h2>
          <button className="modal-close" onClick={onClose} aria-label="閉じる" title="閉じる (Esc)">
            ×
          </button>
        </div>
        <div className="shortcut-help-body">
          {GROUPS.map((g) => (
            <section key={g.title} className="shortcut-group">
              <h3>{g.title}</h3>
              <ul>
                {g.items.map((s, i) => (
                  <li key={i}>
                    <span className="shortcut-keys">
                      {s.keys.map((k, j) => (
                        <kbd key={j}>{k}</kbd>
                      ))}
                    </span>
                    <span className="shortcut-label">{s.label}</span>
                  </li>
                ))}
              </ul>
            </section>
          ))}
        </div>
      </div>
    </div>
  );
}
