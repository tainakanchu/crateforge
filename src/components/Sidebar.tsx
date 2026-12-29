import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { useStore } from "../store/useStore";
import { useShallow } from "zustand/react/shallow";
import * as playlistsApi from "../api/playlists";
import { newActivityGroup } from "../api/activity";
import { Icon } from "./Icon";
import { DeletePlaylistDialog } from "./DeletePlaylistDialog";
import { MenuButton, MenuPopup } from "./Menu";
import type { MenuEntry } from "./Menu";
import { command, commandShortcut } from "../commands/registry";
import type { CommandId } from "../commands/registry";
import { registerCommandHandler } from "../commands/handlers";
import { goView as navigateToView, openPlaylist } from "../lib/navigation";
import { getTrackIdsData, hasTrackIdsData } from "../lib/trackDrag";
import appIcon from "../assets/app-icon.png";
import type { Playlist, ViewMode } from "../types";
import { setHistoryCount, subscribeSetHistories } from "../lib/setHistoryStore";
import { dragRegion } from "../lib/windowChrome";
import { Wordmark } from "./Wordmark";

interface SidebarProps {
  onPlaylistsChanged: () => void;
  onEditSmart: (playlistId: number | null, name?: string) => void;
  /** USB 書き出しダイアログを、このプレイリスト / フォルダを選んだ状態で開く。 */
  onUsbExport: (playlistIds: number[]) => void;
  /** このプレイリストを M3U8 に書き出すダイアログを開く (#290)。フォルダには出さない。 */
  onM3uExport: (playlistId: number) => void;
  /** Rules (YAML でスマートプレイリストを定義) パネルを開く。 */
  onOpenRules: () => void;
  /** 設定ダイアログを開く (フッターの「設定」)。 */
  onOpenSettings: () => void;
  /** キーボードショートカット一覧を開く (フッターの ?)。 */
  onOpenHelp: () => void;
  /** ライブラリ変更のたびに増える値。スマートプレイリストの件数を数え直す (D9)。 */
  reloadKey?: number;
  /** ロゴの行をウィンドウのドラッグ領域にするか (lib/windowChrome)。 */
  titlebarDrag: boolean;
}

/** サイドバー右クリック用メニューの状態（位置＋対象プレイリスト） */
interface SidebarMenuState {
  x: number;
  y: number;
  pl: Playlist;
}

interface SidebarMenuAction {
  id: string;
  icon: string;
  label: string;
  /** 破壊的操作（赤字表示用） */
  danger?: boolean;
  run: () => void;
}

/** TrackContextMenu に倣った、キーボード完結のサイドバー用コンテキストメニュー */
function SidebarContextMenu({
  x,
  y,
  actions,
  onClose,
}: {
  x: number;
  y: number;
  actions: SidebarMenuAction[];
  onClose: () => void;
}) {
  const containerRef = useRef<HTMLDivElement>(null);
  const [activeIndex, setActiveIndex] = useState(0);

  const activate = useCallback(
    (i: number) => {
      const a = actions[i];
      if (!a) return;
      a.run();
      onClose();
    },
    [actions, onClose],
  );

  const handleKeyDown = useCallback(
    (e: React.KeyboardEvent) => {
      // メニュー表示中は App.tsx のグローバルショートカットへ渡さない
      e.stopPropagation();
      const len = actions.length;
      switch (e.key) {
        case "ArrowDown":
          e.preventDefault();
          setActiveIndex((i) => (i + 1) % len);
          return;
        case "ArrowUp":
          e.preventDefault();
          setActiveIndex((i) => (i - 1 + len) % len);
          return;
        case "Enter":
        case " ":
          e.preventDefault();
          activate(activeIndex);
          return;
        case "Escape":
          e.preventDefault();
          onClose();
          return;
      }
    },
    [actions.length, activeIndex, activate, onClose],
  );

  // 開いたらメニューへフォーカス（キーボード操作を即受け付ける）
  useEffect(() => {
    containerRef.current?.focus({ preventScroll: true });
  }, []);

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
      {actions.map((a, i) => (
        <div
          key={a.id}
          className={"context-menu-item" + (activeIndex === i ? " active" : "")}
          data-active={activeIndex === i || undefined}
          onMouseEnter={() => setActiveIndex(i)}
          onClick={() => activate(i)}
        >
          <Icon name={a.icon} size={14} />
          <span style={a.danger ? { color: "#f4736b" } : undefined}>{a.label}</span>
        </div>
      ))}
    </div>
  );
}

