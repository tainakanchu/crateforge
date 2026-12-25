import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  useStore,
  RIGHT_RAIL_WIDTH_DEFAULT,
  clampRailWidthToViewport,
} from "../store/useStore";
import { useShallow } from "zustand/react/shallow";
import type { BpmTolOpt } from "../store/useStore";
import * as playbackApi from "../api/playback";
import * as playlistsApi from "../api/playlists";
import * as libraryApi from "../api/library";
import { newActivityGroup } from "../api/activity";
import * as analysisApi from "../api/analysis";
import * as audition from "../lib/audition";
import { isCasting } from "../api/cast";
import { buildSimilarReasons } from "../lib/similarReasons";
import { effectiveKeyCamelot, isKeyOverridden } from "../lib/keyNotation";
import { KeyChip } from "./KeyChip";
import { hasAnyAnchor, hasSectionSplits, smoothCrateOrder } from "../lib/setSmooth";
import { lintSet } from "../lib/setLint";
import { TRACK_IDS_MIME, parseTrackIds } from "../lib/trackDrag";
import { Icon, Stars } from "./Icon";
import { ratingToStars } from "../lib/rating";
import { Cover, ArtworkImg } from "./Cover";
import { SetArc } from "./SetArc";
import { useCurrentTrack } from "../hooks/useCurrentTrack";
import { ANALYZED_BPM_TITLE, effectiveBpm } from "../lib/bpm";
import { GigReadinessDialog } from "./GigReadinessDialog";
import { artGradient, bpmColor, leadingGlyph } from "../lib/art";
import type { RailTab, Track, SimilarHit, CrateSection } from "../types";
import {
  ANCHOR_CYCLE,
  ANCHOR_SHORT,
  ANCHOR_LABELS,
  SECTION_TEMPLATES,
  type AnchorKind,
} from "../types";
import { formatTotalTime } from "../lib/format";


interface RightRailProps {
  onPlaylistsChanged: () => void;
  /** Open Sync / Prepare dialog from App. */
  onOpenSync?: () => void;
  onOpenSettings?: () => void;
}

/// Up Next で解決・描画する曲数の上限。キュー全体 (数千曲) を毎回 IPC で
/// 解決・描画しないよう先頭だけを扱い、残りは「+N more」として件数だけ出す (#213)。
const UP_NEXT_LIMIT = 100;

/// 表示中の Up Next の自己修復用フォールバック間隔。通常はイベント駆動
/// (queue-changed / playback-advanced) で即時更新されるので、取りこぼし対策のみ。
const UP_NEXT_FALLBACK_POLL_MS = 10_000;

/// Up Next の 1 行。order(再生順) 上の絶対位置を併せ持つ。
interface QueueItem {
  track: Track;
  orderIndex: number;
}

/// Similar → Crate / 一覧 → Crate のドラッグで使う MIME (値はカンマ区切りの trackId 列)。
const SIMILAR_DRAG_MIME = TRACK_IDS_MIME;

function applyRailWidthCss(width: number) {
  const app = document.querySelector(".app") as HTMLElement | null;
  if (app) app.style.setProperty("--rail-w", `${width}px`);
}


function fmtTotal(tracks: Track[]): string {
  return formatTotalTime(tracks.reduce((s, t) => s + (t.totalTimeMs ?? 0), 0));
}

function crateTotalMin(tracks: Track[]): number {
  const ms = tracks.reduce((s, t) => s + (t.totalTimeMs ?? 0), 0);
  return ms / 60_000;
}

/** crate 順に沿って各行のセクション情報を付与する。 */
function buildRowSections(
  crate: Track[],
  sections: CrateSection[],
): Array<{ section: CrateSection | null; isStart: boolean; colorIdx: number }> {
  const starts = new Map(sections.map((s) => [s.startTrackId, s]));
  const order: CrateSection[] = [];
  for (const t of crate) {
    const s = starts.get(t.trackId);
    if (s) order.push(s);
  }
  const colorById = new Map(order.map((s, i) => [s.id, i % 5]));
  let cur: CrateSection | null = null;
  return crate.map((t) => {
    const s = starts.get(t.trackId) ?? null;
    if (s) cur = s;
    return {
      section: cur,
      isStart: s != null,
      colorIdx: cur ? (colorById.get(cur.id) ?? 0) : -1,
    };
  });
}

function nextAnchor(cur: AnchorKind | null): AnchorKind | null {
  const idx = ANCHOR_CYCLE.indexOf(cur);
  const i = idx < 0 ? 0 : idx;
  return ANCHOR_CYCLE[(i + 1) % ANCHOR_CYCLE.length] ?? null;
}

/** 右ペインのタブ名 (ツールチップ用)。タブのボタン表記と合わせる。 */
const RAIL_TAB_LABEL: Record<string, string> = {
  now: "再生中",
  next: "次に再生",
  crate: "Crate",
  similar: "似た曲",
};

