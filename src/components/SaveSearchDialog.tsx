import { useCallback, useEffect, useState } from "react";
import * as playlistsApi from "../api/playlists";
import { useStore } from "../store/useStore";
import { Icon } from "./Icon";
import type { Playlist, SearchToSmart } from "../types";
import { useEscapeKey } from "../hooks/useEscapeKey";
import { defaultSmartName, withSearchScope, type SaveSearchTarget } from "../lib/saveSearch";

interface SaveSearchDialogProps {
  target: SaveSearchTarget;
  onClose: () => void;
  /** 作成できたとき (作ったプレイリストを開く)。 */
  onSaved: (playlist: Playlist) => void;
}

/**
 * 「検索をスマートプレイリストとして保存」(#127)。名前を決めて、表示中の検索と同じ曲に
 * 一致するスマートプレイリストを作る。条件で表せないトークンがあれば保存できず、理由を並べる
 * (一部だけ保存して絞り込みが緩くなる、ということをしない)。
 */
export function SaveSearchDialog({ target, onClose, onSaved }: SaveSearchDialogProps) {
  const pushToast = useStore((s) => s.pushToast);
  const [name, setName] = useState(() => defaultSmartName(target));
  const [conversion, setConversion] = useState<SearchToSmart | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let alive = true;
    playlistsApi
      .searchToSmartCriteria(target.query)
      .then((c) => {
        if (alive) setConversion(c);
      })
      .catch((e) => {
        if (alive) setError(`条件に変換できませんでした: ${e}`);
      });
    return () => {
      alive = false;
    };
  }, [target.query]);

  const unsupported = conversion?.unsupported ?? [];
  const criteria = conversion?.criteria ?? null;
  const canSave = !busy && criteria !== null && name.trim() !== "";

  const handleSave = useCallback(async () => {
    if (!criteria || busy) return;
    if (!name.trim()) {
      setError("名前を入力してください");
      return;
    }
    setBusy(true);
    setError("");
    try {
      // 作成は操作履歴に記録される (元に戻すと削除。成功は記録のトーストで知らせる。#126)。
      const created = await playlistsApi.createSmartPlaylist(
        name.trim(),
        withSearchScope(criteria, target),
      );
      onSaved(created);
      onClose();
    } catch (e) {
      pushToast("error", `スマートプレイリストを作れませんでした: ${e}`);
      setBusy(false);
    }
  }, [criteria, busy, name, target, onSaved, onClose, pushToast]);

  useEscapeKey(onClose, { enabled: !busy });

  return (
    <div className="modal-overlay" onClick={busy ? undefined : onClose}>
      <div
        className="modal"
        style={{ width: 480, maxWidth: "calc(100vw - 32px)" }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h2>
            <Icon name="sliders" size={16} /> 検索をスマートプレイリストとして保存
          </h2>
          <button className="modal-close" onClick={onClose} disabled={busy}>
            <Icon name="x" size={16} />
          </button>
        </div>
        <form
          className="modal-body"
          style={{ padding: 16, display: "flex", flexDirection: "column", gap: 12 }}
          onSubmit={(e) => {
            e.preventDefault();
            if (canSave) handleSave();
          }}
        >
          <div style={{ fontSize: 12.5, color: "var(--mut)" }}>
            検索
            {target.scope ? `（プレイリスト『${target.scope.name}』の中）` : "（ライブラリ全体）"}:{" "}
            <code style={{ color: "var(--tx)", wordBreak: "break-all" }}>{target.query}</code>
          </div>
          <input
            className="rip-input"
            placeholder="プレイリスト名"
            aria-label="プレイリスト名"
            value={name}
            autoFocus
            disabled={busy}
            onChange={(e) => setName(e.target.value)}
          />
          {conversion === null && !error && (
            <div style={{ fontSize: 12.5, color: "var(--mut)" }}>条件を確かめています…</div>
          )}
          {unsupported.length > 0 && (
            <div
              role="alert"
              style={{ fontSize: 12.5, display: "flex", flexDirection: "column", gap: 6 }}
            >
              <div style={{ color: "var(--warn)" }}>
                次の検索語はスマートプレイリストの条件で同じ意味にできないため、保存できません。
                検索語を外すか書き換えてください。
              </div>
              <ul style={{ margin: 0, paddingLeft: 18, display: "flex", flexDirection: "column", gap: 2 }}>
                {unsupported.map((u, i) => (
                  <li key={`${i}:${u.token}`}>
                    <code>{u.token}</code> — {u.reason}
                  </li>
                ))}
              </ul>
            </div>
          )}
          {criteria && (
            <div style={{ fontSize: 12, color: "var(--mut)" }}>
              検索と同じ条件のスマートプレイリストを作り、開きます。ライブラリが変わると中身も追従します。
              条件はあとから「条件を編集」で変えられます。
            </div>
          )}
          {error && <div style={{ fontSize: 12.5, color: "var(--warn)" }}>{error}</div>}
          <div style={{ display: "flex", gap: 8, marginTop: 4, justifyContent: "flex-end" }}>
            <button className="toolbar-btn" type="button" onClick={onClose} disabled={busy}>
              キャンセル
            </button>
            <button
              className="toolbar-btn primary"
              type="submit"
              disabled={!canSave}
              title={unsupported.length > 0 ? "条件にできない検索語があります" : undefined}
            >
              <Icon name="sliders" size={14} /> {busy ? "保存中…" : "保存"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
