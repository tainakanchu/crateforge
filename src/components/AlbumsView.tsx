import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useStore } from "../store/useStore";
import { useShallow } from "zustand/react/shallow";
import * as playlistsApi from "../api/playlists";
import * as libraryApi from "../api/library";
import * as analysisApi from "../api/analysis";
import { Icon, Stars } from "./Icon";
import { ratingToStars, starsText, starsToRating } from "../lib/rating";
import { ArtworkImg } from "./Cover";
import { TrackContextMenu } from "./TrackContextMenu";
import { DeleteTracksDialog } from "./DeleteTracksDialog";
import { artGradient, bpmColor, leadingGlyph } from "../lib/art";
import { ALBUM_SORT_FIELDS } from "../types";
import type { ConvertMode, Track, Playlist, AlbumRow, SortField, SortOrder } from "../types";
import { EmptyState } from "./EmptyState";
import { ANALYZED_BPM_TITLE, effectiveBpm } from "../lib/bpm";
import { splitGenre } from "../lib/genre";
import { albumLabel } from "../lib/unknownLabels";
import { compareWithSort } from "../lib/sortKey";
import {
  albumArtistName,
  albumKeyOf as trackAlbumKeyOf,
  dirName,
  isNoAlbum,
  isUnknownDirAlbumKey,
  parentDirOf,
} from "../lib/albumKey";
import {
  GRID_GAP as GAP,
  GRID_META_H as META_H,
  GRID_PAD_X as PAD_X,
  gridLayout,
  gridMetrics,
} from "../lib/gridRows";
import { useElementWidth } from "../hooks/useElementWidth";
import { useCardGridVirtualizer } from "../hooks/useCardGridVirtualizer";
import { useWindowedList } from "../hooks/useWindowedList";
import { useGridExpansion } from "../hooks/useGridExpansion";
import { useKeyedCache } from "../hooks/useKeyedCache";
import { albumScopeOf } from "../lib/trackListQuery";
import { useTrackListQuery } from "../hooks/useTrackList";
import { PlaceholderCard } from "./PlaceholderCard";
import { formatTotalTime, formatTrackTime } from "../lib/format";
import { isTauri } from "../lib/env";
import * as trackActions from "../lib/trackActions";
import { trackApi } from "../lib/trackActionsApi";
import { AddGenreTagDialog } from "./AddGenreTagDialog";
import { CovTrackRow } from "./CovTrackRow";
import { useTrackActionRunner } from "../hooks/useTrackActionRunner";
import { LoadRetry } from "./LoadRetry";
import { InlineEditInput } from "./InlineEditInput";
import type { InlineSubmitHow } from "./InlineEditInput";
import { acceptsAlbumKey, isAlbumNavKey, moveAlbumFocus, sliceRange } from "../lib/albumGridKeys";
import type { AlbumFocus } from "../lib/albumGridKeys";
import { isListKeyEvent, listShortcutOf } from "../lib/listKeys";
import { copiedTitlesMessage, parseInlineEdit, titlesClipboardText } from "../lib/inlineEdit";
import { writeClipboardText } from "../lib/clipboard";

const SORT_LINE_H = 15; // ソートキー表示行 (.cov-meta .ls) のおよその高さ

interface AlbumsViewProps {
  /// ライブラリ変更 (import / rip / 編集) のたびに増える値。変わったら取り直す。
  reloadKey: number;
  onTracksChanged: () => void;
  onEditTrack: (tracks: Track[]) => void;
  onConvert: (trackIds: number[], mode?: ConvertMode) => void;
}

// 描画用に正規化したアルバム1枚分の情報。サーバ集約 (AlbumRow) と、メモリ上の一覧の
// クライアント束ねの2系統入力を1本化する。
interface AlbumVM {
  key: string;
  album: string;
  albumArtist: string; // コンピは "Various Artists"
  /// 並べ替え用の読み (#156。サーバーの album_sort / album_artist_sort)。クライアント束ねでだけ使う
  /// (サーバー集約の行はサーバーが並べ済み)。
  albumSort: string | null;
  albumArtistSort: string | null;
  isCompilation: boolean;
  trackCount: number;
  coverTrackId: number | null;
  coverPath: string | null; // file_exists でなければ null
  /// フォルダごとの不明なアルバム (unkd:) の親フォルダ (表示用。それ以外は null)。
  /// カードのサブタイトルにはフォルダ名、ツールチップにはフルパスを出す (#281)。
  folderPath: string | null;
  totalTimeMs: number;
  // ソート/表示に使うアルバム粒度の集約値。サーバ集約 (AlbumRow) と同じ意味になるよう
  // クライアント束ねでも year=MIN(非 null), dateAdded=MAX, rating=MAX, playCount=SUM で揃える。
  year: number | null;
  dateAdded: string | null;
  rating: number | null;
  playCount: number;
  bpmMin: number | null;
  bpmMax: number | null;
  // null = 未取得 (サーバ集約; 展開・操作時に getAlbumTracks で遅延取得)、
  // 配列 = 取得済み (メモリ上の一覧のクライアント束ね)。
  tracks: Track[] | null;
}

interface CoversCtxMenu {
  x: number;
  y: number;
  albumKey: string;
  tracks: Track[];
  trackIds: number[];
  primary: Track;
  headerLabel: string;
  /// どこから開いたか (カード = アルバム全曲 / 展開した曲一覧の行)。「曲名を編集」は曲の行から 1 曲のときだけ。
  source: "album" | "track";
}

/// 開いているメニュー・ポップオーバー (右クリックメニュー、サイドバーのメニュー、Menu、スクリム付きのポップオーバー)。
/// これが出ているあいだ、Albums のキー操作は止める (キーはそのメニューのもの)。
const POPUP_SELECTOR = '.context-menu, [role="menu"], .cb-scrim';
/// Enter で自分の動作をする要素 (その上の Enter は Albums で取らない)。
const INTERACTIVE_SELECTOR =
  'button, a[href], summary, [role="button"], [role="menuitem"], [role="menuitemradio"], [role="tab"], [role="option"]';

/// 展開した曲一覧の曲名のインライン編集 (F2 / 右クリック「曲名を編集」)。
interface TitleEditState {
  trackId: number;
  /// Tab で同じセルに留まるときも入力欄を作り直すための番号。
  seq: number;
  /// この編集で保存した曲名 (取り直すまでの初期値)。
  saved?: string;
}



/// 曲のアーティスト見出し (album_artist、空なら artist) の読み (#156。サーバーの ARTIST_SORT_EXPR)。
function artistSortOf(t: Track): string | null {
  const v = (t.albumArtist ?? "").trim() ? t.sortAlbumArtist : t.sortArtist;
  return (v ?? "").trim() || null;
}

/// フォルダごとの不明なアルバム (unkd:) なら代表曲のパスから親フォルダを返す (同じグループの曲は
/// 同じフォルダなので、どの曲から取っても同じ)。
function unknownFolderOf(key: string, path: string | null): string | null {
  return isUnknownDirAlbumKey(key) ? parentDirOf(path) : null;
}

/// カードのサブタイトル (アルバムアーティスト。フォルダごとの不明なアルバムはフォルダ名)。
function albumSubtitle(vm: AlbumVM): string {
  return vm.albumArtist || dirName(vm.folderPath);
}

// サーバ集約の AlbumRow を描画用 AlbumVM へ。曲は展開時に遅延取得するので tracks=null。
function albumRowToVM(r: AlbumRow): AlbumVM {
  return {
    key: r.albumKey,
    // 不明なアルバム (unka: / unkd:) は空文字のまま持ち、描画時に albumLabel でラベル付けする
    // (空のままにするとソートで方向によらず末尾へ置ける)。
    album: r.album,
    albumArtist: r.albumArtist,
    albumSort: null,
    albumArtistSort: null,
    isCompilation: r.isCompilation,
    trackCount: r.trackCount,
    coverTrackId: r.coverTrackId,
    coverPath: r.coverFileExists ? r.coverLocationPath : null,
    folderPath: unknownFolderOf(r.albumKey, r.coverLocationPath),
    totalTimeMs: r.totalTimeMs,
    year: r.year,
    dateAdded: r.dateAdded,
    rating: r.rating,
    playCount: r.playCount,
    bpmMin: r.bpmMin,
    bpmMax: r.bpmMax,
    tracks: null,
  };
}

