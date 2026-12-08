import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { open } from "@tauri-apps/plugin-dialog";
import * as libraryApi from "../api/library";
import { useStore } from "../store/useStore";
import { AUDIO_EXTENSIONS } from "../lib/audioExtensions";
import { relocateFallbackToast } from "../lib/activity";
import { Icon, Stars } from "./Icon";
import { menuAcceleratorOf, resolveMenuAccelerator } from "../lib/contextMenuKeys";
import type { Playlist, Track } from "../types";

interface TrackContextMenuProps {
  x: number;
  y: number;
  /** メニュー先頭に出す見出し（曲名 or "N tracks selected"） */
  headerLabel: string;
  /** 右クリック対象（or 先頭選択曲）の現在のレーティング 0-5 */
  ratingStars: number;
  /** 対象曲のジャンルタグ（スペース区切りを分解済み） */
  genreTags: string[];
  /** ライブラリ内の全プレイリスト（フォルダ階層の解決に使う） */
  playlists: Playlist[];
  /** 「前回入れたプレイリスト」(存在チェック済み・追加可能なもののみ・新しい順) */
  recentPlaylists: Playlist[];
  /** プレイリスト表示中で「このプレイリストから削除」を出すか */
  showRemoveFromPlaylist: boolean;
  /** 「Finder / エクスプローラーで表示」の対象パス。null なら項目を無効表示にする */
  revealPath: string | null;
  /**
   * 「ファイルの場所を指定…」の対象曲（単曲メニューのときだけ渡す）。null なら項目を出さない。
   * リンク切れの曲だけでなく、ファイルがある曲も別の場所へ付け替えられる。
   */
  relocateTrack: Track | null;
  /** 「ライブラリから削除…」の対象曲数（選択件数。1 以上で項目を出す） */
  deleteCount: number;
  /** 「曲名を編集」(単曲のときだけ渡す。null なら項目を出さない)。一覧の曲名セルをインライン編集する。 */
  onEditTitle: (() => void) | null;
  /** 「曲名をコピー」: 対象曲の曲名を改行区切りでクリップボードへ。 */
  onCopyTitle: () => void;
  onClose: () => void;
  onPlay: () => void;
  onSetRating: (stars: number) => void;
  onAddToCrate: () => void;
  onPlayNext: () => void;
  onEnqueue: () => void;
  onAnalyze: () => void;
  onFindSimilar: () => void;
  onConvert: () => void;
  onConvertReplace: () => void;
  onGetInfo: () => void;
  onRemoveFromPlaylist: () => void;
  onReveal: () => void;
  onDelete: () => void;
  onAddToPlaylist: (playlistId: number) => void;
  onAddTag: () => void;
  onRemoveTag: (tag: string) => void;
}

/** プレイリストが属するフォルダのパス（"親 / 子"）。トップレベルは ""。 */
function folderPath(playlists: Playlist[], p: Playlist): string {
  const byPid = new Map<string, Playlist>();
  for (const pl of playlists) {
    if (pl.persistentId) byPid.set(pl.persistentId, pl);
  }
  const names: string[] = [];
  let cur: Playlist | undefined = p.parentPersistentId
    ? byPid.get(p.parentPersistentId)
    : undefined;
  let guard = 0;
  while (cur && guard++ < 32) {
    names.unshift(cur.name);
    cur = cur.parentPersistentId ? byPid.get(cur.parentPersistentId) : undefined;
  }
  return names.join(" / ");
}

/** OS ごとのファイルマネージャ名で「…で表示」の文言を出す。 */
export const REVEAL_LABEL = (() => {
  const ua = typeof navigator !== "undefined" ? navigator.userAgent : "";
  if (ua.includes("Mac")) return "Finder で表示";
  if (ua.includes("Win")) return "エクスプローラーで表示";
  return "ファイルマネージャで表示";
})();

/** パス文字列の親フォルダ（区切りが無ければ null）。OS 依存の区切り両方に対応する。 */
function parentDir(path: string): string | null {
  const i = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  return i > 0 ? path.slice(0, i) : null;
}