export function RightRail({
  onPlaylistsChanged,
  onOpenSync,
  onOpenSettings,
}: RightRailProps) {
  const {
    castStatus,
    tracks,
    crate,
    railTab,
    setRailTab,
    addToCrate,
    addTracksToCrate,
    removeFromCrate,
    reorderCrate,
    setCrateOrder,
    clearCrate,
    shuffle,
    repeat,
    similarBaseTrackId,
    setSimilarBase,
    analysisByTrack,
    pushToast,
    rightRailWidth,
    setRightRailWidth,
    railSplit,
    setRailSplit,
    similarFilters,
    setSimilarFilters,
    selectedTrackIds,
    setMeta,
    setSetMeta,
    crateAnchors,
    setTrackAnchor,
    crateSections,
    addSection,
    removeSection,
    // Set Workspace (#121) の Set tools (Arc / Lint) 開閉。次回起動でも保持する (#160)。
    setToolsOpen,
    setSetToolsOpen,
    keyNotation,
  } = useStore(
    useShallow((s) => ({
      castStatus: s.castStatus,
      tracks: s.tracks,
      crate: s.crate,
      railTab: s.railTab,
      setRailTab: s.setRailTab,
      addToCrate: s.addToCrate,
      addTracksToCrate: s.addTracksToCrate,
      removeFromCrate: s.removeFromCrate,
      reorderCrate: s.reorderCrate,
      setCrateOrder: s.setCrateOrder,
      clearCrate: s.clearCrate,
      shuffle: s.shuffle,
      repeat: s.repeat,
      similarBaseTrackId: s.similarBaseTrackId,
      setSimilarBase: s.setSimilarBase,
      analysisByTrack: s.analysisByTrack,
      pushToast: s.pushToast,
      rightRailWidth: s.rightRailWidth,
      setRightRailWidth: s.setRightRailWidth,
      railSplit: s.railSplit,
      setRailSplit: s.setRailSplit,
      similarFilters: s.similarFilters,
      setSimilarFilters: s.setSimilarFilters,
      selectedTrackIds: s.selectedTrackIds,
      setMeta: s.setMeta,
      setSetMeta: s.setSetMeta,
      crateAnchors: s.crateAnchors,
      setTrackAnchor: s.setTrackAnchor,
      crateSections: s.crateSections,
      addSection: s.addSection,
      removeSection: s.removeSection,
      setToolsOpen: s.setToolsOpen,
      setSetToolsOpen: s.setSetToolsOpen,
      keyNotation: s.keyNotation,
    })),
  );
  const currentTrackId = useStore((s) => s.playback.currentTrackId);

  const [queueTracks, setQueueTracks] = useState<QueueItem[]>([]);
  /** UP_NEXT_LIMIT を超えて表示していない後続曲の数。 */
  const [queueMore, setQueueMore] = useState(0);
  const dragIdx = useRef<number | null>(null);
  const [overIdx, setOverIdx] = useState<number | null>(null);
  const [crateExternalOver, setCrateExternalOver] = useState(false);
  const [prevRailTab, setPrevRailTab] = useState<RailTab | null>(null);
  // Similar → Crate DnD 用。dragover では custom MIME が読めないブラウザ向けに ref も併用。
  const similarDragTrackId = useRef<number | null>(null);

  // Save as Playlist のインライン入力用
  const [saveNameInput, setSaveNameInput] = useState<string | null>(null);
  const saveInputRef = useRef<HTMLInputElement | null>(null);

  // Gig Readiness (#122)
  const [gigDialogOpen, setGigDialogOpen] = useState(false);

  const [dismissedLints, setDismissedLints] = useState<Set<string>>(
    () => new Set(),
  );
  const [sectionMenuTrackId, setSectionMenuTrackId] = useState<number | null>(
    null,
  );

  // Up Next のドラッグ並び替え用。Crate と違いバックエンドが正なので、
  // ドラッグ中はローカルの並びだけ動かし、drop 確定時に moveQueueItem を 1 回だけ呼ぶ。
  //
  // orderIndex は再生順(order)上の絶対位置で、move_order(from, to) は
  // order.remove(from); order.insert(to, v) という絶対インデックスの配列ムーブ。
  // Up Next 配列の k 番目は orderIndex = startAt + k(取得時点のバックエンド並び)。
  // よって from = ドラッグ対象の「元の orderIndex」、
  //       to   = startAt + ドロップ後の配列インデックス、で一意に決まる。
  const qDragIdx = useRef<number | null>(null); // ドラッグ対象の現在の配列インデックス
  const qFromOrder = useRef<number | null>(null); // ドラッグ対象の元 orderIndex(固定)
  const qStartAt = useRef<number>(0); // 取得時点の先頭 orderIndex(= startAt)
  const [qOverIdx, setQOverIdx] = useState<number | null>(null);
  // ポーリングによる再取得がドラッグ中のローカル並びを上書きしないよう抑止する。
  const draggingQueue = useRef(false);

  // リサイズハンドル
  // ドラッグ中は store / localStorage を触らず ref + CSS 変数だけ更新し、
  // pointerup で setRightRailWidth を 1 回呼んで確定する (毎 move の全体 re-render 回避)。
  const resizing = useRef(false);
  const resizeStartX = useRef(0);
  const resizeStartW = useRef(RIGHT_RAIL_WIDTH_DEFAULT);
  const resizeCurrentW = useRef(RIGHT_RAIL_WIDTH_DEFAULT);

  // Similar タブ: 基準は similarBaseTrackId、無ければ再生中の曲。
  const [similar, setSimilar] = useState<SimilarHit[]>([]);
  // Dig フィルタは store の永続化設定 (#151)。セッションをまたいで保持される。
  const {
    harmonic,
    bpmTol,
    energyClose,
    excludeInCrate,
    excludeSameArtist,
    ratingMinOn,
  } = similarFilters;
  const [simLoading, setSimLoading] = useState(false);
  // Digging history（セッション内）。意図的に base を変えたときだけ push。
  const [similarBackStack, setSimilarBackStack] = useState<number[]>([]);
  const [similarForwardStack, setSimilarForwardStack] = useState<number[]>([]);
  // Dig 候補はライブラリ全体から来る一方 tracks は現在ビューの部分集合のため、
  // 基準曲・パンくず用に Track をセッション内キャッシュする。
  const [similarTrackCache, setSimilarTrackCache] = useState<Map<number, Track>>(
    () => new Map(),
  );
  // digSetBase / Back / Forward / Jump / Clear など内部操作では true。
  // 外部の setSimilarBase（コンテキストメニュー等）と履歴を二重適用しない。
  const historyDrivenRef = useRef(false);
  // 直前の similarBaseTrackId（Strict Mode 二重 effect でも外部差分だけ処理するため）。
  const prevSimilarPinRef = useRef<number | null | undefined>(undefined);
  // ピン解除時も含めた実効 base（pin ?? now playing）の直前値。
  // 外部 Find Similar が履歴に正しい prev を積むために使う。
  const lastEffectiveBaseRef = useRef<number | null>(null);

  const rememberSimilarTracks = useCallback((list: Track[]) => {
    if (list.length === 0) return;
    setSimilarTrackCache((prev) => {
      let changed = false;
      const next = new Map(prev);
      for (const t of list) {
        if (next.get(t.trackId) !== t) {
          next.set(t.trackId, t);
          changed = true;
        }
      }
      return changed ? next : prev;
    });
  }, []);

  const similarBaseId = similarBaseTrackId ?? currentTrackId;
  const similarBase =
    similarBaseId != null
      ? (similarTrackCache.get(similarBaseId) ??
        tracks.find((t) => t.trackId === similarBaseId) ??
        null)
      : null;
  const baseAnalyzed = similarBaseId != null && analysisByTrack.has(similarBaseId);
  const baseAnalysis = similarBaseId != null
    ? analysisByTrack.get(similarBaseId) ?? null
    : null;
  // Similar 基準曲の実効キー (手動上書き ?? ファイルのキー ?? 解析値, #172)。
  const baseKey = effectiveKeyCamelot(similarBase, baseAnalysis);
  const showRichMeta = rightRailWidth >= 420;

  // 分割表示: Crate/Similar タブ時に railSplit が ON なら両方を同時表示。
  // splitAvailable = いま Split が効くタブか（Split ボタンの活性表示に使う #151）。
  const splitAvailable = railTab === "crate" || railTab === "similar";
  const workbenchSplit = railSplit && splitAvailable;
  const showCrate = railTab === "crate" || workbenchSplit;
  const showSimilar = railTab === "similar" || workbenchSplit;
  const showNow = railTab === "now" && !workbenchSplit;
  const showNext = railTab === "next" && !workbenchSplit;

  // 再生中の曲 (表示中の一覧に無ければ ID で取り直す)。
  const now = useCurrentTrack();
  const nowBpm = now ? effectiveBpm(now, analysisByTrack.get(now.trackId)) : null;

  const switchRailTab = useCallback(
    (tab: RailTab) => {
      setPrevRailTab(railTab);
      setRailTab(tab);
    },
    [railTab, setRailTab],
  );

  const goPrevRailTab = useCallback(() => {
    if (prevRailTab) {
      setRailTab(prevRailTab);
      setPrevRailTab(railTab);
    }
  }, [prevRailTab, railTab, setRailTab]);

  // Up Next: バックエンドのキューを解決する。曲名は一覧 (tracks) に依存せず
  // getTracksByIds で取り直すため、別ビュー/別ページの曲もタイトル表示できる。
  // 解決するのは先頭 UP_NEXT_LIMIT 曲だけ (残りは件数のみ)。
  const aliveRef = useRef(false);
  const fetchQueueOnce = useCallback(async () => {
    try {
      const q = await playbackApi.getQueue();
      const startAt = q.currentIndex != null ? q.currentIndex + 1 : 0;
      const allUpcoming = q.trackIds.slice(startAt);
      const upcomingIds = allUpcoming.slice(0, UP_NEXT_LIMIT);
      // 入力順を保って解決(欠損 ID はスキップされる)。
      const resolved =
        upcomingIds.length > 0
          ? await libraryApi.getTracksByIds(upcomingIds)
          : [];
      if (!aliveRef.current || draggingQueue.current) return;
      const byId = new Map(resolved.map((t) => [t.trackId, t]));
      // order(再生順) 上の絶対位置を保持。Up Next からの頭出し/削除/並び替えに使う。
      const upcoming = upcomingIds
        .map((id, idx) => {
          const track = byId.get(id);
          return track ? { track, orderIndex: startAt + idx } : null;
        })
        .filter((x): x is QueueItem => !!x);
      setQueueTracks(upcoming);
      setQueueMore(allUpcoming.length - upcomingIds.length);
    } catch {
      if (aliveRef.current) {
        setQueueTracks([]);
        setQueueMore(0);
      }
    }
  }, []);

  // 取得の多重発火 (queue-changed + playback-advanced + 曲変化が同時に来る等) をまとめる:
  // 取得中に要求が来たら「もう 1 回」だけ予約し、終わったら最新状態で取り直す。
  const queueLoadingRef = useRef(false);
  const queueReloadPendingRef = useRef(false);
  const loadQueue = useCallback(async () => {
    // ドラッグ中はローカルの並びを正とし、取得結果で上書きしない。
    if (draggingQueue.current) return;
    if (queueLoadingRef.current) {
      queueReloadPendingRef.current = true;
      return;
    }
    queueLoadingRef.current = true;
    try {
      do {
        queueReloadPendingRef.current = false;
        await fetchQueueOnce();
      } while (
        queueReloadPendingRef.current &&
        aliveRef.current &&
        !draggingQueue.current
      );
    } finally {
      queueLoadingRef.current = false;
    }
  }, [fetchQueueOnce]);

  // Up Next タブを開いているときだけ取得・購読する。
  // 1 秒ポーリングはやめ、キュー変更系コマンド/リモート API が emit する queue-changed と
  // 曲の自動遷移 (playback-advanced) で取り直す (#213)。
  useEffect(() => {
    if (!showNext) return;
    aliveRef.current = true;
    loadQueue();
    // 取りこぼし (イベントを出さない経路) の自己修復用に、表示中だけ低頻度で取り直す。
    const iv = setInterval(loadQueue, UP_NEXT_FALLBACK_POLL_MS);
    let cancelled = false;
    const unlisteners: Array<() => void> = [];
    const keep = (u: () => void) => {
      if (cancelled) u();
      else unlisteners.push(u);
    };
    (async () => {
      keep(await playbackApi.onPlaybackAdvanced(() => loadQueue()));
    })();
    (async () => {
      keep(await playbackApi.onQueueChanged(() => loadQueue()));
    })();
    return () => {
      cancelled = true;
      aliveRef.current = false;
      clearInterval(iv);
      for (const u of unlisteners) u();
    };
  }, [showNext, loadQueue]);

  // 再生曲 / shuffle / repeat の変化 (フロント状態経由で気づくもの) でも取り直す。
  useEffect(() => {
    if (!showNext) return;
    loadQueue();
  }, [showNext, currentTrackId, shuffle, repeat, loadQueue]);

  // Similar: 基準曲が解析済みなら似た曲を取得（サーバー側: BPM / Key / Energy フィルタ）。
  useEffect(() => {
    if (!showSimilar) return;
    if (similarBaseId == null || !baseAnalyzed) {
      setSimilar([]);
      return;
    }
    let alive = true;
    setSimLoading(true);
    (async () => {
      try {
        const hits = await analysisApi.getSimilar(similarBaseId, {
          limit: 40,
          bpmTol: bpmTol ?? undefined,
          keyCompatible: harmonic || undefined,
          energyTol: energyClose ? 0.15 : undefined,
        });
        if (alive) setSimilar(hits);
      } catch {
        if (alive) setSimilar([]);
      } finally {
        if (alive) setSimLoading(false);
      }
    })();
    return () => {
      alive = false;
    };
  }, [
    showSimilar,
    similarBaseId,
    harmonic,
    bpmTol,
    energyClose,
    baseAnalyzed,
    analysisByTrack,
  ]);

  // Similar ヒットの Track をキャッシュ（dig 先が現在の tracks ビュー外でも名前解決できる）。
  useEffect(() => {
    if (similar.length === 0) return;
    rememberSimilarTracks(similar.map((h) => h.track));
  }, [similar, rememberSimilarTracks]);

  // 解決できた基準曲もキャッシュ（離脱後のパンくず用）。
  useEffect(() => {
    if (similarBase) rememberSimilarTracks([similarBase]);
  }, [similarBase, rememberSimilarTracks]);

  // cache / 現在ビューに無い base・履歴 ID を library から解決。
  useEffect(() => {
    const needed: number[] = [];
    const consider = (id: number | null | undefined) => {
      if (id == null) return;
      if (similarTrackCache.has(id)) return;
      if (tracks.some((t) => t.trackId === id)) return;
      if (!needed.includes(id)) needed.push(id);
    };
    consider(similarBaseId);
    for (const id of similarBackStack) consider(id);
    for (const id of similarForwardStack) consider(id);
    if (needed.length === 0) return;
    let alive = true;
    (async () => {
      try {
        const resolved = await libraryApi.getTracksByIds(needed);
        if (alive && resolved.length > 0) rememberSimilarTracks(resolved);
      } catch {
        /* ignore */
      }
    })();
    return () => {
      alive = false;
    };
    // similarTrackCache は読み取りのみ（取得後の再走で重複 IPC を避ける）。
    // eslint-disable-next-line react-hooks/exhaustive-deps -- cache membership checked intentionally without dep
  }, [
    similarBaseId,
    similarBackStack,
    similarForwardStack,
    tracks,
    rememberSimilarTracks,
  ]);

  // 外部 setSimilarBase（Find Similar / Clear / ショートカット）を履歴に取り込む。
  // 内部 dig 系は historyDrivenRef でスキップ。prev 比較で Strict Mode の二重実行にも耐える。
  useEffect(() => {
    if (prevSimilarPinRef.current === undefined) {
      prevSimilarPinRef.current = similarBaseTrackId;
      return;
    }
    if (historyDrivenRef.current) {
      historyDrivenRef.current = false;
      prevSimilarPinRef.current = similarBaseTrackId;
      return;
    }
    if (prevSimilarPinRef.current === similarBaseTrackId) {
      return;
    }
    if (similarBaseTrackId == null) {
      // Clear（またはピン無し）: 履歴を捨てる。
      setSimilarBackStack([]);
      setSimilarForwardStack([]);
    } else {
      const prevEffective = lastEffectiveBaseRef.current;
      if (prevEffective != null && prevEffective !== similarBaseTrackId) {
        setSimilarBackStack((h) => [...h, prevEffective]);
        setSimilarForwardStack([]);
      }
      lastEffectiveBaseRef.current = similarBaseTrackId;
    }
    prevSimilarPinRef.current = similarBaseTrackId;
  }, [similarBaseTrackId]);

  // ピン無しのときは実効 base（再生中）を追従し、外部 Find Similar が正しい prev を積めるようにする。
  useEffect(() => {
    if (similarBaseTrackId == null) {
      lastEffectiveBaseRef.current = currentTrackId;
    }
  }, [similarBaseTrackId, currentTrackId]);

  // クライアント側フィルタ（crate / 同一アーティスト / レーティング）。
  const { filteredSimilar, clientFilterNote } = useMemo(() => {
    const crateIds = new Set(crate.map((c) => c.trackId));
    const baseArtist = (similarBase?.artist || "").trim().toLowerCase();
    let droppedCrate = 0;
    let droppedArtist = 0;
    let droppedRating = 0;
    const filtered = similar.filter((h) => {
      if (excludeInCrate && crateIds.has(h.track.trackId)) {
        droppedCrate++;
        return false;
      }
      if (
        excludeSameArtist &&
        baseArtist &&
        (h.track.artist || "").trim().toLowerCase() === baseArtist
      ) {
        droppedArtist++;
        return false;
      }
      if (ratingMinOn && (h.track.rating ?? 0) < 60) {
        droppedRating++;
        return false;
      }
      return true;
    });
    let note: string | null = null;
    if (similar.length > 0 && filtered.length === 0) {
      const parts: string[] = [];
      if (droppedCrate > 0) parts.push(`クレート内 ${droppedCrate}`);
      if (droppedArtist > 0) parts.push(`同一アーティスト ${droppedArtist}`);
      if (droppedRating > 0) parts.push(`★3未満 ${droppedRating}`);
      note =
        parts.length > 0
          ? `フィルタで全件除外（${parts.join(" · ")}）。条件を緩めてください。`
          : "フィルタで全件除外されました。";
    }
    return { filteredSimilar: filtered, clientFilterNote: note };
  }, [
    similar,
    crate,
    excludeInCrate,
    excludeSameArtist,
    ratingMinOn,
    similarBase?.artist,
  ]);

  // ── リサイズ ──
  const onResizePointerDown = useCallback(
    (e: React.PointerEvent) => {
      e.preventDefault();
      resizing.current = true;
      resizeStartX.current = e.clientX;
      resizeStartW.current = rightRailWidth;
      resizeCurrentW.current = rightRailWidth;
      (e.target as HTMLElement).setPointerCapture?.(e.pointerId);
    },
    [rightRailWidth],
  );

  const onResizePointerMove = useCallback((e: React.PointerEvent) => {
    if (!resizing.current) return;
    // 左端ハンドル: マウスを左へ動かすと幅が増える
    // ウィンドウ幅も考慮してクランプする（センターペインが潰れないよう #146）。
    const next = clampRailWidthToViewport(
      resizeStartW.current + (resizeStartX.current - e.clientX),
    );
    resizeCurrentW.current = next;
    applyRailWidthCss(next);
  }, []);

  const onResizePointerUp = useCallback(
    (e: React.PointerEvent) => {
      if (!resizing.current) return;
      resizing.current = false;
      // ドラッグ確定時のみ store / localStorage に書き込む
      setRightRailWidth(resizeCurrentW.current);
      try {
        (e.target as HTMLElement).releasePointerCapture?.(e.pointerId);
      } catch {
        /* ignore */
      }
    },
    [setRightRailWidth],
  );

  const onResizeDoubleClick = useCallback(() => {
    const clamped = clampRailWidthToViewport(RIGHT_RAIL_WIDTH_DEFAULT);
    setRightRailWidth(clamped);
    applyRailWidthCss(clamped);
  }, [setRightRailWidth]);

  const isSimilarExternalDrag = (dt: DataTransfer) =>
    similarDragTrackId.current != null ||
    Array.from(dt.types as ArrayLike<string>).includes(SIMILAR_DRAG_MIME);

  const onDragStart = (i: number, e: React.DragEvent) => {
    dragIdx.current = i;
    similarDragTrackId.current = null;
    // Crate 並び替えと Similar からの外部 DnD を区別
    e.dataTransfer.setData("application/x-crateforge-crate-reorder", String(i));
    e.dataTransfer.effectAllowed = "move";
  };
  const onDragOver = (e: React.DragEvent, i: number) => {
    e.preventDefault();
    // 外部 (Similar) ドロップ中は並び替えしない
    if (isSimilarExternalDrag(e.dataTransfer)) return;
    const from = dragIdx.current;
    if (from === null || from === i) return;
    setOverIdx(i);
    reorderCrate(from, i);
    dragIdx.current = i;
  };
  const onDragEnd = () => {
    dragIdx.current = null;
    setOverIdx(null);
  };

  // Similar → Crate のドロップ
  const onCrateListDragOver = useCallback((e: React.DragEvent) => {
    if (
      similarDragTrackId.current != null ||
      Array.from(e.dataTransfer.types as ArrayLike<string>).includes(SIMILAR_DRAG_MIME)
    ) {
      e.preventDefault();
      e.dataTransfer.dropEffect = "copy";
      setCrateExternalOver(true);
    }
  }, []);

  const onCrateListDragLeave = useCallback((e: React.DragEvent) => {
    // 子要素への移動ではクリアしない
    if (e.currentTarget.contains(e.relatedTarget as Node)) return;
    setCrateExternalOver(false);
  }, []);

  const onCrateListDrop = useCallback(
    async (e: React.DragEvent) => {
      setCrateExternalOver(false);
      // 一覧からの複数選択ドロップもあるので、カンマ区切りの ID 列として読む。
      const raw =
        e.dataTransfer.getData(SIMILAR_DRAG_MIME) ||
        (similarDragTrackId.current != null
          ? String(similarDragTrackId.current)
          : "");
      similarDragTrackId.current = null;
      if (!raw) return;
      e.preventDefault();
      const inCrate = new Set(crate.map((c) => c.trackId));
      const trackIds = parseTrackIds(raw).filter((id) => !inCrate.has(id));
      if (trackIds.length === 0) return;
      // まず similar ヒットや tracks から解決、足りない分だけ API で引く。
      const resolvedById = new Map<number, Track>();
      for (const id of trackIds) {
        const hit =
          similar.find((h) => h.track.trackId === id)?.track ??
          tracks.find((t) => t.trackId === id);
        if (hit) resolvedById.set(id, hit);
      }
      const missing = trackIds.filter((id) => !resolvedById.has(id));
      if (missing.length > 0) {
        try {
          for (const t of await libraryApi.getTracksByIds(missing)) {
            resolvedById.set(t.trackId, t);
          }
        } catch {
          /* 解決できなかった曲は黙って諦める */
        }
      }
      const found = trackIds
        .map((id) => resolvedById.get(id))
        .filter((t): t is Track => !!t);
      if (found.length > 0) addTracksToCrate(found);
    },
    [crate, similar, tracks, addTracksToCrate],
  );

  // Save as Playlist ボタン → インライン入力を表示
  const handleSaveAsPlaylistOpen = useCallback(() => {
    if (crate.length === 0) return;
    setSaveNameInput(setMeta.title.trim() || "");
    // 次のフレームで input にフォーカス
    setTimeout(() => saveInputRef.current?.focus(), 0);
  }, [crate, setMeta.title]);

  // インライン入力で Enter 確定 or 明示的呼び出し
  const handleSaveAsPlaylistCommit = useCallback(async (name: string) => {
    if (!name.trim()) return;
    setSaveNameInput(null);
    try {
      // 作成と曲の追加は操作履歴で 1 件にまとめる (#126)。
      const group = newActivityGroup();
      const pl = await playlistsApi.createPlaylist(name.trim(), null, false, group);
      await playlistsApi.addTracksToPlaylist(
        pl.playlistId,
        crate.map((t) => t.trackId),
        group,
      );
      clearCrate();
      // 成功は操作履歴の記録のトーストで知らせる (戻せないときも要約を出す。#126)。
      onPlaylistsChanged();
    } catch (err) {
      pushToast("error", `プレイリストの保存に失敗しました: ${err}`);
    }
  }, [crate, clearCrate, onPlaylistsChanged, pushToast]);

  const handlePlayCrate = useCallback(async () => {
    if (crate.length === 0) return;
    const ids = crate.map((t) => t.trackId);
    await audition.ensureNormalPlay();
    await playbackApi.setQueue(ids, 0);
    await playbackApi.playTrack(ids[0]);
  }, [crate]);

  // 貪欲最近傍で crate を滑らかな並びへ (解析済みの曲が対象)。
  // Anchor / Section がある場合は範囲ごとに constrained smooth。
  const handleSmoothOrder = useCallback(async () => {
    try {
      // 手順はコマンドパレットの「Crate を整列」と共通 (lib/setSmooth.ts)。
      const result = await smoothCrateOrder(
        {
          trackIds: crate.map((t) => t.trackId),
          anchors: crateAnchors,
          sections: crateSections,
          isAnalyzed: (id) => analysisByTrack.has(id),
        },
        (sub) => analysisApi.buildSmoothOrder(sub),
      );
      if (!result) return;
      setCrateOrder(result.ids);
      pushToast("success", result.message);
    } catch (err) {
      console.error("Failed to build smooth order:", err);
      pushToast("error", `スムーズ並び替えに失敗しました: ${err}`);
    }
  }, [
    crate,
    crateAnchors,
    crateSections,
    setCrateOrder,
    analysisByTrack,
    pushToast,
  ]);

  const rowSections = useMemo(
    () => buildRowSections(crate, crateSections),
    [crate, crateSections],
  );

  const lintItems = useMemo(() => {
    if (!setToolsOpen || crate.length === 0) return [];
    return lintSet(crate, analysisByTrack, setMeta, crateAnchors, keyNotation).filter(
      (item) => !dismissedLints.has(item.key),
    );
  }, [
    setToolsOpen,
    crate,
    analysisByTrack,
    keyNotation,
    setMeta,
    crateAnchors,
    dismissedLints,
  ]);

  const playingCrateIndex = useMemo(() => {
    if (currentTrackId == null) return null;
    const i = crate.findIndex((t) => t.trackId === currentTrackId);
    return i >= 0 ? i : null;
  }, [crate, currentTrackId]);

  const actualMin = useMemo(() => crateTotalMin(crate), [crate]);
  const targetMin = setMeta.targetDurationMin;
  const durationDeltaLabel = useMemo(() => {
    if (targetMin == null || targetMin <= 0 || crate.length === 0) return null;
    const d = actualMin - targetMin;
    const sign = d > 0 ? "+" : d < 0 ? "−" : "±";
    return `${sign}${Math.abs(d).toFixed(1)}分`;
  }, [actualMin, targetMin, crate.length]);

  // Crate の曲をダブルクリック: Crate 全体をキューにして、その曲から再生。
  const playFromCrate = useCallback(
    async (track: Track) => {
      if (!track.fileExists) return;
      const ids = crate.map((t) => t.trackId);
      const startIndex = ids.indexOf(track.trackId);
      await audition.ensureNormalPlay();
      await playbackApi.setQueue(ids, Math.max(0, startIndex));
      await playbackApi.playTrack(track.trackId);
    },
    [crate],
  );

  // キャスト中は Preview を使えない (押すと理由をトーストで出す)。
  const previewBlocked = isCasting(castStatus);
  const previewTitle = previewBlocked
    ? audition.CAST_PREVIEW_BLOCKED_MESSAGE
    : "試聴 (再生回数を増やさない)";

  // 単曲プレビュー (playCount / recent を汚さない)。
  const previewTrack = useCallback(async (track: Track) => {
    if (!track.fileExists) return;
    try {
      await audition.startPreview(track);
    } catch (err) {
      console.error("Preview failed:", err);
    }
  }, []);

  // Up Next の曲をダブルクリック: 再生順(order)を保ったまま、その位置へ頭出し。
  const playFromQueue = useCallback(async (orderIndex: number, track: Track) => {
    if (!track.fileExists) return;
    await audition.ensureNormalPlay();
    await playbackApi.playQueueAt(orderIndex);
  }, []);

  // Up Next の行を削除: 再生順(order)上の絶対位置で取り除き、成功したら取り直す。
  const removeFromQueue = useCallback(
    async (orderIndex: number) => {
      try {
        await playbackApi.removeQueueAt(orderIndex);
      } catch (err) {
        console.error("Failed to remove from queue:", err);
      }
      await loadQueue();
    },
    [loadQueue],
  );

  // ── Up Next のドラッグ並び替え ──
  // ドラッグ中はローカルの並び(queueTracks)だけを動かし、drop 確定時に
  // moveQueueItem(fromOrder, toOrder) を 1 回だけ呼ぶ(dragover ごとには呼ばない)。
  const onQueueDragStart = useCallback(
    (i: number) => {
      qDragIdx.current = i;
      qFromOrder.current = queueTracks[i]?.orderIndex ?? null;
      // 取得時点では orderIndex が startAt から連番なので、先頭の orderIndex が startAt。
      qStartAt.current = queueTracks[0]?.orderIndex ?? 0;
      draggingQueue.current = true;
    },
    [queueTracks],
  );

  const onQueueDragOver = useCallback((e: React.DragEvent, i: number) => {
    e.preventDefault();
    const from = qDragIdx.current;
    if (from === null || from === i) return;
    // ローカルの並びだけ動かす(invoke はしない)。
    setQueueTracks((prev) => {
      const next = [...prev];
      const [m] = next.splice(from, 1);
      next.splice(i, 0, m);
      return next;
    });
    qDragIdx.current = i;
    setQOverIdx(i);
  }, []);

  const onQueueDragEnd = useCallback(async () => {
    const finalIdx = qDragIdx.current;
    const fromOrder = qFromOrder.current;
    const startAt = qStartAt.current;
    qDragIdx.current = null;
    qFromOrder.current = null;
    setQOverIdx(null);
    draggingQueue.current = false;
    if (finalIdx === null || fromOrder === null) {
      await loadQueue();
      return;
    }
    // ドロップ後の配列位置 finalIdx に対応する絶対 orderIndex が移動先。
    const toOrder = startAt + finalIdx;
    if (toOrder !== fromOrder) {
      try {
        const ok = await playbackApi.moveQueueItem(fromOrder, toOrder);
        if (!ok) console.warn("moveQueueItem rejected", fromOrder, toOrder);
      } catch (err) {
        console.error("Failed to move queue item:", err);
      }
    }
    // 成功・失敗どちらでもバックエンドの正の並びへ整合させる(false 時の取り直し含む)。
    await loadQueue();
  }, [loadQueue]);

  // Similar の曲をダブルクリック: プレビュー再生 (stats を汚さない)。
  // 通常再生が必要な場合は Enter やリスト側の再生を使う。
  const playSingle = useCallback(async (track: Track) => {
    if (!track.fileExists) return;
    try {
      await audition.startPreview(track);
    } catch (err) {
      console.error("Preview failed:", err);
    }
  }, []);

  /** 意図的な dig / 基準変更: 前の base を履歴に積み、forward を捨てる。 */
  const digSetBase = useCallback(
    (trackId: number, track?: Track) => {
      if (track) rememberSimilarTracks([track]);
      const prev = similarBaseId;
      if (prev != null && prev !== trackId) {
        setSimilarBackStack((h) => [...h, prev]);
        setSimilarForwardStack([]);
      }
      // pin が変わらない場合は setState も historyDriven も立てない（effect 未発火で flag が残るのを防ぐ）
      if (similarBaseTrackId !== trackId) {
        historyDrivenRef.current = true;
        setSimilarBase(trackId);
      }
      lastEffectiveBaseRef.current = trackId;
    },
    [similarBaseId, similarBaseTrackId, setSimilarBase, rememberSimilarTracks],
  );

  const digGoBack = useCallback(() => {
    if (similarBackStack.length === 0) return;
    const prev = similarBackStack[similarBackStack.length - 1];
    setSimilarBackStack((h) => h.slice(0, -1));
    if (similarBaseId != null) {
      setSimilarForwardStack((f) => [...f, similarBaseId]);
    }
    if (similarBaseTrackId !== prev) {
      historyDrivenRef.current = true;
      setSimilarBase(prev);
    }
    lastEffectiveBaseRef.current = prev;
  }, [similarBackStack, similarBaseId, similarBaseTrackId, setSimilarBase]);

  const digGoForward = useCallback(() => {
    if (similarForwardStack.length === 0) return;
    const next = similarForwardStack[similarForwardStack.length - 1];
    setSimilarForwardStack((f) => f.slice(0, -1));
    if (similarBaseId != null) {
      setSimilarBackStack((h) => [...h, similarBaseId]);
    }
    if (similarBaseTrackId !== next) {
      historyDrivenRef.current = true;
      setSimilarBase(next);
    }
    lastEffectiveBaseRef.current = next;
  }, [similarForwardStack, similarBaseId, similarBaseTrackId, setSimilarBase]);

  /** パンくずクリック: dig ではなく履歴内ジャンプ（forward を digGoBack 連鎖と整合）。 */
  const digJumpTo = useCallback(
    (stackIndex: number) => {
      if (stackIndex < 0 || stackIndex >= similarBackStack.length) return;
      const target = similarBackStack[stackIndex];
      const after = similarBackStack.slice(stackIndex + 1);
      setSimilarBackStack(similarBackStack.slice(0, stackIndex));
      setSimilarForwardStack([
        ...similarForwardStack,
        ...(similarBaseId != null ? [similarBaseId] : []),
        ...[...after].reverse(),
      ]);
      if (similarBaseTrackId !== target) {
        historyDrivenRef.current = true;
        setSimilarBase(target);
      }
      lastEffectiveBaseRef.current = target;
    },
    [
      similarBackStack,
      similarForwardStack,
      similarBaseId,
      similarBaseTrackId,
      setSimilarBase,
    ],
  );

  const setBaseFromSelection = useCallback(() => {
    const first =
      selectedTrackIds.size > 0 ? Array.from(selectedTrackIds)[0] : null;
    if (first != null) digSetBase(first);
  }, [selectedTrackIds, digSetBase]);

  const setBaseFromNowPlaying = useCallback(() => {
    if (currentTrackId != null) {
      digSetBase(currentTrackId, now ?? undefined);
    }
  }, [currentTrackId, digSetBase, now]);

  const clearSimilarPin = useCallback(() => {
    setSimilarBackStack([]);
    setSimilarForwardStack([]);
    if (similarBaseTrackId != null) {
      historyDrivenRef.current = true;
      setSimilarBase(null);
    }
    lastEffectiveBaseRef.current = currentTrackId;
  }, [setSimilarBase, similarBaseTrackId, currentTrackId]);

  const onSimilarDragStart = useCallback(
    (e: React.DragEvent, trackId: number) => {
      similarDragTrackId.current = trackId;
      e.dataTransfer.setData(SIMILAR_DRAG_MIME, String(trackId));
      e.dataTransfer.effectAllowed = "copy";
    },
    [],
  );

  const onSimilarDragEnd = useCallback(() => {
    similarDragTrackId.current = null;
    setCrateExternalOver(false);
  }, []);

  const crateRowFindSimilar = useCallback(
    (trackId: number) => {
      const track = crate.find((c) => c.trackId === trackId);
      digSetBase(trackId, track);
      if (!railSplit) switchRailTab("similar");
    },
    [digSetBase, railSplit, switchRailTab, crate],
  );

  const crateRowPlayNext = useCallback(async (trackId: number) => {
    try {
      await playbackApi.enqueueTrackNext(trackId);
      pushToast("info", "次に再生へ追加しました");
    } catch (err) {
      pushToast("error", `次に再生に失敗: ${err}`);
    }
  }, [pushToast]);

  // 直近 dig 履歴の短いパンくず（最大 3）。stackIndex は履歴ジャンプ用。
  const digBreadcrumb = useMemo(() => {
    const start = Math.max(0, similarBackStack.length - 3);
    return similarBackStack.slice(start).map((id, i) => {
      const stackIndex = start + i;
      const t =
        similarTrackCache.get(id) ?? tracks.find((x) => x.trackId === id);
      return { id, stackIndex, name: t?.name || `#${id}` };
    });
  }, [similarBackStack, tracks, similarTrackCache]);

  const toggleSplit = useCallback(() => {
    const next = !railSplit;
    setRailSplit(next);
    if (next && railTab !== "crate" && railTab !== "similar") {
      switchRailTab("crate");
    }
  }, [railSplit, setRailSplit, railTab, switchRailTab]);

  const renderCratePanel = (compact: boolean) => (
    <>
      <div className="cb-cratehd">
        <div className="cb-cratehd-main">
          <input
            className="cb-set-title"
            type="text"
            value={setMeta.title}
            placeholder="セット名"
            title="セット名"
            onChange={(e) => setSetMeta({ title: e.target.value })}
          />
          <span className="cb-cmeta">
            <b>{crate.length}</b> 曲
            {crate.length > 0 && (
              <>
                {" · "}
                <b>{fmtTotal(crate)}</b>
              </>
            )}
          </span>
        </div>
        <div className="cb-cratehd-actions">
          {crate.length >= 3 && (
            <button
              className="cb-clear"
              onClick={handleSmoothOrder}
              title={
                hasAnyAnchor(crateAnchors, crate.map((t) => t.trackId)) ||
                hasSectionSplits(crateSections, crate.map((t) => t.trackId))
                  ? "Anchor / Section を保持して滑らかに並び替え"
                  : "解析済みの曲を貪欲最近傍で滑らかな並びに"
              }
            >
              整列
            </button>
          )}
          <button
            className={"cb-clear" + (setToolsOpen ? " on" : "")}
            title="セットツール: 流れ (Arc) / チェック (Lint)"
            onClick={() => setSetToolsOpen(!setToolsOpen)}
          >
            セット
          </button>
          <button
            className="cb-clear"
            title="ギグ前チェック (Gig Readiness)"
            onClick={() => setGigDialogOpen(true)}
          >
            本番前
          </button>
          {crate.length > 0 && (
            <button
              className="cb-clear"
              title="Crate を空にする"
              onClick={() => {
                if (
                  window.confirm(`Crate の ${crate.length} 曲をすべて外しますか？`)
                ) {
                  clearCrate();
                }
              }}
            >
              空にする
            </button>
          )}
        </div>
      </div>
      <div className="cb-set-meta-row">
        <label className="cb-set-target" title="目標尺（分）">
          <span>目標</span>
          <input
            type="number"
            min={0}
            step={1}
            placeholder="分"
            value={setMeta.targetDurationMin ?? ""}
            onChange={(e) => {
              const v = e.target.value;
              if (v === "") {
                setSetMeta({ targetDurationMin: null });
                return;
              }
              const n = Number(v);
              setSetMeta({
                targetDurationMin: Number.isFinite(n) && n >= 0 ? n : null,
              });
            }}
          />
          <span>分</span>
        </label>
        {crate.length > 0 && (
          <span
            className={
              "cb-set-duration-cmp" +
              (targetMin != null &&
              targetMin > 0 &&
              (actualMin / targetMin > 1.1 || actualMin / targetMin < 0.9)
                ? " warn"
                : "")
            }
            title="実際の合計尺"
          >
            実尺 {actualMin.toFixed(1)}分
            {durationDeltaLabel != null && ` (${durationDeltaLabel})`}
          </span>
        )}
      </div>
      {setToolsOpen && crate.length > 0 && (
        <div className="cb-set-tools">
          <SetArc
            crate={crate}
            analysisByTrack={analysisByTrack}
            highlightIndex={playingCrateIndex}
            height={compact ? 48 : 64}
          />
          {lintItems.length > 0 ? (
            <ul className="cb-set-lint">
              {lintItems.slice(0, compact ? 4 : 12).map((item) => (
                <li
                  key={item.key}
                  className={"cb-set-lint-item sev-" + item.severity}
                >
                  <Icon
                    name={item.severity === "warn" ? "warning" : "info"}
                    size={12}
                  />
                  <span className="cb-set-lint-msg">{item.message}</span>
                  <button
                    type="button"
                    className="cb-cx"
                    title="この警告を隠す"
                    onClick={() =>
                      setDismissedLints((prev) => new Set(prev).add(item.key))
                    }
                  >
                    <Icon name="x" size={11} />
                  </button>
                </li>
              ))}
              {lintItems.length > (compact ? 4 : 12) && (
                <li className="cb-set-lint-more">
                  +{lintItems.length - (compact ? 4 : 12)} 件
                </li>
              )}
            </ul>
          ) : (
            <div className="cb-set-lint-empty">Lint: 問題なし</div>
          )}
          <textarea
            className="cb-set-notes"
            rows={compact ? 1 : 2}
            placeholder="セットメモ…"
            value={setMeta.notes}
            onChange={(e) => setSetMeta({ notes: e.target.value })}
          />
        </div>
      )}
      <div
        className={
          "cb-cratelist" +
          (crateExternalOver ? " cb-cratelist-drop" : "") +
          (compact ? " cb-cratelist-compact" : "")
        }
        onDragOver={onCrateListDragOver}
        onDragLeave={onCrateListDragLeave}
        onDrop={onCrateListDrop}
        onClick={() => setSectionMenuTrackId(null)}
      >
        {crate.length === 0 ? (
          <div className="cb-rail-empty">
            曲リストやカバーの「＋」で Crate に追加。一覧や「似た曲」からドラッグでも追加できます。
          </div>
        ) : (
          crate.map((t, i) => {
            const a = analysisByTrack.get(t.trackId);
            const keyCamelot = effectiveKeyCamelot(t, a);
            const rowSec = rowSections[i];
            const anchor = crateAnchors[t.trackId] ?? null;
            const sectionAt = crateSections.find(
              (s) => s.startTrackId === t.trackId,
            );
            return (
              <div
                key={t.trackId}
                className={
                  "cb-cnode" +
                  (overIdx === i ? " dragover" : "") +
                  (currentTrackId === t.trackId ? " playing" : "") +
                  (rowSec?.colorIdx >= 0
                    ? ` cb-cnode-sec cb-cnode-sec-${rowSec.colorIdx}`
                    : "") +
                  (rowSec?.isStart ? " cb-cnode-sec-start" : "")
                }
                draggable
                onDragStart={(e) => onDragStart(i, e)}
                onDragOver={(e) => onDragOver(e, i)}
                onDragEnd={onDragEnd}
                onDoubleClick={() => playFromCrate(t)}
              >
                <span className="cb-cgrip">
                  <Icon name="dragHandle" size={15} />
                </span>
                <div className="cb-cnode-set-btns">
                  <button
                    type="button"
                    className={
                      "cb-anchor-btn" +
                      (anchor ? ` on anchor-${anchor}` : "")
                    }
                    title={
                      anchor
                        ? `Anchor: ${ANCHOR_LABELS[anchor]} (クリックで切替)`
                        : "Anchor を設定 (none→lock→opening→peak→closing)"
                    }
                    onClick={(e) => {
                      e.stopPropagation();
                      setTrackAnchor(t.trackId, nextAnchor(anchor));
                    }}
                  >
                    {anchor ? ANCHOR_SHORT[anchor] : "·"}
                  </button>
                  <div className="cb-sec-wrap">
                    <button
                      type="button"
                      className={"cb-sec-btn" + (sectionAt ? " on" : "")}
                      title={
                        sectionAt
                          ? `Section: ${sectionAt.name} (メニューで変更/解除)`
                          : "セクション開始 (§)"
                      }
                      onClick={(e) => {
                        e.stopPropagation();
                        setSectionMenuTrackId((cur) =>
                          cur === t.trackId ? null : t.trackId,
                        );
                      }}
                    >
                      §
                    </button>
                    {sectionMenuTrackId === t.trackId && (
                      <div
                        className="cb-sec-menu"
                        onClick={(e) => e.stopPropagation()}
                      >
                        {SECTION_TEMPLATES.map((name) => (
                          <button
                            key={name}
                            type="button"
                            className="cb-sec-menu-item"
                            onClick={() => {
                              addSection(t.trackId, name);
                              setSectionMenuTrackId(null);
                            }}
                          >
                            {name}
                          </button>
                        ))}
                        <button
                          type="button"
                          className="cb-sec-menu-item"
                          onClick={() => {
                            const name = window.prompt(
                              "セクション名",
                              sectionAt?.name || "Section",
                            );
                            if (name != null && name.trim()) {
                              addSection(t.trackId, name.trim());
                            }
                            setSectionMenuTrackId(null);
                          }}
                        >
                          カスタム…
                        </button>
                        {sectionAt && (
                          <button
                            type="button"
                            className="cb-sec-menu-item danger"
                            onClick={() => {
                              removeSection(sectionAt.id);
                              setSectionMenuTrackId(null);
                            }}
                          >
                            セクション解除
                          </button>
                        )}
                      </div>
                    )}
                  </div>
                </div>
                <Cover
                  seed={t.album}
                  glyph={t.name}
                  path={t.fileExists ? t.locationPath : null}
                  size={compact ? 36 : 42}
                  radius={8}
                />
                <div className="cb-cmetawrap">
                  {rowSec?.isStart && rowSec.section && (
                    <div className="cb-sec-label">{rowSec.section.name}</div>
                  )}
                  <div className="cj">
                    {anchor && (
                      <span
                        className={`cb-anchor-badge anchor-${anchor}`}
                        title={ANCHOR_LABELS[anchor]}
                      >
                        {ANCHOR_SHORT[anchor]}
                      </span>
                    )}
                    {t.name || "(unknown)"}
                  </div>
                  <div className="la">
                    {t.bpm != null && (
                      <b style={{ color: bpmColor(t.bpm) }}>{t.bpm}</b>
                    )}
                    {showRichMeta && keyCamelot && (
                      <KeyChip camelot={keyCamelot} notation={keyNotation} overridden={isKeyOverridden(t, a)} size="sm" />
                    )}
                    {showRichMeta && a?.energy != null && (
                      <span>{Math.round(a.energy * 100)}%</span>
                    )}
                    <span>{t.artist || ""}</span>
                  </div>
                </div>
                <div className="cb-crow-actions">
                  <button
                    className="cb-cx cb-cact"
                    title={previewTitle}
                    aria-disabled={previewBlocked}
                    style={previewBlocked ? { opacity: 0.4 } : undefined}
                    onClick={(e) => {
                      e.stopPropagation();
                      previewTrack(t);
                    }}
                  >
                    <Icon name="waveform" size={13} />
                  </button>
                  <button
                    className="cb-cx cb-cact"
                    title="似た曲を探す"
                    onClick={(e) => {
                      e.stopPropagation();
                      crateRowFindSimilar(t.trackId);
                    }}
                  >
                    <Icon name="sparkle" size={13} />
                  </button>
                  <button
                    className="cb-cx cb-cact"
                    title="次に再生"
                    onClick={(e) => {
                      e.stopPropagation();
                      crateRowPlayNext(t.trackId);
                    }}
                  >
                    <Icon name="queue" size={13} />
                  </button>
                  <button
                    className="cb-cx cb-cact"
                    title="ここから再生"
                    onClick={(e) => {
                      e.stopPropagation();
                      playFromCrate(t);
                    }}
                  >
                    <Icon name="play" size={13} fill="currentColor" stroke={0} />
                  </button>
                  <button
                    className="cb-cx"
                    title="Crate から外す"
                    onClick={(e) => {
                      e.stopPropagation();
                      removeFromCrate(t.trackId);
                    }}
                  >
                    <Icon name="x" size={14} />
                  </button>
                </div>
              </div>
            );
          })
        )}
      </div>
      {!compact && (
        <div className="cb-cratefoot" style={{ flexDirection: "column", gap: 4 }}>
          {saveNameInput !== null ? (
            <div style={{ display: "flex", gap: 4, width: "100%" }}>
              <input
                ref={saveInputRef}
                type="text"
                value={saveNameInput}
                onChange={(e) => setSaveNameInput(e.target.value)}
                placeholder="プレイリスト名を入力…"
                style={{
                  flex: 1,
                  minWidth: 0,
                  fontSize: 12,
                  padding: "4px 8px",
                  borderRadius: 6,
                  border: "1px solid var(--bd-strong)",
                  background: "var(--bg3)",
                  color: "var(--tx)",
                  outline: "none",
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter") handleSaveAsPlaylistCommit(saveNameInput);
                  if (e.key === "Escape") setSaveNameInput(null);
                }}
              />
              <button
                className="cb-big"
                style={{ flexShrink: 0, padding: "4px 10px" }}
                onClick={() => handleSaveAsPlaylistCommit(saveNameInput)}
                disabled={!saveNameInput.trim()}
              >
                <Icon name="check" size={14} />
              </button>
            </div>
          ) : (
            <div style={{ display: "flex", gap: 4, width: "100%" }}>
              <button
                className="cb-big"
                style={{ flex: 1 }}
                onClick={handleSaveAsPlaylistOpen}
                disabled={crate.length === 0}
              >
                <Icon name="check" size={15} /> プレイリストとして保存
              </button>
              <button
                className="cb-ghost"
                title="Crate を再生"
                onClick={handlePlayCrate}
                disabled={crate.length === 0}
                style={{ flexShrink: 0 }}
              >
                <Icon name="play" size={15} fill="currentColor" stroke={0} />
              </button>
            </div>
          )}
        </div>
      )}
      {compact && (
        <div className="cb-cratefoot cb-cratefoot-compact" style={{ flexDirection: "column", gap: 4 }}>
          {saveNameInput !== null ? (
            <div style={{ display: "flex", gap: 4, width: "100%" }}>
              <input
                ref={saveInputRef}
                type="text"
                value={saveNameInput}
                onChange={(e) => setSaveNameInput(e.target.value)}
                placeholder="プレイリスト名…"
                style={{
                  flex: 1,
                  minWidth: 0,
                  fontSize: 12,
                  padding: "4px 8px",
                  borderRadius: 6,
                  border: "1px solid var(--bd-strong)",
                  background: "var(--bg3)",
                  color: "var(--tx)",
                  outline: "none",
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter") handleSaveAsPlaylistCommit(saveNameInput);
                  if (e.key === "Escape") setSaveNameInput(null);
                }}
              />
              <button
                className="cb-big"
                style={{ flexShrink: 0, padding: "4px 10px", height: 28 }}
                onClick={() => handleSaveAsPlaylistCommit(saveNameInput)}
                disabled={!saveNameInput.trim()}
              >
                <Icon name="check" size={14} />
              </button>
            </div>
          ) : (
            <div style={{ display: "flex", gap: 6, alignItems: "center", width: "100%" }}>
              <button
                className="cb-ghost"
                title="Crate を再生"
                onClick={handlePlayCrate}
                disabled={crate.length === 0}
                style={{ width: "auto", padding: "0 10px", height: 32 }}
              >
                <Icon name="play" size={14} fill="currentColor" stroke={0} />
              </button>
              <button
                className="cb-clear"
                onClick={handleSaveAsPlaylistOpen}
                disabled={crate.length === 0}
                title="プレイリストとして保存"
              >
                プレイリストとして保存…
              </button>
            </div>
          )}
        </div>
      )}
    </>
  );

  const renderSimilarPanel = (compact: boolean) => (
    <>
      <div className="cb-cratehd">
        <b>似た曲</b>
        <span className="cb-cmeta">
          {filteredSimilar.length > 0 && (
            <>
              <b>{filteredSimilar.length}</b>
              {similar.length !== filteredSimilar.length && (
                <span className="cb-sim-count-raw">/{similar.length}</span>
              )}
              {" 曲"}
            </>
          )}
        </span>
      </div>

      {/* Dig nav + base track */}
      <div className="cb-sim-base">
        <div className="cb-sim-dig-nav">
          <button
            className="cb-chip-btn cb-sim-nav-btn"
            title="前の基準曲へ戻る"
            disabled={similarBackStack.length === 0}
            onClick={digGoBack}
          >
            <Icon name="chevronR" size={12} style={{ transform: "rotate(180deg)" }} />
            戻る
          </button>
          <button
            className="cb-chip-btn cb-sim-nav-btn"
            title="掘り進めた基準曲へ進む"
            disabled={similarForwardStack.length === 0}
            onClick={digGoForward}
          >
            進む
            <Icon name="chevronR" size={12} />
          </button>
        </div>
        {digBreadcrumb.length > 0 && (
          <div className="cb-sim-breadcrumb" title="直近の基準曲">
            {digBreadcrumb.map((b, i) => (
              <span key={`bc-${b.stackIndex}-${b.id}`} className="cb-sim-bc-item">
                {i > 0 && <span className="cb-sim-bc-sep">›</span>}
                <button
                  type="button"
                  className="cb-sim-bc-link"
                  title={b.name}
                  onClick={() => digJumpTo(b.stackIndex)}
                >
                  {b.name}
                </button>
              </span>
            ))}
            {similarBase && (
              <>
                <span className="cb-sim-bc-sep">›</span>
                <span className="cb-sim-bc-current ell" title={similarBase.name || ""}>
                  {similarBase.name || "(不明)"}
                </span>
              </>
            )}
          </div>
        )}
        {similarBase ? (
          <>
            <Cover
              seed={similarBase.album}
              glyph={similarBase.name}
              path={similarBase.fileExists ? similarBase.locationPath : null}
              size={32}
              radius={6}
            />
            <div className="cb-sim-base-meta">
              <div className="cj ell" title={similarBase.name || ""}>
                {similarBase.name || "(不明)"}
              </div>
              <div className="la ell">
                {similarBaseTrackId != null ? "固定" : "再生中"}
                {similarBase.artist ? ` · ${similarBase.artist}` : ""}
                {baseKey && (
                  <>
                    {" · "}
                    <KeyChip camelot={baseKey} notation={keyNotation} size="sm" />
                  </>
                )}
                {baseAnalysis?.bpm != null
                  ? ` · ${Math.round(baseAnalysis.bpm)} BPM`
                  : ""}
              </div>
            </div>
          </>
        ) : (
          <div className="cb-sim-base-meta" style={{ flex: 1 }}>
            <div className="la">基準曲なし</div>
          </div>
        )}
        <div className="cb-sim-base-actions">
          <button
            className="cb-chip-btn"
            title="選択中の曲を基準に"
            disabled={selectedTrackIds.size === 0}
            onClick={setBaseFromSelection}
          >
            基準 ← 選択
          </button>
          <button
            className="cb-chip-btn"
            title="再生中の曲を基準に"
            disabled={currentTrackId == null}
            onClick={setBaseFromNowPlaying}
          >
            基準 ← 再生中
          </button>
          {similarBaseTrackId != null && (
            <button
              className="cb-chip-btn"
              title="ピンを解除（再生中にフォールバック）"
              onClick={clearSimilarPin}
            >
              解除
            </button>
          )}
        </div>
      </div>

      {/* Dig filters */}
      <div className="cb-sim-filters">
        <button
          className={"cb-tab" + (harmonic ? " on" : "")}
          onClick={() => setSimilarFilters({ harmonic: !harmonic })}
          title="Camelot 互換キーのみに絞る（BPM フィルタとは独立）"
        >
          キー互換
        </button>
        <label
          className="cb-sim-filter-label"
          title="BPM 許容差（基準曲比）。キー互換とは独立して効く"
        >
          BPM
          <select
            className="cb-sim-select"
            value={bpmTol == null ? "off" : String(bpmTol)}
            onChange={(e) => {
              const v = e.target.value;
              setSimilarFilters({
                bpmTol: v === "off" ? null : (Number(v) as BpmTolOpt),
              });
            }}
          >
            <option value="0.04">4%</option>
            <option value="0.08">8%</option>
            <option value="0.12">12%</option>
            <option value="off">指定なし</option>
          </select>
        </label>
        <button
          className={"cb-tab" + (energyClose ? " on" : "")}
          onClick={() => setSimilarFilters({ energyClose: !energyClose })}
          title="エネルギー差 ≤ 0.15 のみ"
        >
          エネルギー近い
        </button>
        <label className="cb-sim-check" title="クレート内の曲を除外">
          <input
            type="checkbox"
            checked={excludeInCrate}
            onChange={(e) => setSimilarFilters({ excludeInCrate: e.target.checked })}
          />
          除外: Crate
        </label>
        <label className="cb-sim-check" title="基準曲と同じアーティストを除外">
          <input
            type="checkbox"
            checked={excludeSameArtist}
            onChange={(e) => setSimilarFilters({ excludeSameArtist: e.target.checked })}
          />
          除外: 同じアーティスト
        </label>
        <label className="cb-sim-check" title="レーティング ★★★ 以上のみ">
          <input
            type="checkbox"
            checked={ratingMinOn}
            onChange={(e) => setSimilarFilters({ ratingMinOn: e.target.checked })}
          />
          ★★★+
        </label>
      </div>

      <div className={"cb-cratelist" + (compact ? " cb-cratelist-compact" : "")}>
        {similarBaseId == null ? (
          <div className="cb-rail-empty">
            曲を再生するか、「基準 ← 選択」で基準曲を選んでください。
          </div>
        ) : !baseAnalyzed ? (
          <div className="cb-rail-empty">
            基準曲が未解析です。右クリック →「解析 (BPM / Key / Energy)」で解析してください。
          </div>
        ) : simLoading ? (
          <div className="cb-rail-empty">探索中…</div>
        ) : similar.length === 0 ? (
          <div className="cb-rail-empty">
            似た曲が見つかりませんでした。
            {harmonic || bpmTol != null || energyClose
              ? " キー互換 / BPM / エネルギー近いの絞り込みを緩めると広がります。"
              : ""}
          </div>
        ) : filteredSimilar.length === 0 ? (
          <div className="cb-rail-empty">
            {clientFilterNote ||
              "除外条件ですべて除外されました。除外条件を外してください。"}
          </div>
        ) : (
          filteredSimilar.map((h) => {
            const t = h.track;
            const a = analysisByTrack.get(t.trackId);
            const aBpm = a?.bpm;
            const hitKey = effectiveKeyCamelot(t, a);
            const inCrate = crate.some((c) => c.trackId === t.trackId);
            const reasons = buildSimilarReasons(
              {
                bpm: baseAnalysis?.bpm,
                keyCamelot: baseKey,
                energy: baseAnalysis?.energy,
              },
              {
                bpm: a?.bpm,
                keyCamelot: hitKey,
                energy: a?.energy,
              },
              h.distance,
              3,
              keyNotation,
            );
            return (
              <div
                key={t.trackId}
                className="cb-cnode"
                draggable
                onDragStart={(e) => onSimilarDragStart(e, t.trackId)}
                onDragEnd={onSimilarDragEnd}
                onDoubleClick={() => playSingle(t)}
                title="ドラッグでクレートへ / ダブルクリックでプレビュー"
              >
                <Cover
                  seed={t.album}
                  glyph={t.name}
                  path={t.fileExists ? t.locationPath : null}
                  size={compact ? 36 : 42}
                  radius={8}
                />
                <div className="cb-cmetawrap">
                  <div className="cj">{t.name || "(unknown)"}</div>
                  <div className="la">
                    {hitKey && (
                      <KeyChip
                        camelot={hitKey}
                        notation={keyNotation}
                        overridden={isKeyOverridden(t, a)}
                        size="sm"
                      />
                    )}
                    {aBpm != null && (
                      <span style={{ color: bpmColor(aBpm) }}>{Math.round(aBpm)}</span>
                    )}
                    {showRichMeta && a?.energy != null && (
                      <span>{Math.round(a.energy * 100)}%</span>
                    )}
                    <span>{t.artist || ""}</span>
                  </div>
                  {reasons.length > 0 && (
                    <div className="cb-sim-reasons">
                      {reasons.map((r) => (
                        <span
                          key={r.key}
                          className={"cb-sim-reason cb-sim-reason-" + r.kind}
                          title={r.label}
                        >
                          {r.label}
                        </span>
                      ))}
                    </div>
                  )}
                </div>
                <div className="cb-crow-actions">
                  <button
                    className="cb-cx cb-cact"
                    title={previewTitle}
                    aria-disabled={previewBlocked}
                    style={previewBlocked ? { opacity: 0.4 } : undefined}
                    onClick={(e) => {
                      e.stopPropagation();
                      previewTrack(t);
                    }}
                  >
                    <Icon name="waveform" size={13} />
                  </button>
                  <button
                    className="cb-cx cb-cact"
                    title="この曲を基準に掘る"
                    onClick={(e) => {
                      e.stopPropagation();
                      digSetBase(t.trackId, t);
                    }}
                  >
                    <Icon name="sparkle" size={13} />
                  </button>
                  <button
                    className="cb-cx cb-cact"
                    title="次に再生"
                    onClick={(e) => {
                      e.stopPropagation();
                      crateRowPlayNext(t.trackId);
                    }}
                  >
                    <Icon name="queue" size={13} />
                  </button>
                  <button
                    className="cb-cx"
                    title={inCrate ? "Crate に追加済み" : "Crate に追加"}
                    disabled={inCrate}
                    onClick={(e) => {
                      e.stopPropagation();
                      addToCrate(t);
                    }}
                  >
                    <Icon name={inCrate ? "check" : "plus"} size={14} />
                  </button>
                </div>
              </div>
            );
          })
        )}
      </div>
      {filteredSimilar.length > 0 && (() => {
        const allInCrate = filteredSimilar.every((h) =>
          crate.some((c) => c.trackId === h.track.trackId)
        );
        return (
          <div className={"cb-cratefoot" + (compact ? " cb-cratefoot-compact" : "")}>
            <button
              className="cb-big"
              onClick={() => addTracksToCrate(filteredSimilar.map((h) => h.track))}
              disabled={allInCrate}
              style={compact ? { height: 32, fontSize: 12 } : undefined}
            >
              <Icon name="layers" size={15} />
              {allInCrate ? " すべて追加済み" : " すべて Crate に追加"}
            </button>
          </div>
        );
      })()}
    </>
  );

  return (
    <>
    <aside className="cb-rail">
      <div
        className="cb-rail-resizer"
        role="separator"
        aria-orientation="vertical"
        aria-label="右ペイン幅を変更"
        title="ドラッグで幅変更 · ダブルクリックでリセット"
        onPointerDown={onResizePointerDown}
        onPointerMove={onResizePointerMove}
        onPointerUp={onResizePointerUp}
        onPointerCancel={onResizePointerUp}
        onDoubleClick={onResizeDoubleClick}
      />

      {/* Now Playing hero (always visible) */}
      <div className="cb-now">
        {now ? (
          <>
            <div className="cb-nowart" style={{ background: artGradient(now.album) }}>
              <span className="g">{leadingGlyph(now.name)}</span>
              {/* 大きく出すヒーローなので size を渡さず原本を読む (1 枚だけなので負荷は小さい)。 */}
              <ArtworkImg path={now.fileExists ? now.locationPath : null} />
              <div className="ov">
                {nowBpm && (
                  <span
                    style={{ color: bpmColor(nowBpm.value), opacity: nowBpm.fromAnalysis ? 0.6 : undefined }}
                    title={nowBpm.fromAnalysis ? ANALYZED_BPM_TITLE : undefined}
                  >
                    {nowBpm.value} BPM
                  </span>
                )}
                {now.rating != null && now.rating > 0 && (
                  <Stars value={ratingToStars(now.rating)} size={10} />
                )}
              </div>
            </div>
            <div className="cb-nowmeta">
              <div className="cj">{now.name || "(不明)"}</div>
              <div className="ar">
                {/* 片方だけ空 (タグ無し) でも先頭/末尾に区切りが残らないように連結する。 */}
                {[now.artist, now.album].filter((v) => v && v.trim()).join(" — ")}
              </div>
            </div>
          </>
        ) : (
          <div className="cb-now-empty">
            <Icon name="music" size={28} />
          </div>
        )}
      </div>

      {/* Tabs: Now Playing | Up Next  ·  Crate | Similar + Split */}
      <div className="cb-railtabs">
        <div className="cb-tabgroup">
          <button
            className={"cb-tab" + (railTab === "now" && !workbenchSplit ? " on" : "")}
            onClick={() => switchRailTab("now")}
          >
            再生中
          </button>
          <button
            className={"cb-tab" + (railTab === "next" && !workbenchSplit ? " on" : "")}
            onClick={() => switchRailTab("next")}
          >
            次に再生
          </button>
        </div>
        <span className="cb-tabsep" aria-hidden />
        <div className="cb-tabgroup">
          <button
            className={
              "cb-tab" +
              ((railTab === "crate" || workbenchSplit) ? " on" : "")
            }
            onClick={() => switchRailTab("crate")}
            title={
              crate.length > 0
                ? `Crate — ${crate.length} 曲`
                : "Crate"
            }
          >
            Crate
            {/* 自動でタブを切り替える代わりに件数で知らせる (#151) */}
            {crate.length > 0 && (
              <span className="cb-tab-count">{crate.length}</span>
            )}
          </button>
          <button
            className={
              "cb-tab" +
              ((railTab === "similar" || workbenchSplit) ? " on" : "")
            }
            onClick={() => switchRailTab("similar")}
            title={
              similarBaseTrackId != null
                ? "似た曲 — 基準曲が固定されています"
                : "似た曲"
            }
          >
            似た曲
            {/* 基準曲がピンされていることをドットで知らせる (#151) */}
            {similarBaseTrackId != null && (
              <span className="cb-tab-dot" aria-hidden />
            )}
          </button>
        </div>
        <button
          className={
            "cb-tab cb-split-toggle" +
            (workbenchSplit ? " on" : "") +
            (splitAvailable ? "" : " cb-split-na")
          }
          onClick={toggleSplit}
          disabled={!splitAvailable}
          title={
            splitAvailable
              ? "Crate と似た曲を上下分割表示"
              : "分割表示は Crate / 似た曲タブでのみ有効"
          }
        >
          分割
        </button>
        {prevRailTab && (
          <button
            className="cb-tab cb-prev-tab"
            onClick={goPrevRailTab}
            title={`前のタブへ (${RAIL_TAB_LABEL[prevRailTab] ?? prevRailTab})`}
            style={{ flex: "0 0 auto", padding: "7px 6px" }}
          >
            <Icon name="chevronR" size={12} style={{ transform: "rotate(180deg)" }} />
          </button>
        )}
      </div>

      {/* Now Playing details */}
      {showNow && (
        <div className="cb-cratelist">
          {now ? (() => {
            const na = now.trackId != null ? analysisByTrack.get(now.trackId) : null;
            const nowKey = effectiveKeyCamelot(now, na);
            return (
              <div style={{ padding: "4px 6px", display: "flex", flexDirection: "column", gap: 8 }}>
                <NowRow label="アルバム" value={now.album} />
                <NowRow label="アーティスト" value={now.artist} />
                <NowRow label="ジャンル" value={now.genre} />
                <NowRow
                  label="BPM"
                  value={nowBpm ? `${nowBpm.value}${nowBpm.fromAnalysis ? "（解析値）" : ""}` : null}
                />
                {nowKey != null && (
                  <NowRow
                    label="Key"
                    value={
                      <KeyChip
                        camelot={nowKey}
                        notation={keyNotation}
                        overridden={isKeyOverridden(now, na)}
                      />
                    }
                  />
                )}
                {na?.energy != null && (
                  <NowRow label="Energy" value={String(Math.round(na.energy * 100)) + "%"} />
                )}
                <NowRow label="再生回数" value={now.playCount != null ? String(now.playCount) : null} />
              </div>
            );
          })() : (
            <div className="cb-rail-empty">再生中のトラックはありません。</div>
          )}
        </div>
      )}

      {/* Up Next */}
      {showNext && (
        <div className="cb-cratehd">
          <b>次に再生</b>
          <span className="cb-cmeta">
            {(queueTracks.length > 0 || queueMore > 0) && (
              <>
                <b>{queueTracks.length + queueMore}</b> 曲
                {" · "}
                <b>
                  {fmtTotal(queueTracks.map((q) => q.track))}
                  {queueMore > 0 ? "+" : ""}
                </b>
              </>
            )}
            {shuffle && (
              <span
                style={{
                  marginLeft: 6,
                  padding: "1px 6px",
                  fontSize: 10,
                  borderRadius: 4,
                  background: "var(--ac)",
                  color: "#fff",
                  fontWeight: 600,
                  letterSpacing: "0.04em",
                }}
              >
                シャッフル
              </span>
            )}
          </span>
        </div>
      )}
      {showNext && (
        <div className="cb-cratelist">
          {queueTracks.length === 0 && queueMore === 0 ? (
            <div className="cb-rail-empty">キューは空です。トラックをダブルクリックで再生開始。</div>
          ) : (
            queueTracks.map(({ track: t, orderIndex }, i) => (
              <div
                key={`${orderIndex}-${t.trackId}`}
                className={
                  "cb-cnode cb-qrow" +
                  (qOverIdx === i ? " dragover" : "") +
                  (!t.fileExists ? " missing" : "")
                }
                draggable
                onDragStart={() => onQueueDragStart(i)}
                onDragOver={(e) => onQueueDragOver(e, i)}
                onDragEnd={onQueueDragEnd}
                onDoubleClick={() => playFromQueue(orderIndex, t)}
                title={t.fileExists ? "ダブルクリックで再生 / ドラッグで並べ替え" : "ファイルが見つかりません"}
              >
                <span className="cb-cgrip">
                  <Icon name="dragHandle" size={15} />
                </span>
                <Cover
                  seed={t.album}
                  glyph={t.name}
                  path={t.fileExists ? t.locationPath : null}
                  size={42}
                  radius={8}
                />
                <div className="cb-cmetawrap">
                  <div className="cj">{t.name || "(unknown)"}</div>
                  <div className="la">
                    {t.bpm != null && (
                      <span style={{ color: bpmColor(t.bpm) }}>{t.bpm}</span>
                    )}
                    <span>{t.artist || ""}</span>
                  </div>
                </div>
                <button
                  className="cb-cx cb-qx"
                  title="キューから外す"
                  onClick={(e) => {
                    e.stopPropagation();
                    removeFromQueue(orderIndex);
                  }}
                >
                  <Icon name="x" size={14} />
                </button>
              </div>
            ))
          )}
          {queueMore > 0 && (
            <div className="cb-rail-empty">+{queueMore} more</div>
          )}
        </div>
      )}

      {/* Split workbench: Similar top + Crate bottom */}
      {workbenchSplit && (
        <div className="cb-rail-split">
          <div className="cb-rail-split-pane">{renderSimilarPanel(true)}</div>
          <div className="cb-rail-split-pane">{renderCratePanel(true)}</div>
        </div>
      )}

      {/* Crate (tabs mode) */}
      {showCrate && !workbenchSplit && renderCratePanel(false)}

      {/* Similar (tabs mode) */}
      {showSimilar && !workbenchSplit && renderSimilarPanel(false)}
    </aside>
    {gigDialogOpen && (
      <GigReadinessDialog
        onClose={() => setGigDialogOpen(false)}
        onOpenSync={onOpenSync}
        onOpenSettings={onOpenSettings}
      />
    )}
    </>
  );
}

function NowRow({ label, value }: { label: string; value: ReactNode }) {
  return (
    <div style={{ display: "flex", gap: 10, fontSize: 12 }}>
      <span style={{ color: "var(--mut)", width: 56, flexShrink: 0 }}>{label}</span>
      <span
        style={{
          color: "var(--tx)",
          overflow: "hidden",
          textOverflow: "ellipsis",
          whiteSpace: "nowrap",
        }}
      >
        {value || "—"}
      </span>
    </div>
  );
}