const ALBUM_SORT_SET = new Set<string>(ALBUM_SORT_FIELDS);

// 文字列比較。空 (null/空白のみ) は方向によらず末尾に置き、sign は非空同士にだけ効かせる。
// 並びはサーバーの album_order_by と同じ: 読み (#156) があればそれ、無ければ表示値を畳んで自然順。
function cmpText(
  a: string | null,
  b: string | null,
  sign = 1,
  aSort: string | null = null,
  bSort: string | null = null,
): number {
  const av = (a ?? "").trim();
  const bv = (b ?? "").trim();
  if (!av || !bv) return av === bv ? 0 : av ? -1 : 1;
  return sign * compareWithSort(aSort, av, bSort, bv);
}
const cmpAlbum = (a: AlbumVM, b: AlbumVM, sign = 1) =>
  cmpText(a.album, b.album, sign, a.albumSort, b.albumSort);
const cmpAlbumArtist = (a: AlbumVM, b: AlbumVM, sign = 1) =>
  cmpText(a.albumArtist, b.albumArtist, sign, a.albumArtistSort, b.albumArtistSort);

// null を方向によらず末尾に置く比較 (サーバの `(x IS NULL), x {dir}` と同じ挙動)。
function cmpNullsLast<T>(
  a: T | null,
  b: T | null,
  sign: number,
  cmp: (x: T, y: T) => number,
): number {
  if (a == null || b == null) return a == null && b == null ? 0 : a == null ? 1 : -1;
  return sign * cmp(a, b);
}

const cmpNum = (a: number, b: number) => (a === b ? 0 : a < b ? -1 : 1);
const cmpIso = (a: string, b: string) => (a === b ? 0 : a < b ? -1 : 1);

/// Albums グリッドの比較関数。ALBUM_SORT_FIELDS 外の sortField (List ビュー由来の
/// bpm/trackNumber 等) はアルバム粒度で意味を持たないので albumArtist→album に倒す。
/// 二次キーはサーバの album_order_by と同じ並び、最後は albumKey で必ず安定させる。
function albumComparator(
  sortField: SortField,
  sortOrder: SortOrder,
): (a: AlbumVM, b: AlbumVM) => number {
  const field = ALBUM_SORT_SET.has(sortField) ? sortField : "albumArtist";
  const sign = sortOrder === "desc" ? -1 : 1;
  return (a, b) => {
    let c = 0;
    switch (field) {
      case "album":
        c = cmpAlbum(a, b, sign) || cmpAlbumArtist(a, b);
        break;
      case "year":
        c =
          cmpNullsLast(a.year, b.year, sign, cmpNum) ||
          cmpAlbumArtist(a, b) ||
          cmpAlbum(a, b);
        break;
      case "dateAdded":
        c =
          cmpNullsLast(a.dateAdded || null, b.dateAdded || null, sign, cmpIso) ||
          cmpAlbumArtist(a, b) ||
          cmpAlbum(a, b);
        break;
      case "rating":
        c =
          cmpNullsLast(a.rating, b.rating, sign, cmpNum) ||
          cmpAlbumArtist(a, b) ||
          cmpAlbum(a, b);
        break;
      case "playCount":
        c =
          sign * cmpNum(a.playCount, b.playCount) ||
          cmpAlbumArtist(a, b) ||
          cmpAlbum(a, b);
        break;
      default: // albumArtist
        c = cmpAlbumArtist(a, b, sign) || cmpAlbum(a, b);
        break;
    }
    // 最終タイブレーク: 束ねキー (安定化)。
    return c || (a.key === b.key ? 0 : a.key < b.key ? -1 : 1);
  };
}

// メモリ上の一覧 (Inbox / 最近再生した曲) の曲をクライアント側でアルバム単位に束ねる。
// 束ねキーはサーバの ALBUM_KEY_EXPR と同じ (lib/albumKey の albumKeyOf。tests/vectors/album-key.json):
//   album 空    → unka:<アーティスト> / アーティストも空なら unkd:<親フォルダ> (#281)
//   compilation → cmp:<album>            (アルバムアーティストが違っても album だけで束ねる)
//   それ以外    → al:<albumArtist|artist>\u001f<album>
// アルバム内は disc→track 順 (multi-disc を正しく並べる)。
// 束ね後はサーバ集約 (ORDER BY) と同じ規則でグリッド順にソートする。
function groupAlbums(tracks: Track[], sortField: SortField, sortOrder: SortOrder): AlbumVM[] {
  const map = new Map<string, { vm: AlbumVM; cover: Track | null }>();
  for (const t of tracks) {
    const noAlbum = isNoAlbum(t);
    const albumName = noAlbum ? "" : (t.album || "").trim();
    const isCmp = t.compilation === true && !noAlbum;
    const key = trackAlbumKeyOf(t);
    let entry = map.get(key);
    if (!entry) {
      entry = {
        vm: {
          key,
          album: albumName,
          // 不明なアルバムはそのアーティスト (フォルダごとの unkd: は空。見出しはフォルダ名)。
          albumArtist: noAlbum
            ? albumArtistName(t)
            : isCmp
              ? "Various Artists"
              : t.albumArtist || t.artist || "",
          isCompilation: isCmp,
          // 読み: アルバムは曲の読みの最大 (下で集約)、アーティストは見出しの出どころに合わせる
          // (album_artist 由来なら Sort Album Artist、artist 由来なら Sort Artist。コンピは無し)。
          albumSort: null,
          albumArtistSort: isCmp ? null : artistSortOf(t),
          folderPath: null,
          trackCount: 0,
          coverTrackId: null,
          coverPath: null,
          totalTimeMs: 0,
          year: null,
          dateAdded: null,
          rating: null,
          playCount: 0,
          bpmMin: null,
          bpmMax: null,
          tracks: [],
        },
        cover: null,
      };
      map.set(key, entry);
    }
    entry.vm.tracks!.push(t);
    // カバー代表曲は file_exists を優先 (先頭曲 → 最初の実在曲へ昇格)。
    if (!entry.cover || (!entry.cover.fileExists && t.fileExists)) entry.cover = t;
  }
  const out: AlbumVM[] = [];
  for (const [key, { vm, cover }] of map) {
    const ts = vm.tracks!;
    // disc→track 順。番号が無いものは末尾へ。
    ts.sort((a, b) => {
      const av = (a.discNumber ?? 0) * 100000 + (a.trackNumber ?? 1e9);
      const bv = (b.discNumber ?? 0) * 100000 + (b.trackNumber ?? 1e9);
      return av - bv;
    });
    vm.trackCount = ts.length;
    vm.totalTimeMs = ts.reduce((s, t) => s + (t.totalTimeMs ?? 0), 0);
    const bpms = ts.map((t) => t.bpm).filter((b): b is number => b != null);
    vm.bpmMin = bpms.length ? Math.min(...bpms) : null;
    vm.bpmMax = bpms.length ? Math.max(...bpms) : null;
    // サーバ集約と同じ意味づけ: year=MIN(非 null) / dateAdded=MAX / rating=MAX / playCount=SUM。
    const years = ts.map((t) => t.year).filter((y): y is number => y != null);
    vm.year = years.length ? Math.min(...years) : null;
    const dates = ts.map((t) => t.dateAdded).filter((d): d is string => !!d);
    vm.dateAdded = dates.length ? dates.reduce((a, b) => (b > a ? b : a)) : null;
    const ratings = ts.map((t) => t.rating).filter((r): r is number => r != null);
    vm.rating = ratings.length ? Math.max(...ratings) : null;
    vm.playCount = ts.reduce((s, t) => s + (t.playCount ?? 0), 0);
    if (vm.album) {
      const sorts = ts.map((t) => (t.sortAlbum ?? "").trim()).filter((v) => v);
      vm.albumSort = sorts.length ? sorts.reduce((a, b) => (b > a ? b : a)) : null;
    }
    vm.coverTrackId = cover?.trackId ?? null;
    vm.coverPath = cover && cover.fileExists ? cover.locationPath : null;
    vm.folderPath = unknownFolderOf(key, cover?.locationPath ?? null);
    out.push(vm);
  }
  out.sort(albumComparator(sortField, sortOrder));
  return out;
}