interface NavItem {
  mode: Exclude<ViewMode, "playlist">;
  icon: string;
  label: string;
}

// 表記・アイコンは commands/registry から引く (コマンドパレットの「移動」と同じ定義。
// Toolbar の VIEW_TITLE とも揃える: D8)。Inbox は機能名なので英語のまま。
const NAV_COMMANDS: [Exclude<ViewMode, "playlist">, CommandId][] = [
  ["library", "goLibrary"],
  ["inbox", "goInbox"],
  ["history", "goHistory"],
  ["artists", "goArtists"],
  ["recent", "goRecent"],
];
const NAV: NavItem[] = NAV_COMMANDS.map(([mode, id]) => {
  const c = command(id);
  return { mode, icon: c.icon, label: c.label };
});

/// アプリに戻ったときにスマートプレイリストの件数を数え直す最短間隔 (バックエンドの一覧キャッシュの寿命と同じ)。
const SMART_COUNT_REFOCUS_MS = 60_000;

export function Sidebar({
  onPlaylistsChanged,
  onEditSmart,
  onUsbExport,
  onM3uExport,
  onOpenRules,
  onOpenSettings,
  onOpenHelp,
  reloadKey,
  titlebarDrag,
}: SidebarProps) {
  const {
    viewMode,
    playlists,
    selectedPlaylistId,
    setViewMode,
    setSelectedPlaylistId,
    setSearchQuery,
    collapsedFolders,
    toggleFolder,
    pushToast,
    inboxCount,
    exitTriage,
    pushRecentPlaylist,
  } = useStore(
    useShallow((s) => ({
      viewMode: s.viewMode,
      playlists: s.playlists,
      selectedPlaylistId: s.selectedPlaylistId,
      setViewMode: s.setViewMode,
      setSelectedPlaylistId: s.setSelectedPlaylistId,
      setSearchQuery: s.setSearchQuery,
      collapsedFolders: s.collapsedFolders,
      toggleFolder: s.toggleFolder,
      pushToast: s.pushToast,
      inboxCount: s.inboxCount,
      exitTriage: s.exitTriage,
      pushRecentPlaylist: s.pushRecentPlaylist,
    })),
  );

  // 一覧からドラッグしてきたトラックのドロップ先ハイライト (playlistId)。
  const [dropTargetId, setDropTargetId] = useState<number | null>(null);

  // スマートプレイリストのライブ評価件数 (D9)。一覧の trackCount は静的な行数なので
  // スマートは 0 になる → 一覧とは別に非同期で数え、通常プレイリストと同じ位置に出す。
  const [smartCounts, setSmartCounts] = useState<Record<number, number>>({});
  const hasSmart = playlists.some((p) => p.isSmart);
  // 相対日付の条件 (「追加日が過去 7 日以内」など) は時間がたつと結果が変わるので、
  // アプリに戻ったとき (ウィンドウのフォーカス / 表示) にも数え直す。全スマートを評価するので
  // 前回の取得から SMART_COUNT_REFOCUS_MS 以内なら取り直さない。
  const [refocusTick, setRefocusTick] = useState(0);
  const lastSmartCountAt = useRef(0);
  useEffect(() => {
    const onRefocus = () => {
      if (document.visibilityState === "hidden") return;
      if (Date.now() - lastSmartCountAt.current < SMART_COUNT_REFOCUS_MS) return;
      // focus と visibilitychange が続けて来ても 1 回だけ取り直すよう、ここで時刻を進める。
      lastSmartCountAt.current = Date.now();
      setRefocusTick((n) => n + 1);
    };
    window.addEventListener("focus", onRefocus);
    document.addEventListener("visibilitychange", onRefocus);
    return () => {
      window.removeEventListener("focus", onRefocus);
      document.removeEventListener("visibilitychange", onRefocus);
    };
  }, []);
  useEffect(() => {
    if (!hasSmart) {
      setSmartCounts({});
      return;
    }
    let cancelled = false;
    lastSmartCountAt.current = Date.now();
    playlistsApi
      .getSmartPlaylistCounts()
      .then((c) => {
        if (!cancelled) setSmartCounts(c);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [hasSmart, playlists, reloadKey, refocusTick]);

  // Set History badge (#123)。件数はキャッシュし、保存・削除のときだけ読み直す
  // (以前は描画のたびに localStorage を読んで JSON.parse していた #293)。
  const historyCount = useSyncExternalStore(subscribeSetHistories, setHistoryCount);

  const [editingId, setEditingId] = useState<number | null>(null);
  const [editingName, setEditingName] = useState("");
  // 右クリック / アプリケーションキーで開くコンテキストメニュー
  const [menu, setMenu] = useState<SidebarMenuState | null>(null);
  // 新規作成のインライン入力（プレイリスト/フォルダ）
  const [creating, setCreating] = useState<null | { isFolder: boolean }>(null);
  const [creatingName, setCreatingName] = useState("");
  const [blankMenu, setBlankMenu] = useState<{ x: number; y: number } | null>(null);

  const goView = useCallback(
    (mode: Exclude<ViewMode, "playlist">) =>
      navigateToView({ exitTriage, setViewMode, setSelectedPlaylistId, setSearchQuery }, mode),
    [setViewMode, setSelectedPlaylistId, setSearchQuery, exitTriage],
  );

  const handlePlaylistClick = useCallback(
    (pl: Playlist) => {
      if (pl.isFolder) return;
      openPlaylist({ exitTriage, setViewMode, setSelectedPlaylistId, setSearchQuery }, pl.playlistId);
    },
    [setViewMode, setSelectedPlaylistId, setSearchQuery, exitTriage],
  );

  // 新規作成はインライン入力で受け付ける（window.prompt を使わない）
  const startCreate = useCallback((isFolder: boolean) => {
    setCreating({ isFolder });
    setCreatingName("");
  }, []);

  // コマンドパレットの「新規プレイリスト / 新規フォルダ」から同じインライン入力を開く。
  useEffect(() => {
    const offs = [
      registerCommandHandler("newPlaylist", () => startCreate(false)),
      registerCommandHandler("newFolder", () => startCreate(true)),
    ];
    return () => offs.forEach((off) => off());
  }, [startCreate]);

  const commitCreate = useCallback(async () => {
    if (!creating) return;
    const name = creatingName.trim();
    const isFolder = creating.isFolder;
    setCreating(null);
    if (!name) return;
    try {
      await playlistsApi.createPlaylist(name, null, isFolder);
      onPlaylistsChanged();
    } catch (err) {
      pushToast("error", `作成に失敗しました: ${err}`);
    }
  }, [creating, creatingName, onPlaylistsChanged, pushToast]);

  const startRename = useCallback((pl: Playlist) => {
    setEditingId(pl.playlistId);
    setEditingName(pl.name);
  }, []);

  const commitRename = useCallback(async () => {
    if (editingId === null) return;
    const name = editingName.trim();
    if (name) {
      try {
        await playlistsApi.renamePlaylist(editingId, name);
        onPlaylistsChanged();
      } catch (err) {
        pushToast("error", `名前を変更できませんでした: ${err}`);
      }
    }
    setEditingId(null);
  }, [editingId, editingName, onPlaylistsChanged, pushToast]);

  // プレイリスト/フォルダの複製。スマートは条件ごと、通常は曲ごと複製する。
  const handleDuplicate = useCallback(
    async (pl: Playlist) => {
      if (pl.isFolder) {
        pushToast("info", "フォルダは複製できません");
        return;
      }
      const newName = `${pl.name} copy`;
      try {
        if (pl.isSmart) {
          const criteria = await playlistsApi.getSmartCriteria(pl.playlistId);
          if (!criteria) throw new Error("no criteria");
          await playlistsApi.createSmartPlaylist(newName, criteria);
        } else {
          // limit 未指定だとバックエンドが 500 件で打ち切るため、全曲を明示的に取得する。
          const tracks = await playlistsApi.getPlaylistTracks(pl.playlistId, 1_000_000);
          // 作成と曲の追加は操作履歴で 1 件にまとめる (#126)。
          const group = newActivityGroup();
          const created = await playlistsApi.createPlaylist(
            newName,
            pl.parentPersistentId,
            false,
            group,
          );
          const ids = tracks.map((t) => t.trackId);
          if (ids.length > 0) {
            await playlistsApi.addTracksToPlaylist(created.playlistId, ids, group);
          }
        }
        // 成功は操作履歴の記録のトーストで知らせる (戻せないときも要約を出す。#126)。
        onPlaylistsChanged();
      } catch (err) {
        pushToast("error", `複製に失敗しました: ${err}`);
      }
    },
    [onPlaylistsChanged, pushToast],
  );

  // 削除確認ダイアログの対象 (null で非表示)。window.confirm は使わない。
  const [deleteTarget, setDeleteTarget] = useState<Playlist | null>(null);
  const handleDelete = useCallback((pl: Playlist) => setDeleteTarget(pl), []);

  // 削除後: 表示中のプレイリスト (中身ごと削除ならフォルダ配下も) が消えたらライブラリへ戻る。
  const handleDeleted = useCallback(
    (pl: Playlist, withContents: boolean) => {
      const sel = playlists.find((p) => p.playlistId === selectedPlaylistId);
      let gone = selectedPlaylistId === pl.playlistId;
      if (!gone && withContents && sel && pl.persistentId) {
        // 選択中のプレイリストの祖先に削除したフォルダがあるか。
        let cur: Playlist | undefined = sel;
        for (let guard = 0; cur && guard < 64; guard++) {
          if (cur.parentPersistentId === pl.persistentId) {
            gone = true;
            break;
          }
          const parent: string | null = cur.parentPersistentId;
          cur = parent ? playlists.find((p) => p.persistentId === parent) : undefined;
        }
      }
      if (gone) {
        setSelectedPlaylistId(null);
        setViewMode("library");
      }
      onPlaylistsChanged();
    },
    [playlists, selectedPlaylistId, setSelectedPlaylistId, setViewMode, onPlaylistsChanged],
  );

  // 対象プレイリスト/フォルダ向けのメニュー項目を組み立てる
  const buildMenuActions = useCallback(
    (pl: Playlist): SidebarMenuAction[] => {
      const editable = pl.isSmart && !pl.isFolder;
      const actions: SidebarMenuAction[] = [
        { id: "rename", icon: "edit", label: "名前を変更", run: () => startRename(pl) },
      ];
      if (!pl.isFolder) {
        actions.push({
          id: "duplicate",
          icon: "filePlus",
          label: "複製",
          run: () => handleDuplicate(pl),
        });
      }
      actions.push({
        id: "usb-export",
        icon: "upload",
        label: "USB に書き出し…",
        run: () => onUsbExport([pl.playlistId]),
      });
      if (!pl.isFolder) {
        actions.push({
          id: "m3u-export",
          icon: "playlistFile",
          label: "M3U8 に書き出し…",
          run: () => onM3uExport(pl.playlistId),
        });
      }
      if (editable) {
        actions.push({
          id: "edit",
          icon: "sliders",
          label: "条件を編集",
          run: () => onEditSmart(pl.playlistId, pl.name),
        });
      }
      actions.push({
        id: "delete",
        icon: "trash",
        label: "削除…",
        danger: true,
        run: () => handleDelete(pl),
      });
      return actions;
    },
    [startRename, handleDuplicate, onEditSmart, onUsbExport, onM3uExport, handleDelete],
  );

  // === トラックのドロップ受け入れ (TrackTable / Similar からの D&D) ===
  // 受け取れるのは「通常プレイリスト」だけ。フォルダとスマートは条件で決まるので対象外。
  // 表示中のプレイリスト自身も除く（並べ替えドラッグの取りこぼしで重複追加しないため）。
  const canDropTracks = useCallback(
    (pl: Playlist) =>
      !pl.isFolder &&
      !pl.isSmart &&
      !(viewMode === "playlist" && pl.playlistId === selectedPlaylistId),
    [viewMode, selectedPlaylistId],
  );

  const handleTracksDragOver = useCallback(
    (e: React.DragEvent, pl: Playlist) => {
      if (!canDropTracks(pl) || !hasTrackIdsData(e.dataTransfer)) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = "copy";
      setDropTargetId((cur) => (cur === pl.playlistId ? cur : pl.playlistId));
    },
    [canDropTracks],
  );

  const handleTracksDragLeave = useCallback((e: React.DragEvent, pl: Playlist) => {
    // 子要素へ移っただけならハイライトを消さない。
    if (e.currentTarget.contains(e.relatedTarget as Node)) return;
    // 隣の行へ移ったときは、そちらの dragover が既に立てた印を消さない。
    setDropTargetId((cur) => (cur === pl.playlistId ? null : cur));
  }, []);

  const handleTracksDrop = useCallback(
    async (e: React.DragEvent, pl: Playlist) => {
      if (!canDropTracks(pl) || !hasTrackIdsData(e.dataTransfer)) return;
      e.preventDefault();
      e.stopPropagation();
      setDropTargetId(null);
      const ids = getTrackIdsData(e.dataTransfer);
      if (ids.length === 0) return;
      try {
        await playlistsApi.addTracksToPlaylist(pl.playlistId, ids);
        pushRecentPlaylist(pl.playlistId);
        // 成功は操作履歴の記録のトーストで知らせる (戻せないときも要約を出す。#126)。
        onPlaylistsChanged();
      } catch (err) {
        pushToast("error", `追加に失敗しました: ${err}`);
      }
    },
    [canDropTracks, onPlaylistsChanged, pushRecentPlaylist, pushToast],
  );

  const rootPlaylists = useMemo(() => playlists.filter((p) => !p.parentPersistentId), [playlists]);
  // 親 → 子の一覧。ノードごとに playlists 全体を filter すると O(P²) になるので一度だけ組む (#293)。
  const childrenByParent = useMemo(() => {
    const m = new Map<string | null, Playlist[]>();
    for (const p of playlists) {
      const key = p.parentPersistentId;
      const list = m.get(key);
      if (list) list.push(p);
      else m.set(key, [p]);
    }
    return m;
  }, [playlists]);
  const childrenOf = (parentId: string | null) => childrenByParent.get(parentId) ?? [];

  const renderPlaylist = (pl: Playlist, depth: number): React.ReactNode => {
    const children = childrenOf(pl.persistentId);
    const isActive = viewMode === "playlist" && selectedPlaylistId === pl.playlistId;
    const isEditing = editingId === pl.playlistId;
    const isCollapsed = pl.isFolder && collapsedFolders.includes(pl.playlistId);

    return (
      <div key={pl.id}>
        <div
          className={
            "cb-prow" +
            (isActive ? " on" : "") +
            (pl.isFolder ? " fold" : "") +
            (dropTargetId === pl.playlistId ? " dragover" : "")
          }
          style={{ paddingLeft: `${15 + depth * 14}px` }}
          onDragOver={(e) => handleTracksDragOver(e, pl)}
          onDragLeave={(e) => handleTracksDragLeave(e, pl)}
          onDrop={(e) => handleTracksDrop(e, pl)}
          onClick={() =>
            pl.isFolder ? toggleFolder(pl.playlistId) : handlePlaylistClick(pl)
          }
          tabIndex={0}
          onDoubleClick={(e) => {
            e.stopPropagation();
            startRename(pl);
          }}
          onContextMenu={(e) => {
            e.preventDefault();
            if (isEditing) return;
            setMenu({ x: e.clientX, y: e.clientY, pl });
          }}
          onKeyDown={(e) => {
            if (isEditing) return;
            // アプリケーションキー / Shift+F10 でメニューを開く
            if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
              e.preventDefault();
              const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
              setMenu({ x: r.left + 12, y: r.bottom - 4, pl });
            }
          }}
          title={
            pl.isFolder
              ? "クリックで開閉 / ダブルクリックで名前変更"
              : pl.isSmart
                ? "スマートプレイリスト — 右クリックでメニュー（条件を編集）"
                : "曲をドロップで追加 / ダブルクリックで名前変更、右クリックでメニュー"
          }
        >
          {pl.isFolder && (
            <Icon
              name="chevronR"
              size={11}
              style={{
                flexShrink: 0,
                opacity: 0.7,
                transition: "transform .12s",
                transform: isCollapsed ? undefined : "rotate(90deg)",
              }}
            />
          )}
          <Icon
            name={pl.isFolder ? "folder" : pl.isSmart ? "sliders" : "music"}
            size={14}
          />
          {isEditing ? (
            <input
              autoFocus
              className="cb-rename"
              value={editingName}
              onChange={(e) => setEditingName(e.target.value)}
              onBlur={commitRename}
              onKeyDown={(e) => {
                if (e.key === "Enter") commitRename();
                if (e.key === "Escape") setEditingId(null);
              }}
              onClick={(e) => e.stopPropagation()}
            />
          ) : (
            <>
              <span className="cb-prow-label">{pl.name}</span>
              {!pl.isFolder && !pl.isSmart && (
                <span className="ct">{pl.trackCount.toLocaleString()}</span>
              )}
              {pl.isSmart && smartCounts[pl.playlistId] != null && (
                <span className="ct" title="条件に一致する曲数（ライブ）">
                  {smartCounts[pl.playlistId].toLocaleString()}
                </span>
              )}
            </>
          )}
        </div>
        {!isCollapsed && children.map((c) => renderPlaylist(c, depth + 1))}
      </div>
    );
  };

  // ＋ メニューと、一覧の空き領域の右クリックメニューは同じ定義から描く。
  const createEntries: MenuEntry[] = [
    { ...command("newPlaylist"), kind: "item", onSelect: () => startCreate(false) },
    { ...command("newSmartPlaylist"), kind: "item", onSelect: () => onEditSmart(null) },
    { ...command("newFolder"), kind: "item", onSelect: () => startCreate(true) },
    { kind: "separator", id: "sep-rules" },
    {
      ...command("openRules"),
      kind: "item",
      title: "YAML のルールからスマートプレイリストを作る",
      onSelect: onOpenRules,
    },
  ];
  const settingsCmd = command("openSettings");
  const settingsKey = commandShortcut("openSettings");
  const helpCmd = command("openShortcutHelp");
  const activityCmd = command("openActivity");
  const openActivity = useStore((s) => s.openActivity);

  return (
    <aside className="cb-side">
      {/* Windows / macOS ではタイトルバーの帯の左端 (ロゴ・アプリ名のどこでもドラッグ)。
          macOS は左に信号機ボタンが重なるので、CSS (.mac-chrome) で場所を空ける。 */}
      <div className="cb-brand" {...dragRegion("deep", titlebarDrag)}>
        {/* アプリの正規アイコン（src-tauri/icons と同じ素材）を表示する。 */}
        <img className="cb-logo-img" src={appIcon} width={24} height={24} alt="" />
        <Wordmark className="cb-wordmark" />
      </div>

      <div className="cb-lbl">ライブラリ</div>
      {NAV.map((n) => (
        <div
          key={n.mode}
          className={"cb-nav" + (viewMode === n.mode ? " on" : "")}
          onClick={() => goView(n.mode)}
        >
          <Icon name={n.icon} size={16} />
          <span className="cb-nav-label">{n.label}</span>
          {n.mode === "inbox" && inboxCount > 0 && (
            <span
              className="cb-nav-badge"
              title={`Inbox ${inboxCount} 曲（最近追加した曲 +「あとで」に回した曲）`}
            >
              {inboxCount > 999 ? "999+" : inboxCount}
            </span>
          )}
          {n.mode === "history" && historyCount > 0 && (
            <span className="cb-nav-badge" title={`${historyCount} 件のセット履歴`}>
              {historyCount > 999 ? "999+" : historyCount}
            </span>
          )}
        </div>
      ))}

      <div className="cb-lbl">
        <span>プレイリスト</span>
        <span className="cb-lbl-actions">
          <MenuButton
            entries={createEntries}
            menuLabel="新規作成"
            className="cb-iconbtn"
            title="新規作成"
            ariaLabel="新規作成"
            align="start"
            width={260}
          >
            <Icon name="plus" size={14} />
          </MenuButton>
        </span>
      </div>

      <div
        className="cb-pl"
        onContextMenu={(e) => {
          // 行の上で右クリックされた場合は既存の行メニューに任せる
          if ((e.target as HTMLElement).closest(".cb-prow")) return;
          e.preventDefault();
          setBlankMenu({ x: e.clientX, y: e.clientY });
        }}
      >
        {creating && (
          // 新規作成のインライン入力行
          <div className="cb-prow" style={{ paddingLeft: "15px" }}>
            <Icon name={creating.isFolder ? "folder" : "music"} size={14} />
            <input
              autoFocus
              className="cb-rename"
              placeholder={creating.isFolder ? "新規フォルダ…" : "新規プレイリスト…"}
              value={creatingName}
              onChange={(e) => setCreatingName(e.target.value)}
              onBlur={commitCreate}
              onKeyDown={(e) => {
                if (e.key === "Enter") commitCreate();
                if (e.key === "Escape") setCreating(null);
              }}
            />
          </div>
        )}
        {rootPlaylists.length === 0 ? (
          !creating && (
            <div className="cb-side-empty">
              プレイリストはまだありません。iTunes XML を取り込むか、新しく作成してください。
            </div>
          )
        ) : (
          rootPlaylists.map((pl) => renderPlaylist(pl, 0))
        )}
      </div>

      {blankMenu && (
        <MenuPopup
          entries={createEntries}
          label="新規作成"
          placement={{ x: blankMenu.x, y: blankMenu.y }}
          width={260}
          onClose={() => setBlankMenu(null)}
        />
      )}

      {menu && (
        <>
          {/* クリックアウェイ用の透明オーバーレイ */}
          <div
            style={{ position: "fixed", inset: 0, zIndex: 99 }}
            onClick={() => setMenu(null)}
            onContextMenu={(e) => {
              e.preventDefault();
              setMenu(null);
            }}
          />
          {menu && (
            <SidebarContextMenu
              x={menu.x}
              y={menu.y}
              actions={buildMenuActions(menu.pl)}
              onClose={() => setMenu(null)}
            />
          )}
        </>
      )}

      {/* 設定・操作履歴 (#126)・ショートカット一覧の入口はここだけ (#254)。 */}
      <div className="cb-side-foot">
        <button
          type="button"
          className="cb-side-footbtn"
          onClick={onOpenSettings}
          title={`${settingsCmd.label}${settingsKey ? ` (${settingsKey})` : ""}`}
        >
          <Icon name={settingsCmd.icon} size={15} />
          {settingsCmd.label}
        </button>
        <button
          type="button"
          className="cb-side-footbtn"
          onClick={() => openActivity()}
          title="操作履歴 (元に戻す)"
        >
          <Icon name={activityCmd.icon} size={15} />
          {activityCmd.label}
        </button>
        <button
          type="button"
          className="cb-side-footbtn cb-side-footq"
          onClick={onOpenHelp}
          title={`${helpCmd.label} (?)`}
          aria-label={helpCmd.label}
        >
          ?
        </button>
      </div>

      {deleteTarget && (
        <DeletePlaylistDialog
          playlist={deleteTarget}
          playlists={playlists}
          onClose={() => setDeleteTarget(null)}
          onDeleted={(withContents) => handleDeleted(deleteTarget, withContents)}
        />
      )}
    </aside>
  );
}