/**
 * 「ファイルの場所を指定…」: ファイル選択ダイアログで新しい場所を選ばせ、曲の location を付け替える。
 * メニューは先に閉じる (アンマウントされる) ので、hooks ではなく store を直接触る。
 * 一覧の再読み込みは Rust 側が送る library-changed に任せる。
 */
async function pickAndRelocate(track: Track): Promise<void> {
  const { pushToast } = useStore.getState();
  // 今のファイルがあるなら同じフォルダから開く (無いフォルダを渡すとダイアログが失敗しうる)。
  const defaultPath =
    track.fileExists && track.locationPath ? parentDir(track.locationPath) ?? undefined : undefined;
  try {
    const picked = await open({
      title: `「${track.name || "(unknown)"}」のファイルを選択`,
      multiple: false,
      directory: false,
      defaultPath,
      filters: [{ name: "Audio files", extensions: [...AUDIO_EXTENSIONS] }],
    });
    if (typeof picked !== "string") return;
    // 成功は操作履歴の記録のトーストで知らせる (#126)。同じパスを指定し直した (記録なし) ときはここで知らせる。
    const fallback = relocateFallbackToast(await libraryApi.relocateTrackFile(track.trackId, picked));
    if (fallback) pushToast("success", fallback);
  } catch (err) {
    pushToast("error", `ファイルの場所を更新できませんでした: ${err}`);
  }
}

const FLY_W = 240;
const FLY_H = 360;