/// カード下に出す「今のソートキーの値」ラベル。album/albumArtist はカード本文と
/// 重複するので出さない (null を返す)。
function sortKeyLabel(vm: AlbumVM, sortField: SortField): string | null {
  switch (sortField) {
    case "year":
      return vm.year != null ? String(vm.year) : null;
    case "dateAdded":
      return vm.dateAdded ? `Added ${vm.dateAdded.slice(0, 10)}` : null;
    case "rating": {
      const n = ratingToStars(vm.rating);
      return n > 0 ? starsText(n) : null;
    }
    case "playCount":
      return vm.playCount > 0 ? `${vm.playCount} play${vm.playCount === 1 ? "" : "s"}` : null;
    default:
      return null;
  }
}


const albumKeyOf = (vm: AlbumVM) => vm.key;

/// アート前面のブラウズビュー。アルバム単位でまとめ、クリックで曲一覧を展開する。
/// スクロール範囲は最初からアルバム全件ぶん確保し、見えている範囲のアルバムだけを取得する
/// (docs/library-list/design.md)。入力は2系統:
///  - サーバ集約 (ライブラリ / プレイリスト / 検索): `get_albums` をその範囲で呼ぶ。
///    曲は展開・操作時に getAlbumTracks (同じ範囲) で遅延取得してキャッシュする。
///  - メモリ上の一覧 (Inbox / 最近再生した曲): ストアの tracks をクライアント束ねする。
export function AlbumsView({ reloadKey, onTracksChanged, onEditTrack, onConvert }: AlbumsViewProps) {
  const {
    tracks,
    isLoading,
    crate,
    addToCrate,
    addTracksToCrate,
    playlists,
    viewMode,
    selectedPlaylistId,
    recentPlaylistIds,
    pushRecentPlaylist,
    setSimilarBase,
    sortField,
    sortOrder,
    selectedTrackIds,
    setSelectedTrackIds,
  } = useStore(
    useShallow((s) => ({
      tracks: s.tracks,
      isLoading: s.isLoading,
      crate: s.crate,
      addToCrate: s.addToCrate,
      addTracksToCrate: s.addTracksToCrate,
      playlists: s.playlists,
      viewMode: s.viewMode,
      selectedPlaylistId: s.selectedPlaylistId,
      recentPlaylistIds: s.recentPlaylistIds,
      pushRecentPlaylist: s.pushRecentPlaylist,
      setSimilarBase: s.setSimilarBase,
      sortField: s.sortField,
      sortOrder: s.sortOrder,
      selectedTrackIds: s.selectedTrackIds,
      setSelectedTrackIds: s.setSelectedTrackIds,
    })),
  );
  const currentTrackId = useStore((s) => s.playback.currentTrackId);
  // グローバルトースト通知
  const pushToast = useStore((s) => s.pushToast);
  const run = useTrackActionRunner();
  // グリッドのスクロール要素。初回描画が空状態 (データ到着前) だと要素が無いので、
  // 付いた時点で幅計測を始められるよう callback ref で持つ (useElementWidth)。
  const { ref: setParentRef, elRef: parentRef, width } = useElementWidth<HTMLDivElement>();
  const [contextMenu, setContextMenu] = useState<CoversCtxMenu | null>(null);
  // ジャンルタグ追加ダイアログの対象曲 (null で非表示)。メニューは項目を選んだ時点で閉じて
  // contextMenu が null になるので、対象は開くときにここへ控えておく。
  const [addTagTargetIds, setAddTagTargetIds] = useState<number[] | null>(null);
  const [newTag, setNewTag] = useState("");
  // 削除確認モーダルの対象曲（null で非表示）。
  const [deleteTargets, setDeleteTargets] = useState<number[] | null>(null);
  // どの範囲のアルバムか。曲の一覧 (TrackTable) と同じ決め方をする。
  const { query: listQuery } = useTrackListQuery();
  const scope = useMemo(() => albumScopeOf(listQuery), [listQuery]);
  // メモリ上の一覧 (scope が null) はクライアントで束ねる。件数に上限があるので全件を持ってよい。
  const memoryAlbums = useMemo<AlbumVM[] | null>(
    () => (scope ? null : groupAlbums(tracks, sortField, sortOrder)),
    [scope, tracks, sortField, sortOrder],
  );
  // Albums は手動順を持たないので、通常ソートへ倒す。
  const albumSort: SortField = sortField === "playlistOrder" ? "albumArtist" : sortField;
  // group: 並び順を除いた同一性 (アルバムの数はこれで決まる)。key: 並び順まで含めた同一性。
  const listGroup = scope
    ? JSON.stringify(["albums", scope.query, scope.playlistId])
    : JSON.stringify(["albums-memory", viewMode]);
  const listKey = JSON.stringify([listGroup, scope ? albumSort : sortField, sortOrder]);

  const reportLoadError = useCallback(
    (err: unknown) => {
      console.error("Failed to load albums:", err);
      pushToast("error", `アルバムの取得に失敗しました: ${err}`);
    },
    [pushToast],
  );
  const fetchPage = useCallback(
    async (offset: number, limit: number): Promise<AlbumVM[]> => {
      if (memoryAlbums) return memoryAlbums.slice(offset, offset + limit);
      if (!scope) return [];
      const rows = await libraryApi.getAlbums(albumSort, sortOrder, limit, offset, scope);
      return rows.map(albumRowToVM);
    },
    [memoryAlbums, scope, albumSort, sortOrder],
  );
  const list = useWindowedList<AlbumVM>({
    key: listKey,
    group: listGroup,
    revision: memoryAlbums ?? reloadKey,
    count: memoryAlbums
      ? memoryAlbums.length
      : // ブラウザでの開発表示 (Tauri なし) は空の一覧として扱う。
        () => (isTauri && scope ? libraryApi.countAlbums(scope) : Promise.resolve(0)),
    fetchPage,
    onError: reportLoadError,
  });
  const loading = list.loading || (memoryAlbums !== null && isLoading);
  const { expanded, toggle: toggleExpanded, close: closeExpanded } = useGridExpansion(
    list,
    albumKeyOf,
  );
  // サーバ集約のアルバムの曲の遅延取得キャッシュ (albumKey → tracks)。一覧が切り替わったら捨て
  // (同じアルバムでも範囲が違えば曲が違う)、ライブラリが変わったら次に使うときに取り直す
  // (カードの「再生中」「Crate 済み」表示には古い内容のまま使い続ける)。
  const { cache: trackCache, epoch: trackCacheEpoch } = useKeyedCache<Track[]>(listKey, reloadKey);

  // ソートキーがアルバム粒度で意味を持ち、かつカード本文と重複しないときだけ補助行を出す。
  const showSortLine =
    ALBUM_SORT_SET.has(sortField) && sortField !== "album" && sortField !== "albumArtist";
  const crateSet = useMemo(() => new Set(crate.map((t) => t.trackId)), [crate]);

  // vm の曲が手元にあれば返す (クライアント束ね=常にあり、サーバ集約=取得済みならキャッシュから)。
  const knownTracks = useCallback(
    (vm: AlbumVM): Track[] | null => vm.tracks ?? trackCache.get(vm.key) ?? null,
    // trackCacheEpoch: キャッシュの中身が変わったら引き直す。
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [trackCache, trackCacheEpoch],
  );

  // サーバ集約のアルバムの曲を遅延取得してキャッシュする (取得する範囲はアルバム一覧と同じ)。
  // 取得に失敗したらトーストで知らせて空を返す (再生・キュー・メニューが黙って何もしない、を避ける)。
  // 展開行は失敗の表示 (再試行つき) に切り替わる (trackCache.isFailed)。
  const ensureTracks = useCallback(
    async (vm: AlbumVM): Promise<Track[]> => {
      if (vm.tracks) return vm.tracks;
      let ts: Track[] = [];
      const ok = await run("loadTracks", async () => {
        ts = await trackCache.load(vm.key, () =>
          libraryApi.getAlbumTracks(vm.key, scope ?? undefined),
        );
      });
      return ok ? ts : [];
    },
    [trackCache, run, scope],
  );

  // 一覧が切り替わったら (範囲・並び順の変更) 先頭へ戻す。
  useEffect(() => {
    if (parentRef.current) parentRef.current.scrollTop = 0;
  }, [listKey, parentRef]);

  // ライブラリが変わったら、展開中のアルバムの曲はすぐ取り直す (ほかは次に使うとき)。
  const expandedRef = useRef(expanded);
  expandedRef.current = expanded;
  const ensureTracksRef = useRef(ensureTracks);
  ensureTracksRef.current = ensureTracks;
  useEffect(() => {
    const open = expandedRef.current;
    if (open && open.item.tracks == null) void ensureTracksRef.current(open.item);
  }, [reloadKey]);

  const { cols, cardW } = gridMetrics(width);

  // カード行 (cols 枚ずつ) に、展開中アルバムの曲一覧行を差し込んだ仮想行の並び。
  const layout = useMemo(() => gridLayout(list.count, cols, expanded), [list.count, cols, expanded]);

  // 行キーの安定化と再計測の規則は useCardGridVirtualizer 側 (展開の開閉では measure() しない)。
  const rowVirtualizer = useCardGridVirtualizer({
    layout,
    scrollRef: parentRef,
    gridRowHeight: cardW + META_H + (showSortLine ? SORT_LINE_H : 0) + GAP,
    onVisibleItems: list.setVisibleRange,
  });

  // index はカードの通し番号 (展開行を差し込む位置を決める)。
  const toggleExpand = useCallback(
    (vm: AlbumVM, index: number) => {
      // 開くなら曲を先取り (キャッシュ済みなら no-op)。
      if (toggleExpanded(vm, index) && vm.tracks == null) void ensureTracks(vm);
    },
    [toggleExpanded, ensureTracks],
  );

  // 解決済みトラックを頭から (または指定トラックから) 再生。
  const playTracks = useCallback(async (ts: Track[], startId?: number) => {
    await run("play", () => trackActions.playTracks(trackApi, ts, startId));
  }, [run]);

  // アルバムを再生 (必要なら曲を取得してから)。
  const playAlbum = useCallback(
    async (vm: AlbumVM, startId?: number) => {
      const ts = await ensureTracks(vm);
      await playTracks(ts, startId);
    },
    [ensureTracks, playTracks],
  );

  const addAlbumToCrate = useCallback(
    async (vm: AlbumVM) => {
      const ts = await ensureTracks(vm);
      addTracksToCrate(ts);
    },
    [ensureTracks, addTracksToCrate],
  );

  // ---- 右クリックメニュー ----
  const closeMenu = useCallback(() => setContextMenu(null), []);

  const openAlbumMenuAt = useCallback(
    async (x: number, y: number, vm: AlbumVM) => {
      const ts = await ensureTracks(vm);
      if (ts.length === 0) return;
      setContextMenu({
        x,
        y,
        albumKey: vm.key,
        tracks: ts,
        trackIds: ts.map((t) => t.trackId),
        primary: ts[0],
        headerLabel: ts.length > 1 ? `${albumLabel(vm.album)} · ${ts.length} 曲` : albumLabel(vm.album),
        source: "album",
      });
    },
    [ensureTracks],
  );

  const openAlbumMenu = useCallback(
    (e: React.MouseEvent, vm: AlbumVM) => {
      e.preventDefault();
      e.stopPropagation();
      void openAlbumMenuAt(e.clientX, e.clientY, vm);
    },
    [openAlbumMenuAt],
  );

  /// 展開した曲一覧の曲のメニュー。対象は targets (選択中の曲。1 曲なら header は曲名)。
  const openTrackMenuAt = useCallback(
    (x: number, y: number, albumTracks: Track[], albumKey: string, targets: Track[], primary: Track) => {
      setContextMenu({
        x,
        y,
        albumKey,
        tracks: albumTracks,
        trackIds: targets.map((t) => t.trackId),
        primary,
        headerLabel: targets.length > 1 ? `${targets.length} 曲を選択中` : primary.name || "(unknown)",
        source: "track",
      });
    },
    [],
  );

  // 展開用キャッシュ (trackCache) の取り直しは次に使うときなので、レーティング変更は
  // キャッシュ側にもすぐ反映する (しないと展開中の一覧が取り直しまで古い星のまま残る)。
  const applyRating = useCallback(
    async (trackIds: number[], stars: number) => {
      const rating = starsToRating(stars);
      const ok = await run("rating", () =>
        trackActions.setRatingForTracks(trackApi, trackIds, rating),
      );
      if (!ok) {
        // レーティングは 1 トランザクションなので、失敗したらどの曲も変わっていない。
        // 念のため一覧を取り直して実際の値に合わせる (展開キャッシュも取り直し待ちになる)。
        onTracksChanged();
        return false;
      }
      const ids = new Set(trackIds);
      for (const key of trackCache.keys()) {
        trackCache.update(key, (ts) =>
          ts.some((t) => ids.has(t.trackId))
            ? ts.map((t) => (ids.has(t.trackId) ? { ...t, rating } : t))
            : ts,
        );
      }
      onTracksChanged();
      return true;
    },
    [onTracksChanged, run, trackCache],
  );

  const handleSetRating = useCallback(
    async (stars: number) => {
      if (!contextMenu) return;
      const menu = contextMenu;
      // 星はメニューを開いたまま付け直せるが、失敗したら (プレビューの星が残らないよう) 閉じる。
      // 待っている間に別のメニューが開かれていたら、そちらは閉じない。
      if (!(await applyRating(menu.trackIds, stars))) {
        setContextMenu((cur) => (cur === menu ? null : cur));
      }
    },
    [contextMenu, applyRating],
  );

  // メニューの操作対象 (trackIds) だけを入れる。contextMenu.tracks はアルバム全曲なので、
  // 展開した曲一覧の 1 曲から開いたときにアルバムごと入ってしまわないよう絞り込む。
  const ctxTargetTracks = useCallback((): Track[] => {
    if (!contextMenu) return [];
    const ids = new Set(contextMenu.trackIds);
    const targets = contextMenu.tracks.filter((t) => ids.has(t.trackId));
    return targets.length > 0 ? targets : [contextMenu.primary];
  }, [contextMenu]);

  const handleAddToCrate = useCallback(() => {
    if (!contextMenu) return;
    addTracksToCrate(ctxTargetTracks());
    closeMenu();
  }, [contextMenu, ctxTargetTracks, addTracksToCrate, closeMenu]);

  const handleEnqueue = useCallback(async () => {
    if (!contextMenu) return;
    const ids = contextMenu.trackIds;
    closeMenu();
    await run("enqueue", () => trackActions.enqueueTracks(trackApi, ids));
  }, [contextMenu, closeMenu, run]);

  // 「次に再生」: 現在曲の直後に選択順で並ぶ (挿入順の反転は playNextTracks 側)。
  const handlePlayNext = useCallback(async () => {
    if (!contextMenu) return;
    const ids = contextMenu.trackIds;
    closeMenu();
    await run("playNext", () => trackActions.playNextTracks(trackApi, ids));
  }, [contextMenu, closeMenu, run]);

  const handleAnalyze = useCallback(async () => {
    if (!contextMenu) return;
    const ids = contextMenu.trackIds;
    closeMenu();
    await run("analyze", () => analysisApi.analyzeTracks(ids, true));
  }, [contextMenu, closeMenu, run]);

  const handleFindSimilar = useCallback(() => {
    if (!contextMenu) return;
    // 明示的な「Find similar」なので Similar タブへフォーカスする (#151)
    setSimilarBase(contextMenu.primary.trackId, { focus: true });
    closeMenu();
  }, [contextMenu, setSimilarBase, closeMenu]);

  const handleConvert = useCallback(() => {
    if (!contextMenu) return;
    onConvert(contextMenu.trackIds);
    closeMenu();
  }, [contextMenu, onConvert, closeMenu]);

  const handleConvertReplace = useCallback(() => {
    if (!contextMenu) return;
    onConvert(contextMenu.trackIds, "replace");
    closeMenu();
  }, [contextMenu, onConvert, closeMenu]);

  // Finder / エクスプローラで表示（単曲メニューのときのみ有効）。
  const handleReveal = useCallback(async () => {
    const path = contextMenu?.primary.locationPath;
    if (!path) return;
    closeMenu();
    await run("reveal", () => libraryApi.revealInFileManager(path));
  }, [contextMenu, closeMenu, run]);

  // 削除対象はメニューの操作対象 (trackIds) と揃える。
  // アルバムのカバーから開いた場合はアルバム全曲が対象になる。
  const handleDelete = useCallback(() => {
    if (!contextMenu) return;
    setDeleteTargets(ctxTargetTracks().map((t) => t.trackId));
    closeMenu();
  }, [contextMenu, ctxTargetTracks, closeMenu]);

  // 編集対象も trackIds に揃える (単曲メニューなら 1 曲、アルバムのカバーからなら全曲)。
  const handleGetInfo = useCallback(() => {
    if (!contextMenu) return;
    onEditTrack(ctxTargetTracks());
    closeMenu();
  }, [contextMenu, ctxTargetTracks, onEditTrack, closeMenu]);

  const handleAddToPlaylist = useCallback(
    async (playlistId: number) => {
      if (!contextMenu) return;
      const ids = contextMenu.trackIds;
      closeMenu();
      await run("addToPlaylist", async () => {
        await trackActions.addTracksToPlaylist(trackApi, playlists, playlistId, ids);
        pushRecentPlaylist(playlistId);
        onTracksChanged();
        // 成功は操作履歴の記録のトーストで知らせる (戻せないときも要約を出す。#126)。
      });
    },
    [contextMenu, pushRecentPlaylist, onTracksChanged, closeMenu, pushToast, playlists, run],
  );

  const handleRemoveFromPlaylist = useCallback(async () => {
    if (!contextMenu || viewMode !== "playlist" || selectedPlaylistId === null) return;
    const ids = contextMenu.trackIds;
    closeMenu();
    await run("removeFromPlaylist", async () => {
      // アルバムのカバーから開いた場合は全曲を 1 回の呼び出し (1 トランザクション) で外す。
      await playlistsApi.removeTracksFromPlaylist(selectedPlaylistId, ids);
      onTracksChanged();
      // 成功は操作履歴の記録のトーストで知らせる (戻せないときも要約を出す。#126)。
    });
  }, [contextMenu, viewMode, selectedPlaylistId, onTracksChanged, closeMenu, pushToast, run]);

  const handleApplyAddTag = useCallback(async () => {
    const tag = newTag.trim();
    const ids = addTagTargetIds;
    setAddTagTargetIds(null);
    if (!tag || !ids || ids.length === 0) return;
    setNewTag("");
    await run("addTag", async () => {
      const warning = await trackActions.addGenreTagToTracks(libraryApi, ids, tag);
      onTracksChanged();
      if (warning) pushToast("error", warning);
    });
  }, [newTag, addTagTargetIds, onTracksChanged, run, pushToast]);

  // ---- 展開した曲一覧の選択・キーボード (docs/ui-spec.md 3.10) ----
  // キーボードのフォーカス (カード / 展開中のアルバムの曲)。フォーカスリングはキー操作のあとだけ出す。
  const [focus, setFocus] = useState<AlbumFocus | null>(null);
  const [ringVisible, setRingVisible] = useState(false);
  // 曲の範囲選択 (Shift) の起点 (アルバム内の番号)。
  const anchorRef = useRef<number | null>(null);
  const [titleEdit, setTitleEdit] = useState<TitleEditState | null>(null);
  const expandedTracks = expanded ? knownTracks(expanded.item) : null;

  useEffect(() => {
    setFocus(null);
    anchorRef.current = null;
  }, [listKey]);
  // 展開を閉じたら (クリック・別のアルバムを開いた)、曲のカーソルは閉じたアルバムのカードへ戻す。
  const lastExpandedIndexRef = useRef<number | null>(null);
  if (expanded) lastExpandedIndexRef.current = expanded.index;
  const expandedKey = expanded?.key ?? null;
  useEffect(() => {
    anchorRef.current = null;
    setTitleEdit(null);
    setFocus((f) => {
      if (f?.kind !== "track") return f;
      const idx = lastExpandedIndexRef.current;
      return idx === null ? null : { kind: "card", index: idx };
    });
  }, [expandedKey]);

  // 編集中に展開行がスクロールで画面外へ出て入力欄ごと外れたら、編集の状態も片付ける
  // (戻ってきたときに空の編集欄が開き直らないように)。一度表示されてから外れたときだけ。
  const expandRowShown =
    layout.expandRow >= 0 && rowVirtualizer.getVirtualItems().some((v) => v.index === layout.expandRow);
  const titleEditShownRef = useRef(false);
  useEffect(() => {
    if (!titleEdit) {
      titleEditShownRef.current = false;
    } else if (expandRowShown) {
      titleEditShownRef.current = true;
    } else if (titleEditShownRef.current) {
      titleEditShownRef.current = false;
      setTitleEdit(null);
    }
  }, [titleEdit, expandRowShown]);

  /// 展開中のアルバムの曲のうち選択中のもの (アルバムの曲順)。無ければ fallback の 1 曲。
  const albumSelection = useCallback(
    (ts: Track[], fallback: Track | undefined): Track[] => {
      const sel = ts.filter((t) => selectedTrackIds.has(t.trackId));
      return sel.length > 0 ? sel : fallback ? [fallback] : [];
    },
    [selectedTrackIds],
  );

  /// 曲の行のクリック / キー移動: 単一選択 (起点も移す) / Ctrl・Cmd で出し入れ / Shift で起点からの範囲。
  const selectTrackAt = useCallback(
    (ts: Track[], index: number, mods: { shift: boolean; additive: boolean }) => {
      const t = ts[index];
      if (!t) return;
      if (mods.shift) {
        const anchor = anchorRef.current ?? index;
        anchorRef.current = anchor;
        const base = mods.additive ? new Set(selectedTrackIds) : new Set<number>();
        for (const x of sliceRange(ts, anchor, index)) base.add(x.trackId);
        setSelectedTrackIds(base);
        return;
      }
      anchorRef.current = index;
      if (mods.additive) {
        const next = new Set(selectedTrackIds);
        if (next.has(t.trackId)) next.delete(t.trackId);
        else next.add(t.trackId);
        setSelectedTrackIds(next);
      } else {
        setSelectedTrackIds(new Set([t.trackId]));
      }
    },
    [selectedTrackIds, setSelectedTrackIds],
  );

  const handleTrackRowClick = useCallback(
    (e: React.MouseEvent, ts: Track[], index: number) => {
      setFocus({ kind: "track", index });
      setRingVisible(false);
      selectTrackAt(ts, index, { shift: e.shiftKey, additive: e.ctrlKey || e.metaKey });
    },
    [selectTrackAt],
  );

  const handleTrackContextMenu = useCallback(
    (e: React.MouseEvent, ts: Track[], albumKey: string, track: Track, index: number) => {
      e.preventDefault();
      e.stopPropagation();
      setFocus({ kind: "track", index });
      // 選択中の曲で開いたら選択中の曲 (このアルバムの曲) が対象。そうでなければその曲だけを選び直す。
      let targets: Track[];
      if (selectedTrackIds.has(track.trackId)) {
        targets = albumSelection(ts, track);
      } else {
        anchorRef.current = index;
        setSelectedTrackIds(new Set([track.trackId]));
        targets = [track];
      }
      openTrackMenuAt(e.clientX, e.clientY, ts, albumKey, targets, track);
    },
    [selectedTrackIds, albumSelection, setSelectedTrackIds, openTrackMenuAt],
  );

  /// 曲名を改行区切りでクリップボードへ (渡した順 = アルバムの曲順)。
  const copyTitles = useCallback(
    async (ts: Track[]) => {
      if (ts.length === 0) return;
      await run("copyTitle", async () => {
        await writeClipboardText(titlesClipboardText(ts));
        pushToast("success", copiedTitlesMessage(ts.length));
      });
    },
    [run, pushToast],
  );

  /// 曲名のインライン編集を確定する (Get Info と同じ update_track で DB とファイルのタグに書く)。
  /// 展開した曲一覧は曲名だけを編集するので、Tab / Shift+Tab は保存してその場に留まる。
  const submitTitleEdit = useCallback(
    async (edit: TitleEditState, track: Track, value: string, how: InlineSubmitHow) => {
      const current = { name: edit.saved ?? track.name };
      const result = parseInlineEdit("name", current, value);
      let ok = true;
      let saved = edit.saved;
      if (result.kind === "save") {
        const name = value;
        ok = await run("saveEdit", async () => {
          await libraryApi.updateTrack(track.trackId, result.edit);
          // 展開キャッシュにもすぐ反映する (取り直しは次に使うとき。レーティングと同じ)。
          for (const key of trackCache.keys()) {
            trackCache.update(key, (ts) =>
              ts.some((t) => t.trackId === track.trackId)
                ? ts.map((t) => (t.trackId === track.trackId ? { ...t, name } : t))
                : ts,
            );
          }
          onTracksChanged();
        });
        if (ok) saved = name;
      }
      if (how === "blur" || (ok && how === "enter")) {
        setTitleEdit((cur) => (cur && cur.trackId === edit.trackId ? null : cur));
        return ok;
      }
      if (!ok) return false;
      setTitleEdit({ ...edit, saved, seq: edit.seq + 1 });
      return true;
    },
    [run, trackCache, onTracksChanged],
  );

  const startTitleEdit = useCallback((track: Track) => {
    setContextMenu(null);
    setTitleEdit({ trackId: track.trackId, seq: 0 });
  }, []);

  // キー操作 (window の capture で受ける: App の Enter「選択した曲を再生」より先に取り、
  // カードの Enter が曲の再生に化けないよう止める)。受ける条件は曲の一覧と同じ isListKeyEvent に加えて、
  // capture で先に取るぶん、ほかのメニューやビューの外の要素のキーを奪わないよう acceptsAlbumKey で絞る。
  const cardElement = (index: number) =>
    parentRef.current?.querySelector<HTMLElement>(`[data-album-index="${index}"] .cb-card`) ?? null;
  const trackElement = (index: number) =>
    parentRef.current?.querySelector<HTMLElement>(`.cov-trk[data-track-index="${index}"]`) ?? null;

  const handleKey = (e: KeyboardEvent) => {
    if (contextMenu || useStore.getState().triageMode) return;
    const target = e.target as HTMLElement | null;
    const accepted = isListKeyEvent({
      targetTag: target?.tagName ?? null,
      targetEditable: target?.isContentEditable === true,
      modalOpen: document.querySelector(".modal-overlay") !== null,
    });
    if (!accepted || list.count === 0) return;
    const inScope = acceptsAlbumKey(e.key, {
      popupOpen: document.querySelector(POPUP_SELECTOR) !== null,
      inView: !!target && parentRef.current?.contains(target) === true,
      unfocused: !target || target === document.body || target === document.documentElement,
      interactive:
        !!target && typeof target.closest === "function" && target.closest(INTERACTIVE_SELECTOR) !== null,
    });
    if (!inScope) return;
    const cmd = e.ctrlKey || e.metaKey;
    const ts = expandedTracks ?? [];
    const trackFocus =
      focus?.kind === "track" && expanded && ts.length > 0
        ? Math.min(focus.index, ts.length - 1)
        : null;

    if (isAlbumNavKey(e.key) && !cmd && !e.altKey) {
      const vertical = e.key !== "ArrowLeft" && e.key !== "ArrowRight";
      // Shift は曲一覧の中の範囲選択だけ (Shift+← → はシーク、カードでは使わない)。
      if (e.shiftKey && !(trackFocus !== null && vertical)) return;
      e.preventDefault();
      const next = moveAlbumFocus(
        trackFocus !== null ? { kind: "track", index: trackFocus } : focus?.kind === "card" ? focus : null,
        e.key,
        {
          count: list.count,
          cols,
          expandedIndex: expanded?.index ?? null,
          expandedTrackCount: ts.length,
        },
      );
      if (!next) return;
      setFocus(next);
      setRingVisible(true);
      if (next.kind === "track") {
        selectTrackAt(ts, next.index, { shift: e.shiftKey, additive: false });
        if (!e.shiftKey) anchorRef.current = next.index;
      } else {
        anchorRef.current = null;
      }
      return;
    }

    const shortcut = listShortcutOf(e, (window.getSelection()?.toString() ?? "") !== "");
    if (shortcut && trackFocus !== null) {
      e.preventDefault();
      if (shortcut === "edit") startTitleEdit(ts[trackFocus]);
      else void copyTitles(albumSelection(ts, ts[trackFocus]));
      return;
    }
    if (cmd && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "a" && trackFocus !== null) {
      e.preventDefault();
      anchorRef.current = 0;
      setSelectedTrackIds(new Set(ts.map((t) => t.trackId)));
      return;
    }
    if (e.key === "Enter" && !cmd && !e.altKey && !e.shiftKey) {
      if (trackFocus !== null && expanded) {
        e.preventDefault();
        e.stopPropagation();
        void playAlbum(expanded.item, ts[trackFocus].trackId);
      } else if (focus?.kind === "card") {
        e.preventDefault();
        e.stopPropagation();
        const al = list.get(focus.index);
        if (al) toggleExpand(al, focus.index);
      }
      return;
    }
    if (e.key === "Escape" && trackFocus !== null && expanded) {
      e.preventDefault();
      e.stopPropagation();
      setFocus({ kind: "card", index: expanded.index });
      setRingVisible(true);
      return;
    }
    if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
      if (trackFocus !== null && expanded) {
        e.preventDefault();
        const t = ts[trackFocus];
        const r = trackElement(trackFocus)?.getBoundingClientRect();
        openTrackMenuAt(
          r ? r.left + 96 : 220,
          r ? r.bottom : 200,
          ts,
          expanded.key,
          selectedTrackIds.has(t.trackId) ? albumSelection(ts, t) : [t],
          t,
        );
      } else if (focus?.kind === "card") {
        const al = list.get(focus.index);
        if (!al) return;
        e.preventDefault();
        const r = cardElement(focus.index)?.getBoundingClientRect();
        void openAlbumMenuAt(r ? r.left + 24 : 220, r ? r.bottom - 24 : 200, al);
      }
      return;
    }
    if ((e.key === "Delete" || (e.metaKey && e.key === "Backspace")) && trackFocus !== null) {
      e.preventDefault();
      setDeleteTargets(albumSelection(ts, ts[trackFocus]).map((t) => t.trackId));
    }
  };
  // キーで動かしたフォーカスを見える位置へ (カードは行ごと、曲は行そのもの)。読み込んでいないカードへも動ける
  // (スクロールで取得が始まり、届いたらリングが出る)。
  useEffect(() => {
    if (!ringVisible || !focus) return;
    if (focus.kind === "card") {
      const row = layout.rowOfItem(focus.index);
      if (row >= 0) rowVirtualizer.scrollToIndex(row, { align: "auto" });
      return;
    }
    const el = trackElement(focus.index);
    if (el) el.scrollIntoView({ block: "nearest" });
    else if (layout.expandRow >= 0) rowVirtualizer.scrollToIndex(layout.expandRow, { align: "start" });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focus, ringVisible]);

  const handleKeyRef = useRef(handleKey);
  handleKeyRef.current = handleKey;
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => handleKeyRef.current(e);
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);

  const handleRemoveTag = useCallback(
    async (tag: string) => {
      if (!contextMenu) return;
      const ids = contextMenu.trackIds;
      closeMenu();
      await run("removeTag", async () => {
        const result = await libraryApi.removeGenreTag(ids, tag);
        onTracksChanged();
        const warning = trackActions.genreFileWriteFailureMessage(result);
        if (warning) pushToast("error", warning);
      });
    },
    [contextMenu, onTracksChanged, closeMenu, run, pushToast],
  );

  // メニュー表示用の派生値 (レーティングは最新の曲から引き直す: サーバ集約は展開キャッシュ、
  // メモリ上の一覧はストアの tracks)。
  const ctxPrimary = contextMenu
    ? ((trackCache.get(contextMenu.albumKey) ?? tracks).find(
        (t) => t.trackId === contextMenu.primary.trackId,
      ) ?? contextMenu.primary)
    : null;
  const activePlaylist =
    viewMode === "playlist" && selectedPlaylistId !== null
      ? playlists.find((p) => p.playlistId === selectedPlaylistId)
      : undefined;
  const targetPlaylists = playlists.filter((p) => !p.isFolder && !p.isSmart);
  const recentPlaylists = recentPlaylistIds
    .map((id) => targetPlaylists.find((p) => p.playlistId === id))
    .filter((p): p is Playlist => Boolean(p));
  const ctxGenreTags = ctxPrimary?.genre ? splitGenre(ctxPrimary.genre) : [];

  if (list.count === 0 && !loading) {
    return (
      <div className="cb-grid-wrap">
        <EmptyState />
      </div>
    );
  }

  const items = rowVirtualizer.getVirtualItems();

  return (
    <div className="cb-grid-wrap" ref={setParentRef} onClick={closeMenu}>
      <div style={{ height: `${rowVirtualizer.getTotalSize()}px`, position: "relative" }}>
        {items.map((vRow) => {
          const row = layout.rowAt(vRow.index);
          return (
            <div
              key={vRow.key}
              data-index={vRow.index}
              ref={rowVirtualizer.measureElement}
              style={{
                position: "absolute",
                top: 0,
                left: 0,
                width: "100%",
                transform: `translateY(${vRow.start}px)`,
              }}
            >
              {row.type === "grid" ? (
                <div
                  style={{
                    display: "grid",
                    // minmax(0,1fr): 列がコンテンツ最小幅で膨張する grid blowout を防ぐ
                    // （アルバム名ラベルの折り返さない CJK 文字で起きていた）。
                    gridTemplateColumns: `repeat(${cols}, minmax(0, 1fr))`,
                    gap: GAP,
                    padding: `0 ${PAD_X}px ${GAP}px`,
                  }}
                >
                  {Array.from({ length: row.end - row.start }, (_, j) => {
                    const index = row.start + j;
                    const al = list.get(index);
                    // 未取得のアルバムは同じ高さのプレースホルダ (届いても行がずれない)。
                    if (!al) {
                      return (
                        <PlaceholderCard
                          key={`ph:${index}`}
                          size={cardW}
                          lines={showSortLine ? 3 : 2}
                        />
                      );
                    }
                    const kt = knownTracks(al);
                    const allIn = kt ? kt.length > 0 && kt.every((t) => crateSet.has(t.trackId)) : false;
                    const isCurrent = kt ? kt.some((t) => currentTrackId === t.trackId) : false;
                    const isOpen = expanded?.key === al.key;
                    const sortLabel = showSortLine ? sortKeyLabel(al, sortField) : null;
                    const kbdFocus = ringVisible && focus?.kind === "card" && focus.index === index;
                    return (
                      <div
                        key={al.key}
                        className={"cb-cardwrap" + (kbdFocus ? " kbd-focus" : "")}
                        data-album-index={index}
                      >
                        <div
                          className={
                            "cb-card" +
                            (allIn ? " incrate" : "") +
                            (isCurrent ? " playing" : "") +
                            (isOpen ? " opened" : "")
                          }
                          style={{ background: artGradient(albumLabel(al.album)), height: cardW }}
                          onClick={() => {
                            setFocus({ kind: "card", index });
                            setRingVisible(false);
                            toggleExpand(al, index);
                          }}
                          onDoubleClick={() => playAlbum(al)}
                          onContextMenu={(e) => openAlbumMenu(e, al)}
                        >
                          <span className="glyph">{leadingGlyph(albumLabel(al.album))}</span>
                          <ArtworkImg path={al.coverPath} size={cardW} />
                          <span className="grad" />
                          <div className="kbtag">
                            {al.trackCount > 1 && (
                              <span title={`${al.trackCount} tracks`}>{al.trackCount}</span>
                            )}
                          </div>
                          <button
                            className="cov-play"
                            title="アルバムを再生"
                            onClick={(e) => {
                              e.stopPropagation();
                              playAlbum(al);
                            }}
                          >
                            <Icon name="play" size={20} fill="currentColor" stroke={0} />
                          </button>
                          {allIn ? (
                            <span
                              className="addbtn"
                              style={{ opacity: 1, transform: "none" }}
                              title="すべて Crate に追加済み"
                            >
                              <Icon name="check" size={17} />
                            </span>
                          ) : (
                            <button
                              className="addbtn"
                              title="アルバムを Crate に追加"
                              onClick={(e) => {
                                e.stopPropagation();
                                addAlbumToCrate(al);
                              }}
                            >
                              <Icon name="plus" size={17} />
                            </button>
                          )}
                          <span className="cov-chev" data-open={isOpen ? "1" : "0"}>
                            <Icon name="chevronD" size={15} />
                          </span>
                        </div>
                        <div
                          className="cov-meta"
                          onClick={() => {
                            setFocus({ kind: "card", index });
                            setRingVisible(false);
                            toggleExpand(al, index);
                          }}
                          onContextMenu={(e) => openAlbumMenu(e, al)}
                          title={
                            al.folderPath
                              ? `${albumLabel(al.album)} — ${al.folderPath}`
                              : al.albumArtist
                                ? `${albumLabel(al.album)} — ${al.albumArtist}`
                                : albumLabel(al.album)
                          }
                        >
                          <div className="cj">{albumLabel(al.album)}</div>
                          <div className="la">{albumSubtitle(al)}</div>
                          {showSortLine && <div className="ls cb-dim">{sortLabel ?? "—"}</div>}
                        </div>
                      </div>
                    );
                  })}
                </div>
              ) : (
                expanded && (
                  <AlbumExpansion
                    vm={expanded.item}
                    tracks={knownTracks(expanded.item)}
                    loadFailed={trackCache.isFailed(expanded.key)}
                    onRetry={() => void ensureTracks(expanded.item)}
                    crateSet={crateSet}
                    currentTrackId={currentTrackId}
                    onPlayTrack={(id) => playAlbum(expanded.item, id)}
                    onAddTrack={addToCrate}
                    onSetRating={(t, stars) => void applyRating([t.trackId], stars)}
                    onTrackContextMenu={(e, t, i) =>
                      handleTrackContextMenu(e, knownTracks(expanded.item) ?? [], expanded.key, t, i)
                    }
                    onTrackClick={(e, i) => handleTrackRowClick(e, knownTracks(expanded.item) ?? [], i)}
                    selectedIds={selectedTrackIds}
                    cursorIndex={focus?.kind === "track" ? focus.index : null}
                    ringVisible={ringVisible}
                    titleEdit={titleEdit}
                    onTitleSubmit={submitTitleEdit}
                    onTitleCancel={() => setTitleEdit(null)}
                    onClose={closeExpanded}
                  />
                )
              )}
            </div>
          );
        })}
      </div>
      {loading && <div className="cb-loading">Loading…</div>}
      {list.failed && (
        <div className="cb-list-retry">
          <LoadRetry message="一覧の一部を取得できませんでした" onRetry={list.retry} />
        </div>
      )}

      {contextMenu && ctxPrimary && (
        <TrackContextMenu
          x={contextMenu.x}
          y={contextMenu.y}
          headerLabel={contextMenu.headerLabel}
          ratingStars={ratingToStars(ctxPrimary.rating)}
          genreTags={ctxGenreTags}
          playlists={playlists}
          recentPlaylists={recentPlaylists}
          showRemoveFromPlaylist={
            // スマート / フォルダは所属を直接持たないので「外す」は出さない。
            !!activePlaylist && !activePlaylist.isSmart && !activePlaylist.isFolder
          }
          revealPath={
            // 「表示」は単曲メニューのみ。アルバム全体・ファイル欠損時は無効表示。
            contextMenu.trackIds.length === 1 && ctxPrimary.fileExists
              ? ctxPrimary.locationPath
              : null
          }
          relocateTrack={
            // 「ファイルの場所を指定…」も単曲メニューのみ。
            contextMenu.trackIds.length === 1 ? ctxPrimary : null
          }
          deleteCount={contextMenu.trackIds.length}
          onEditTitle={
            // 「曲名を編集」は展開した曲一覧の 1 曲から開いたときだけ (その行の曲名をインライン編集)。
            contextMenu.source === "track" && contextMenu.trackIds.length === 1
              ? () => startTitleEdit(contextMenu.primary)
              : null
          }
          onCopyTitle={() => {
            const ts = ctxTargetTracks();
            closeMenu();
            void copyTitles(ts);
          }}
          onClose={closeMenu}
          onPlay={() => {
            void playTracks(contextMenu.tracks, contextMenu.primary.trackId);
            closeMenu();
          }}
          onSetRating={handleSetRating}
          onAddToCrate={handleAddToCrate}
          onPlayNext={handlePlayNext}
          onEnqueue={handleEnqueue}
          onAnalyze={handleAnalyze}
          onFindSimilar={handleFindSimilar}
          onConvert={handleConvert}
          onConvertReplace={handleConvertReplace}
          onGetInfo={handleGetInfo}
          onRemoveFromPlaylist={handleRemoveFromPlaylist}
          onReveal={() => void handleReveal()}
          onDelete={handleDelete}
          onAddToPlaylist={handleAddToPlaylist}
          onAddTag={() => setAddTagTargetIds(contextMenu.trackIds)}
          onRemoveTag={handleRemoveTag}
        />
      )}

      {deleteTargets && (
        <DeleteTracksDialog
          trackIds={deleteTargets}
          onClose={() => setDeleteTargets(null)}
          onDeleted={() => {
            // アルバム展開のキャッシュに消えた曲が残らないよう捨てる。
            trackCache.reset();
            onTracksChanged();
          }}
        />
      )}

      {addTagTargetIds && (
        <AddGenreTagDialog
          value={newTag}
          onChange={setNewTag}
          onSubmit={() => void handleApplyAddTag()}
          onClose={() => setAddTagTargetIds(null)}
        />
      )}
    </div>
  );
}

