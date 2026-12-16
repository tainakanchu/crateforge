import { useCallback, useState } from "react";
import { save } from "@tauri-apps/plugin-dialog";
import * as playlistsApi from "../api/playlists";
import { Icon } from "./Icon";
import { useStore } from "../store/useStore";
import { useEscapeKey } from "../hooks/useEscapeKey";
import { m3uFileName, summarizeM3uExport, summarizeM3uImport } from "../lib/m3u";
import type { M3uExportReport, M3uImportReport, Playlist } from "../types";

// 書き出しのパスの書き方は次回も同じにする (端末ごと)。
const RELATIVE_KEY = "crateforge-m3u-relative";

function loadRelative(): boolean {
  try {
    return localStorage.getItem(RELATIVE_KEY) !== "0";
  } catch {
    return true;
  }
}

function saveRelative(v: boolean) {
  try {
    localStorage.setItem(RELATIVE_KEY, v ? "1" : "0");
  } catch {
    // 保存できなくても書き出しは続ける。
  }
}

/** プレイリストを M3U8 に書き出すダイアログ (#290)。パスの書き方を選んでから保存先を選ぶ。 */
export function M3uExportDialog({ playlist, onClose }: { playlist: Playlist; onClose: () => void }) {
  const [relative, setRelative] = useState(loadRelative);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [report, setReport] = useState<M3uExportReport | null>(null);

  useEscapeKey(onClose, { enabled: !busy });

  const handleExport = useCallback(async () => {
    const path = await save({
      filters: [{ name: "M3U8 プレイリスト", extensions: ["m3u8"] }],
      defaultPath: m3uFileName(playlist.name),
    });
    if (!path) return;
    saveRelative(relative);
    setBusy(true);
    setError("");
    try {
      const r = await playlistsApi.exportPlaylistM3u(playlist.playlistId, path, relative);
      setReport(r);
      useStore.getState().pushToast("success", summarizeM3uExport(r), 5200);
    } catch (e) {
      setError(`書き出しに失敗しました: ${e}`);
    } finally {
      setBusy(false);
    }
  }, [playlist, relative]);

  return (
    <div className="modal-overlay" onClick={busy ? undefined : onClose}>
      <div
        className="modal"
        role="dialog"
        aria-label="M3U8 に書き出し"
        style={{ width: 520, maxWidth: "calc(100vw - 32px)" }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h2>
            <Icon name="playlistFile" size={16} /> M3U8 に書き出し
          </h2>
          <button className="modal-close" onClick={onClose} disabled={busy} aria-label="閉じる">
            <Icon name="x" size={16} />
          </button>
        </div>
        <div
          className="modal-body"
          style={{ padding: 16, display: "flex", flexDirection: "column", gap: 12, fontSize: 13 }}
        >
          <div style={{ color: "var(--tx2)", lineHeight: 1.6 }}>
            「{playlist.name}」の曲順で、プレイリストファイル (M3U8 / UTF-8) を書き出します。
            {playlist.isSmart && " スマートプレイリストは、いまの条件で選ばれている曲を書き出します。"}
            曲のファイルはコピーしません。
          </div>
          <fieldset style={{ border: "none", padding: 0, margin: 0, display: "flex", flexDirection: "column", gap: 6 }}>
            <legend style={{ fontWeight: 600, marginBottom: 4 }}>パスの書き方</legend>
            <label style={{ display: "flex", gap: 6, alignItems: "flex-start" }}>
              <input
                type="radio"
                name="m3u-path-mode"
                checked={relative}
                onChange={() => setRelative(true)}
                disabled={busy}
              />
              <span>
                相対パス (おすすめ)
                <br />
                <span style={{ color: "var(--mut)" }}>
                  書き出し先のフォルダから曲への道筋で書きます。曲のフォルダと一緒に移動・コピーしても使えます
                  (別のドライブにある曲だけは絶対パス)。
                </span>
              </span>
            </label>
            <label style={{ display: "flex", gap: 6, alignItems: "flex-start" }}>
              <input
                type="radio"
                name="m3u-path-mode"
                checked={!relative}
                onChange={() => setRelative(false)}
                disabled={busy}
              />
              <span>
                絶対パス
                <br />
                <span style={{ color: "var(--mut)" }}>
                  このパソコンの曲の場所をそのまま書きます。ファイルを動かさずに別のアプリで読むとき向け。
                </span>
              </span>
            </label>
          </fieldset>
          {error && <div className="rip-error">{error}</div>}
          {report && <div style={{ lineHeight: 1.6 }}>{summarizeM3uExport(report)}</div>}
        </div>
        <div className="modal-footer">
          <button className="toolbar-btn" onClick={onClose} disabled={busy}>
            {report ? "閉じる" : "キャンセル"}
          </button>
          <button className="toolbar-btn primary" onClick={handleExport} disabled={busy}>
            {busy ? "書き出し中…" : "保存先を選んで書き出す…"}
          </button>
        </div>
      </div>
    </div>
  );
}

/** M3U の取り込み結果の詳細 (見つからない曲・取り込めない曲・URL) を見せるダイアログ (#290)。 */
export function M3uImportResultDialog({
  report,
  onClose,
}: {
  report: M3uImportReport;
  onClose: () => void;
}) {
  useEscapeKey(onClose);
  return (
    <div className="modal-overlay" onClick={onClose}>
      <div
        className="modal"
        role="dialog"
        aria-label="M3U の取り込み結果"
        style={{ width: 640, maxWidth: "calc(100vw - 32px)" }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h2>
            <Icon name="playlistFile" size={16} /> M3U の取り込み結果
          </h2>
          <button className="modal-close" onClick={onClose} aria-label="閉じる">
            <Icon name="x" size={16} />
          </button>
        </div>
        <div
          className="modal-body"
          style={{
            padding: 16,
            display: "flex",
            flexDirection: "column",
            gap: 12,
            fontSize: 13,
            maxHeight: "70vh",
            overflowY: "auto",
          }}
        >
          <div style={{ fontWeight: 600 }}>{summarizeM3uImport(report)}</div>
          {report.missing.length > 0 && (
            <PathSection
              title={`見つからない曲 (${report.missing.length})`}
              note="ファイルが無いので取り込んでいません。外付けドライブをつないでから取り込み直すと入ります。"
              items={report.missing.map((p) => ({ path: p }))}
            />
          )}
          {report.failed.length > 0 && (
            <PathSection
              title={`取り込めない曲 (${report.failed.length})`}
              items={report.failed.map((f) => ({ path: f.path, reason: f.reason }))}
            />
          )}
          {report.skippedUrls.length > 0 && (
            <PathSection
              title={`URL (${report.skippedUrls.length})`}
              note="ネット上の曲・ストリームは取り込めません。"
              items={report.skippedUrls.map((u) => ({ path: u }))}
            />
          )}
          <div style={{ color: "var(--mut)" }}>文字コード: {report.encoding}</div>
        </div>
        <div className="modal-footer">
          <button className="toolbar-btn primary" onClick={onClose}>
            閉じる
          </button>
        </div>
      </div>
    </div>
  );
}

function PathSection({
  title,
  note,
  items,
}: {
  title: string;
  note?: string;
  items: { path: string; reason?: string }[];
}) {
  return (
    <div>
      <div style={{ fontWeight: 600, color: "var(--warn)" }}>{title}</div>
      {note && <div style={{ color: "var(--mut)", marginTop: 2 }}>{note}</div>}
      <ul style={{ margin: "4px 0 0", paddingLeft: 20, lineHeight: 1.6 }}>
        {items.map((it, i) => (
          <li key={i} style={{ wordBreak: "break-all" }}>
            <code>{it.path}</code>
            {it.reason && <span style={{ color: "var(--mut)" }}> — {it.reason}</span>}
          </li>
        ))}
      </ul>
    </div>
  );
}
