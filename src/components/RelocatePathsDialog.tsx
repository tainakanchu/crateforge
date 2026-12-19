import { useCallback, useEffect, useState } from "react";
import * as libraryApi from "../api/library";
import { useStore } from "../store/useStore";
import { Icon } from "./Icon";
import { InfoTip } from "./InfoTip";
import { ModalFrame } from "./modal/ModalFrame";

interface RelocatePathsDialogProps {
  onClose: () => void;
}

const HELP =
  "付け替え元の下にある曲のファイルパスを、付け替え先の下に書き換えます。フォルダ名の途中では一致しません。" +
  "Windows のパス (D:\\ や \\\\NAS) は大文字小文字を区別せず、Windows ↔ Linux / macOS では区切り文字も変換します。" +
  "ファイルは動かしません。付け替え先を別の曲が使っている曲は飛ばします。操作履歴から元に戻せます。";

/**
 * 設定 › ライブラリ「パスの付け替え…」(#88)。ライブラリの曲のファイルパスの先頭をまとめて書き換える。
 * 適用はプレビューした内容 (同じ付け替え元 / 先) に対してだけ押せる。
 */
export function RelocatePathsDialog({ onClose }: RelocatePathsDialogProps) {
  const pushToast = useStore((s) => s.pushToast);
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [suggestions, setSuggestions] = useState<libraryApi.RelocateSuggestion[]>([]);
  const [preview, setPreview] = useState<libraryApi.RelocateReport | null>(null);
  /** プレビューしたときの入力 (入力を変えたら適用できなくする)。 */
  const [previewed, setPreviewed] = useState<{ from: string; to: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    libraryApi
      .relocatePathSuggestions()
      .then((s) => alive && setSuggestions(s))
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  // Esc はこのダイアログだけを閉じる (後ろの設定ダイアログまで閉じないよう、捕捉段階で止める)。
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopImmediatePropagation();
      if (!busy) onClose();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [busy, onClose]);

  const fresh = previewed !== null && previewed.from === from && previewed.to === to;
  const canApply = fresh && !busy && preview !== null && preview.matched - preview.conflicts > 0;

  const handlePreview = useCallback(async () => {
    if (busy || !from.trim() || !to.trim()) return;
    setBusy(true);
    setError(null);
    try {
      const r = await libraryApi.previewRelocatePaths(from, to);
      setPreview(r);
      setPreviewed({ from, to });
    } catch (err) {
      setPreview(null);
      setPreviewed(null);
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }, [busy, from, to]);

  const handleApply = useCallback(async () => {
    if (!canApply) return;
    setBusy(true);
    setError(null);
    try {
      const r = await libraryApi.relocatePaths(from, to);
      // 記録できたときは操作履歴のトーストが出る。書き換えが 0 件ならここで知らせる。
      if (r.updated === 0) pushToast("info", "付け替える曲はありませんでした");
      onClose();
    } catch (err) {
      setError(String(err));
      setBusy(false);
    }
  }, [canApply, from, to, pushToast, onClose]);

  const moving = preview ? preview.matched - preview.conflicts : 0;

  return (
    <ModalFrame
      title={
        <>
          <Icon name="folder" size={16} /> パスの付け替え <InfoTip text={HELP} />
        </>
      }
      onClose={onClose}
      closeButtonProps={{ disabled: busy }}
      overlayProps={{ onClick: busy ? undefined : onClose }}
      dialogProps={{ style: { width: 560 }, onClick: (e) => e.stopPropagation() }}
    >
      <div className="modal-body relocate-body">
        <label className="relocate-field">
          <span>付け替え元</span>
          <input
            autoFocus
            type="text"
            className="rip-input"
            placeholder="D:\Music"
            value={from}
            onChange={(e) => setFrom(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && handlePreview()}
            spellCheck={false}
          />
        </label>
        {suggestions.length > 0 && (
          <div className="relocate-chips" title="リンク切れの曲が多いフォルダ">
            {suggestions.map((s) => (
              <button
                key={s.prefix}
                className="cb-chip-btn"
                onClick={() => setFrom(s.prefix)}
                title={`リンク切れ ${s.count.toLocaleString()} 曲`}
              >
                {s.prefix} <span className="relocate-count">{s.count.toLocaleString()}</span>
              </button>
            ))}
          </div>
        )}
        <label className="relocate-field">
          <span>付け替え先</span>
          <input
            type="text"
            className="rip-input"
            placeholder="/srv/music"
            value={to}
            onChange={(e) => setTo(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && handlePreview()}
            spellCheck={false}
          />
        </label>

        {error && <div className="relocate-error">{error}</div>}

        {preview && fresh && (
          <div className="relocate-preview">
            <div className="relocate-stats">
              <span>{preview.matched.toLocaleString()} 曲が一致</span>
              <span title="付け替え先にファイルがある曲">
                <Icon name="checkCircle" size={12} /> {preview.exists.toLocaleString()}
              </span>
              <span title="付け替え先にもファイルが無い曲 (リンク切れのまま)">
                <Icon name="xCircle" size={12} /> {preview.missing.toLocaleString()}
              </span>
              {preview.conflicts > 0 && (
                <span title="付け替え先を別の曲が使っているので飛ばす曲">
                  <Icon name="warning" size={12} /> {preview.conflicts.toLocaleString()} 曲を飛ばす
                </span>
              )}
            </div>
            {preview.samples.length > 0 && (
              <ul className="relocate-samples">
                {preview.samples.map((p) => (
                  <li key={p.trackId} title={`${p.from}\n→ ${p.to}`}>
                    <Icon name={p.exists ? "checkCircle" : "xCircle"} size={11} />
                    <span className="ell">{p.to}</span>
                  </li>
                ))}
                {moving > preview.samples.length && (
                  <li className="relocate-more">ほか {(moving - preview.samples.length).toLocaleString()} 曲</li>
                )}
              </ul>
            )}
            {preview.conflictSamples.length > 0 && (
              <ul className="relocate-samples">
                {preview.conflictSamples.map((p) => (
                  <li key={p.trackId} title={`${p.from}\n→ ${p.to}（使用中）`}>
                    <Icon name="warning" size={11} />
                    <span className="ell">{p.from}</span>
                  </li>
                ))}
              </ul>
            )}
            {preview.libraryRoot && (
              <div className="relocate-root" title="整理先フォルダも書き換えます">
                <Icon name="folder" size={12} /> {preview.libraryRoot.from} → {preview.libraryRoot.to}
              </div>
            )}
          </div>
        )}

        <div className="relocate-actions">
          <button className="toolbar-btn" onClick={onClose} disabled={busy}>
            キャンセル
          </button>
          <button
            className="toolbar-btn"
            onClick={handlePreview}
            disabled={busy || !from.trim() || !to.trim()}
          >
            <Icon name="eye" size={14} /> プレビュー
          </button>
          <button
            className="toolbar-btn primary"
            onClick={handleApply}
            disabled={!canApply}
            title={fresh ? undefined : "先にプレビューしてください"}
          >
            {busy && fresh
              ? "付け替え中…"
              : fresh && preview
                ? `${moving.toLocaleString()} 曲を付け替え`
                : "付け替え"}
          </button>
        </div>
      </div>
    </ModalFrame>
  );
}