interface AlbumExpansionProps {
  vm: AlbumVM;
  tracks: Track[] | null;
  /// 曲の取得に失敗している (tracks が null のとき、再試行の表示に切り替える)。
  loadFailed: boolean;
  onRetry: () => void;
  crateSet: Set<number>;
  currentTrackId: number | null;
  onPlayTrack: (trackId: number) => void;
  onAddTrack: (track: Track) => void;
  onSetRating: (track: Track, stars: number) => void;
  onTrackContextMenu: (e: React.MouseEvent, track: Track, index: number) => void;
  onTrackClick: (e: React.MouseEvent, index: number) => void;
  selectedIds: ReadonlySet<number>;
  /// キーボードのカーソルがある曲 (アルバム内の番号)。
  cursorIndex: number | null;
  ringVisible: boolean;
  titleEdit: TitleEditState | null;
  onTitleSubmit: (
    edit: TitleEditState,
    track: Track,
    value: string,
    how: InlineSubmitHow,
  ) => Promise<boolean>;
  onTitleCancel: () => void;
  onClose: () => void;
}

function AlbumExpansion({
  vm,
  tracks,
  loadFailed,
  onRetry,
  crateSet,
  currentTrackId,
  onPlayTrack,
  onAddTrack,
  onSetRating,
  onTrackContextMenu,
  onTrackClick,
  selectedIds,
  cursorIndex,
  ringVisible,
  titleEdit,
  onTitleSubmit,
  onTitleCancel,
  onClose,
}: AlbumExpansionProps) {
  const analysisByTrack = useStore((s) => s.analysisByTrack);
  // サーバ集約のアルバムは曲を遅延取得中の場合がある。
  if (!tracks) {
    return (
      <div style={{ padding: `0 ${PAD_X}px ${GAP}px` }}>
        <div className="cov-exp">
          {loadFailed ? (
            <LoadRetry message="曲を取得できませんでした" onRetry={onRetry} />
          ) : (
            <div className="cb-loading">Loading…</div>
          )}
        </div>
      </div>
    );
  }
  const totalMs = tracks.reduce((s, t) => s + (t.totalTimeMs ?? 0), 0);
  return (
    // ラッパの padding で行間を確保する（margin だと getBoundingClientRect の
    // 計測高さに含まれず、仮想行が重なってしまうため）。
    <div style={{ padding: `0 ${PAD_X}px ${GAP}px` }}>
      <div className="cov-exp">
      <div className="cov-exp-head">
        <div className="cov-exp-title">
          <span className="t">{albumLabel(vm.album)}</span>
          <span className="s" title={vm.folderPath ?? undefined}>
            {[albumSubtitle(vm), `${tracks.length} tracks`, totalMs > 0 ? formatTotalTime(totalMs) : ""]
              .filter(Boolean)
              .join(" · ")}
          </span>
        </div>
        <button className="cov-exp-close" title="Collapse" onClick={onClose}>
          <Icon name="chevronD" size={16} style={{ transform: "rotate(180deg)" }} />
        </button>
      </div>
      <div className="cov-trks">
        {tracks.map((t, i) => {
          const isIn = crateSet.has(t.trackId);
          const isCurrent = currentTrackId === t.trackId;
          const showArtist = (t.artist || "") !== vm.albumArtist && !!t.artist;
          // 実効 BPM (タグ ?? 解析値)。解析値は薄く表示する。
          const b = effectiveBpm(t, analysisByTrack.get(t.trackId));
          const stars = ratingToStars(t.rating);
          return (
            <CovTrackRow
              key={`${t.trackId}-${i}`}
              track={t}
              index={i}
              isCurrent={isCurrent}
              inCrate={isIn}
              showArtist={showArtist}
              time={formatTrackTime(t.totalTimeMs)}
              onPlay={() => onPlayTrack(t.trackId)}
              onContextMenu={(e) => onTrackContextMenu(e, t, i)}
              onClick={(e) => onTrackClick(e, i)}
              selected={selectedIds.has(t.trackId)}
              focused={ringVisible && cursorIndex === i}
              titleEditor={
                titleEdit && titleEdit.trackId === t.trackId ? (
                  <InlineEditInput
                    key={`${t.trackId}:${titleEdit.seq}`}
                    initial={titleEdit.saved ?? t.name ?? ""}
                    ariaLabel="曲名"
                    onSubmit={(value, how) => onTitleSubmit(titleEdit, t, value, how)}
                    onCancel={onTitleCancel}
                  />
                ) : undefined
              }
              onAddToCrate={() => onAddTrack(t)}
              extra={
                <>
                  {b ? (
                    <span
                      className="bpm cb-fmono"
                      style={{ color: bpmColor(b.value), opacity: b.fromAnalysis ? 0.6 : undefined }}
                      title={b.fromAnalysis ? ANALYZED_BPM_TITLE : undefined}
                    >
                      {b.value}
                    </span>
                  ) : null}
                  {/* 未評価は行ホバー時だけ出す (全行に空の星が並ぶとうるさいため)。
                      ダブルクリックが行の再生に化けないよう止める。 */}
                  <span
                    className={"rt" + (stars > 0 ? "" : " empty")}
                    title="レーティング (左半分クリックで半星 / 同じ値で解除)"
                    onDoubleClick={(e) => e.stopPropagation()}
                  >
                    <Stars value={stars} size={12} onSet={(n) => onSetRating(t, n)} />
                  </span>
                </>
              }
            />
          );
        })}
      </div>
      </div>
    </div>
  );
}