export function TrackContextMenu({
  x,
  y,
  headerLabel,
  ratingStars,
  genreTags,
  playlists,
  recentPlaylists,
  showRemoveFromPlaylist,
  revealPath,
  relocateTrack,
  deleteCount,
  onEditTitle,
  onCopyTitle,
  onClose,
  onPlay,
  onSetRating,
  onAddToCrate,
  onPlayNext,
  onEnqueue,
  onAnalyze,
  onFindSimilar,
  onConvert,
  onConvertReplace,
  onGetInfo,
  onRemoveFromPlaylist,
  onReveal,
  onDelete,
  onAddToPlaylist,
  onAddTag,
  onRemoveTag,
}: TrackContextMenuProps) {
  const containerRef = useRef<HTMLDivElement>(null);
  const submenuItemRef = useRef<HTMLDivElement>(null);
  const submenuRef = useRef<HTMLDivElement>(null);
  const filterRef = useRef<HTMLInputElement>(null);

  // 追加可能なプレイリスト（フォルダ/スマートを除外）
  const targetPlaylists = useMemo(
    () => playlists.filter((p) => !p.isFolder && !p.isSmart),
    [playlists],
  );

  // メニュー上のキーボードフォーカス位置
  const [activeIndex, setActiveIndex] = useState(0);
  const [ratingPreview, setRatingPreview] = useState<number | null>(null);

  // サブメニュー（プレイリスト追加）
  const [submenuOpen, setSubmenuOpen] = useState(false);
  const [subPos, setSubPos] = useState({ left: 0, top: 0 });
  const [filter, setFilter] = useState("");
  const [subIndex, setSubIndex] = useState(0);

  // ── メニュー項目（フォーカス可能なものだけ）を上から順に id 化 ──
  const navIds = useMemo(() => {
    // 「プレイリストに追加…」は Crate に追加の直下 (D5: 長いメニューの下に隠れないように)。
    const ids = ["play", "rating", "crate", "playlist", "playnext", "queue", "analyze", "similar", "convert", "convertReplace", "info"];
    if (onEditTitle) ids.push("editTitle");
    ids.push("copyTitle");
    // ファイルが無い曲では「表示」できないので、キーボード移動の対象からも外す。
    if (revealPath) ids.push("reveal");
    if (relocateTrack) ids.push("relocate");
    if (showRemoveFromPlaylist) ids.push("remove");
    if (deleteCount > 0) ids.push("delete");
    for (const p of recentPlaylists) ids.push(`recent:${p.playlistId}`);
    ids.push("addtag");
    for (const t of genreTags) ids.push(`tag:${t}`);
    return ids;
  }, [revealPath, relocateTrack, showRemoveFromPlaylist, deleteCount, recentPlaylists, genreTags, onEditTitle]);

  const idxOf = useCallback((id: string) => navIds.indexOf(id), [navIds]);
  const activeId = navIds[activeIndex] ?? navIds[0];

  // ── サブメニューの中身（フォルダでグルーピング＋検索フィルタ）──
  const subGroups = useMemo(() => {
    const q = filter.trim().toLowerCase();
    const filtered = q
      ? targetPlaylists.filter((p) => p.name.toLowerCase().includes(q))
      : targetPlaylists;
    const groupMap = new Map<string, Playlist[]>();
    for (const p of filtered) {
      const path = folderPath(playlists, p);
      const arr = groupMap.get(path);
      if (arr) arr.push(p);
      else groupMap.set(path, [p]);
    }
    return [...groupMap.entries()]
      .sort((a, b) => (a[0] === "" ? -1 : b[0] === "" ? 1 : a[0].localeCompare(b[0])))
      .map(([path, items]) => ({ path, items }));
  }, [targetPlaylists, playlists, filter]);

  const subNavIds = useMemo(
    () => subGroups.flatMap((g) => g.items.map((p) => p.playlistId)),
    [subGroups],
  );
  const safeSub = Math.min(subIndex, Math.max(0, subNavIds.length - 1));

  const ratingValue = ratingPreview ?? ratingStars;

  // ── 各種操作（実行後メニューを閉じる）──
  const runAndClose = useCallback(
    (fn: () => void) => () => {
      fn();
      onClose();
    },
    [onClose],
  );

  const applyRating = useCallback(
    (n: number) => {
      setRatingPreview(n);
      onSetRating(n);
    },
    [onSetRating],
  );

  const onRelocate = useCallback(() => {
    if (relocateTrack) void pickAndRelocate(relocateTrack);
  }, [relocateTrack]);

  const activateId = useCallback(
    (id: string) => {
      if (id === "play") return runAndClose(onPlay)();
      if (id === "crate") return runAndClose(onAddToCrate)();
      if (id === "playnext") return runAndClose(onPlayNext)();
      if (id === "queue") return runAndClose(onEnqueue)();
      if (id === "analyze") return runAndClose(onAnalyze)();
      if (id === "similar") return runAndClose(onFindSimilar)();
      if (id === "convert") return runAndClose(onConvert)();
      if (id === "convertReplace") return runAndClose(onConvertReplace)();
      if (id === "info") return runAndClose(onGetInfo)();
      if (id === "editTitle") return onEditTitle ? runAndClose(onEditTitle)() : undefined;
      if (id === "copyTitle") return runAndClose(onCopyTitle)();
      if (id === "remove") return runAndClose(onRemoveFromPlaylist)();
      if (id === "reveal") return runAndClose(onReveal)();
      if (id === "relocate") return runAndClose(onRelocate)();
      // 削除は確認モーダルを開くだけなので、メニューは閉じずに呼び出し側へ委ねる。
      if (id === "delete") return runAndClose(onDelete)();
      if (id === "addtag") return runAndClose(onAddTag)();
      if (id.startsWith("recent:")) {
        return runAndClose(() => onAddToPlaylist(Number(id.slice(7))))();
      }
      if (id.startsWith("tag:")) {
        return runAndClose(() => onRemoveTag(id.slice(4)))();
      }
    },
    [runAndClose, onPlay, onAddToCrate, onPlayNext, onEnqueue, onAnalyze, onFindSimilar, onConvert, onConvertReplace, onGetInfo, onEditTitle, onCopyTitle, onRemoveFromPlaylist, onReveal, onRelocate, onDelete, onAddTag, onAddToPlaylist, onRemoveTag],
  );

  // フライアウトの位置を「プレイリストに追加…」項目の現在位置に合わせる。
  // 開いた後にメニューがスクロールしても追従する (D5)。
  const placeSubmenu = useCallback(() => {
    const it = submenuItemRef.current;
    if (it) {
      const r = it.getBoundingClientRect();
      let left = r.right + 4;
      if (left + FLY_W > window.innerWidth - 8) {
        left = Math.max(8, r.left - FLY_W - 4);
      }
      let top = r.top - 6;
      if (top + FLY_H > window.innerHeight - 8) {
        top = Math.max(8, window.innerHeight - FLY_H - 8);
      }
      setSubPos({ left, top });
    }
  }, []);

  const openSubmenu = useCallback(() => {
    // 項目が一部スクロールで隠れていたら見える位置へ寄せてから配置する。
    submenuItemRef.current?.scrollIntoView({ block: "nearest" });
    placeSubmenu();
    setSubIndex(0);
    setFilter("");
    setSubmenuOpen(true);
  }, [placeSubmenu]);

  useEffect(() => {
    if (!submenuOpen) return;
    const el = containerRef.current;
    el?.addEventListener("scroll", placeSubmenu, { passive: true });
    window.addEventListener("resize", placeSubmenu);
    return () => {
      el?.removeEventListener("scroll", placeSubmenu);
      window.removeEventListener("resize", placeSubmenu);
    };
  }, [submenuOpen, placeSubmenu]);

  const closeSubmenu = useCallback(() => {
    setSubmenuOpen(false);
    containerRef.current?.focus({ preventScroll: true });
  }, []);

  // ── キーボード操作 ──
  const handleKeyDown = useCallback(
    (e: React.KeyboardEvent) => {
      // メニュー表示中は App.tsx のグローバルショートカットに渡さない
      e.stopPropagation();

      if (submenuOpen) {
        switch (e.key) {
          case "ArrowDown":
            e.preventDefault();
            setSubIndex((i) => Math.min(subNavIds.length - 1, i + 1));
            return;
          case "ArrowUp":
            e.preventDefault();
            setSubIndex((i) => Math.max(0, i - 1));
            return;
          case "Enter":
            e.preventDefault();
            if (subNavIds[safeSub] != null) runAndClose(() => onAddToPlaylist(subNavIds[safeSub]))();
            return;
          case "ArrowLeft":
          case "Escape":
            e.preventDefault();
            closeSubmenu();
            return;
          default:
            return; // 文字入力はフィルタへ
        }
      }

      const len = navIds.length;
      switch (e.key) {
        case "ArrowDown":
          e.preventDefault();
          setActiveIndex((i) => (i + 1) % len);
          return;
        case "ArrowUp":
          e.preventDefault();
          setActiveIndex((i) => (i - 1 + len) % len);
          return;
        case "ArrowRight":
          if (activeId === "playlist") {
            e.preventDefault();
            openSubmenu();
          } else if (activeId === "rating") {
            e.preventDefault();
            applyRating(Math.min(5, ratingValue + 0.5));
          }
          return;
        case "ArrowLeft":
          if (activeId === "rating") {
            e.preventDefault();
            applyRating(Math.max(0, ratingValue - 0.5));
          }
          return;
        case "Enter":
        case " ":
          e.preventDefault();
          if (activeId === "playlist") openSubmenu();
          else if (activeId !== "rating") activateId(activeId);
          return;
        case "Escape":
          e.preventDefault();
          onClose();
          return;
        default: {
          // アクセラレータキー (lib/contextMenuKeys.ts)。クリックと同じ動作 (メニューを閉じる)。
          // 出ている項目のキーだけが効く。サブメニュー表示中は上で return 済み (文字は絞り込みへ)。
          const accel = resolveMenuAccelerator(e, navIds);
          if (accel) {
            e.preventDefault();
            setActiveIndex(idxOf(accel));
            if (accel === "playlist") openSubmenu();
            else activateId(accel);
            return;
          }
          if (/^[0-5]$/.test(e.key)) {
            e.preventDefault();
            applyRating(Number(e.key));
            onClose();
          } else if (e.shiftKey) {
            // Shift+1〜5 → 0.5〜4.5 星 (#172 半星)。Shift 時の e.key は配列依存なので code で判定。
            const m = /^(?:Digit|Numpad)([1-5])$/.exec(e.code);
            if (m) {
              e.preventDefault();
              applyRating(Number(m[1]) - 0.5);
              onClose();
            }
          }
        }
      }
    },
    [submenuOpen, subNavIds, safeSub, navIds, idxOf, activeId, ratingValue, runAndClose, onAddToPlaylist, closeSubmenu, openSubmenu, applyRating, activateId, onClose],
  );

  // メニュー (とサブメニュー) の外を押したら閉じる。Esc はフォーカスがメニュー外に
  // 移っていても閉じられるよう window でも拾う。
  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      const t = e.target as Node | null;
      if (!t) return;
      if (containerRef.current?.contains(t) || submenuRef.current?.contains(t)) return;
      onClose();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      // メニュー内の Esc は handleKeyDown 側で処理する (サブメニューだけ閉じる場合がある)。
      const t = e.target as Node | null;
      if (t && (containerRef.current?.contains(t) || submenuRef.current?.contains(t))) return;
      onClose();
    };
    document.addEventListener("mousedown", onDown, true);
    window.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDown, true);
      window.removeEventListener("keydown", onKey);
    };
  }, [onClose]);

  // 開いたらメニューにフォーカス（キーボード操作を即受け付ける）
  useEffect(() => {
    containerRef.current?.focus({ preventScroll: true });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // サブメニューを開いたら検索入力へフォーカス
  useEffect(() => {
    if (submenuOpen) filterRef.current?.focus({ preventScroll: true });
  }, [submenuOpen]);

  // アクティブ項目をスクロールで見える位置へ（メイン）
  useEffect(() => {
    containerRef.current
      ?.querySelector('[data-active="true"]')
      ?.scrollIntoView({ block: "nearest" });
  }, [activeIndex]);

  // サブメニューのアクティブ項目をスクロール追従
  useEffect(() => {
    if (submenuOpen) {
      submenuRef.current
        ?.querySelector('[data-active="true"]')
        ?.scrollIntoView({ block: "nearest" });
    }
  }, [submenuOpen, safeSub]);

  // 画面外にはみ出さないよう位置を補正
  const [pos, setPos] = useState({ left: x, top: y });
  useLayoutEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const r = el.getBoundingClientRect();
    let left = x;
    let top = y;
    if (left + r.width > window.innerWidth - 8) {
      left = Math.max(8, window.innerWidth - r.width - 8);
    }
    if (top + r.height > window.innerHeight - 8) {
      top = Math.max(8, window.innerHeight - r.height - 8);
    }
    setPos({ left, top });
  }, [x, y]);

  // メイン項目の共通 props（ハイライト/ホバー連動）
  const itemProps = (id: string, opensSub = false) => ({
    className: "context-menu-item" + (activeId === id ? " active" : ""),
    "data-active": activeId === id || undefined,
    onMouseEnter: () => {
      setActiveIndex(idxOf(id));
      if (opensSub) openSubmenu();
      else if (submenuOpen) setSubmenuOpen(false);
    },
  });

  return (
    <div
      ref={containerRef}
      className="context-menu"
      style={{ top: pos.top, left: pos.left }}
      tabIndex={-1}
      onClick={(e) => e.stopPropagation()}
      onContextMenu={(e) => e.preventDefault()}
      onKeyDown={handleKeyDown}
    >
      <div className="context-menu-header">{headerLabel}</div>

      <div {...itemProps("play")} onClick={runAndClose(onPlay)}>
        <Icon name="play" size={14} /> 再生
        <Accel id="play" />
      </div>

      {/* レーティング（A） */}
      <div
        className={"context-menu-rating" + (activeId === "rating" ? " active" : "")}
        data-active={activeId === "rating" || undefined}
        onMouseEnter={() => {
          setActiveIndex(idxOf("rating"));
          if (submenuOpen) setSubmenuOpen(false);
        }}
      >
        <span className="lbl">
          <Icon name="star" size={14} /> 評価
        </span>
        <Stars value={ratingValue} size={15} onSet={(n) => applyRating(n)} />
      </div>

      <div {...itemProps("crate")} onClick={runAndClose(onAddToCrate)}>
        <Icon name="layers" size={14} /> Crate に追加
        <Accel id="crate" />
      </div>
      {/* プレイリストへ追加（B：サブメニュー）。よく使うので Crate の直下に置く (D5)。 */}
      <div
        ref={submenuItemRef}
        {...itemProps("playlist", true)}
        className={
          "context-menu-item has-sub" + (activeId === "playlist" || submenuOpen ? " active" : "")
        }
        onClick={openSubmenu}
      >
        <Icon name="folderPlus" size={14} />
        <span className="ell">プレイリストに追加…</span>
        <Accel id="playlist" />
        <Icon name="chevronR" size={14} className="ctx-sub-caret" />
      </div>
      <div {...itemProps("playnext")} onClick={runAndClose(onPlayNext)}>
        <Icon name="next" size={14} /> 次に再生
        <Accel id="playnext" />
      </div>
      <div {...itemProps("queue")} onClick={runAndClose(onEnqueue)}>
        <Icon name="queue" size={14} /> キューに追加
        <Accel id="queue" />
      </div>
      <div {...itemProps("analyze")} onClick={runAndClose(onAnalyze)}>
        <Icon name="sliders" size={14} /> 解析 (BPM / Key / Energy)
        <Accel id="analyze" />
      </div>
      <div {...itemProps("similar")} onClick={runAndClose(onFindSimilar)}>
        <Icon name="layers" size={14} /> 似た曲を探す
        <Accel id="similar" />
      </div>
      <div {...itemProps("convert")} onClick={runAndClose(onConvert)}>
        <Icon name="settings" size={14} /> 形式を変換…
        <Accel id="convert" />
      </div>
      <div {...itemProps("convertReplace")} onClick={runAndClose(onConvertReplace)}>
        <Icon name="settings" size={14} /> 変換して置き換え…
      </div>
      <div {...itemProps("info")} onClick={runAndClose(onGetInfo)}>
        <Icon name="info" size={14} /> 情報を見る / 編集
        <Accel id="info" />
      </div>
      {onEditTitle && (
        <div {...itemProps("editTitle")} onClick={runAndClose(onEditTitle)}>
          <Icon name="edit" size={14} /> 曲名を編集
          <Accel id="editTitle" />
        </div>
      )}
      <div {...itemProps("copyTitle")} onClick={runAndClose(onCopyTitle)}>
        <Icon name="copy" size={14} /> 曲名をコピー
        <Accel id="copyTitle" />
      </div>
      {/* Finder / エクスプローラーで表示（単曲・ファイルがある場合のみ有効） */}
      {revealPath ? (
        <div {...itemProps("reveal")} onClick={runAndClose(onReveal)}>
          <Icon name="folderOpen" size={14} /> {REVEAL_LABEL}
          <Accel id="reveal" />
        </div>
      ) : (
        <div className="context-menu-item disabled" title="ファイルが見つかりません">
          <Icon name="folderOpen" size={14} /> {REVEAL_LABEL}
        </div>
      )}
      {/* ファイルの場所を指定（単曲のみ）。リンク切れの曲は警告アイコンで目立たせる */}
      {relocateTrack && (
        <div
          {...itemProps("relocate")}
          onClick={runAndClose(onRelocate)}
          title={
            relocateTrack.fileExists
              ? "この曲のファイルを別の場所のファイルに付け替える"
              : "ファイルが見つかりません — 新しい場所のファイルを指定する"
          }
        >
          <Icon name={relocateTrack.fileExists ? "folder" : "warning"} size={14} />
          ファイルの場所を指定…
        </div>
      )}
      {showRemoveFromPlaylist && (
        <div {...itemProps("remove")} onClick={runAndClose(onRemoveFromPlaylist)}>
          <Icon name="minus" size={14} /> このプレイリストから外す
          <Accel id="remove" />
        </div>
      )}

      {/* ライブラリからの削除（破壊的操作なので区切って最後に、確認モーダル付き） */}
      {deleteCount > 0 && (
        <>
          <div className="context-menu-divider" />
          <div
            {...itemProps("delete")}
            className={"context-menu-item danger" + (activeId === "delete" ? " active" : "")}
            onClick={runAndClose(onDelete)}
          >
            <Icon name="trash" size={14} />
            <span className="ell">
              ライブラリから削除…
              {deleteCount > 1 ? `（${deleteCount} 曲）` : ""}
            </span>
            <Accel id="delete" />
          </div>
        </>
      )}

      <div className="context-menu-divider" />

      {/* 前回入れたプレイリスト（C） */}
      {recentPlaylists.length > 0 && (
        <>
          <div className="context-menu-section">最近追加したプレイリスト</div>
          {recentPlaylists.map((p) => (
            <div
              key={p.playlistId}
              {...itemProps(`recent:${p.playlistId}`)}
              onClick={runAndClose(() => onAddToPlaylist(p.playlistId))}
            >
              <Icon name="music" size={14} />
              <span className="ell">{p.name}</span>
              <span className="ctx-recent-badge">最近</span>
            </div>
          ))}
        </>
      )}

      {/* ジャンルタグ */}
      <div className="context-menu-section">ジャンルタグ</div>
      <div {...itemProps("addtag")} onClick={runAndClose(onAddTag)}>
        <Icon name="plus" size={14} /> タグを追加…
        <Accel id="addtag" />
      </div>
      {genreTags.map((tag) => (
        <div
          key={tag}
          {...itemProps(`tag:${tag}`)}
          onClick={runAndClose(() => onRemoveTag(tag))}
        >
          <Icon name="minus" size={14} /> 「{tag}」を外す
        </div>
      ))}

      {/* プレイリスト追加フライアウト。親の .context-menu は overflow-y:auto なので、
          中に入れると描画が切れる → body へポータルで出す (React のイベントは親へ伝わる)。 */}
      {submenuOpen &&
        createPortal(
        <div
          ref={submenuRef}
          className="context-menu context-menu-submenu"
          style={{ top: subPos.top, left: subPos.left }}
          onClick={(e) => e.stopPropagation()}
        >
          <input
            ref={filterRef}
            className="context-menu-filter"
            placeholder="プレイリストを絞り込み…"
            value={filter}
            onChange={(e) => {
              setFilter(e.target.value);
              setSubIndex(0);
            }}
          />
          {targetPlaylists.length === 0 ? (
            <div className="context-menu-empty">プレイリストがありません</div>
          ) : subNavIds.length === 0 ? (
            <div className="context-menu-empty">一致するプレイリストがありません</div>
          ) : (
            subGroups.map((group) => (
              <div key={group.path || "__top"}>
                {group.path && <div className="context-menu-section">{group.path}</div>}
                {group.items.map((p) => {
                  const idx = subNavIds.indexOf(p.playlistId);
                  return (
                    <div
                      key={p.playlistId}
                      className={"context-menu-item" + (idx === safeSub ? " active" : "")}
                      data-active={idx === safeSub || undefined}
                      onMouseEnter={() => setSubIndex(idx)}
                      onClick={runAndClose(() => onAddToPlaylist(p.playlistId))}
                    >
                      <Icon name="music" size={14} />
                      <span className="ell">{p.name}</span>
                    </div>
                  );
                })}
              </div>
            ))
          )}
        </div>,
          document.body,
        )}
    </div>
  );
}

/** 項目の右端に出すアクセラレータキーの表記 (lib/contextMenuKeys.ts の表から)。 */
function Accel({ id }: { id: string }) {
  const a = menuAcceleratorOf(id);
  return a ? (
    <span className="ctx-accel" aria-hidden>
      {a.hint}
    </span>
  ) : null;
}
