import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { readImage } from "@tauri-apps/plugin-clipboard-manager";
import * as libraryApi from "../api/library";
import { newActivityGroup } from "../api/activity";
import * as analysisApi from "../api/analysis";
import { Icon, Stars } from "./Icon";
import { ratingToStars, starsToRating } from "../lib/rating";
import { artworkUrl } from "./Cover";
import { GenreTagInput } from "./GenreTagInput";
import { artGradient, leadingGlyph } from "../lib/art";
import { useStore } from "../store/useStore";
import type { Track, TrackEdit } from "../types";
import { formatTagStr } from "../types";
import {
  ALL_CAMELOT_KEYS,
  formatKey,
  fileKeyCamelot,
  noKeyOverrideLabel,
} from "../lib/keyNotation";
import { KeyChip } from "./KeyChip";
import { joinGenre, splitGenre } from "../lib/genre";
import { genreFileWriteFailureMessage } from "../lib/trackActions";
import { formatTrackTime } from "../lib/format";


function formatDate(iso: string | null | undefined): string {
  if (!iso) return "—";
  // 保存形式は ISO 文字列。日付＋時刻の頭だけ見せる。
  return iso.replace("T", " ").replace("Z", "").slice(0, 16);
}

function fileKind(path: string | null | undefined, trackType: string | null | undefined): string {
  const ext = path?.split(".").pop();
  if (ext && ext.length <= 5) return ext.toUpperCase();
  return trackType || "—";
}

interface TrackEditorProps {
  /// 編集対象。1 曲なら通常編集、複数なら一括編集 (触ったフィールドのみ全曲へ適用)。
  tracks: Track[];
  onClose: () => void;
  onSaved: () => void;
}

function parseInt2(v: string): number | null {
  const trimmed = v.trim();
  if (!trimmed) return null;
  const n = parseInt(trimmed, 10);
  return Number.isFinite(n) ? n : null;
}

/// 大きい Uint8Array を安全に base64 化する (引数スプレッドのスタック溢れを避ける)。
function toBase64(bytes: Uint8Array): string {
  let bin = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    bin += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(bin);
}

export function TrackEditor({ tracks, onClose, onSaved }: TrackEditorProps) {
  const single = tracks.length === 1;
  const trackIds = useMemo(() => tracks.map((t) => t.trackId), [tracks]);
  const pushToast = useStore((s) => s.pushToast);
  const bumpArtworkEpoch = useStore((s) => s.bumpArtworkEpoch);
  const analysisByTrack = useStore((s) => s.analysisByTrack);
  const patchAnalyses = useStore((s) => s.patchAnalyses);
  const keyNotation = useStore((s) => s.keyNotation);
  // 最初のテキスト入力への ref（初期フォーカス用）
  const firstInputRef = useRef<HTMLInputElement>(null);

  // 各フィールドの共通値と「混在しているか」を求める。
  const initial = useMemo(() => {
    const str = (g: (t: Track) => string | null | undefined) => {
      const vals = tracks.map((t) => g(t) ?? "");
      const same = vals.every((v) => v === vals[0]);
      return { value: same ? vals[0] : "", mixed: !same };
    };
    const num = (g: (t: Track) => number | null | undefined) => {
      const vals = tracks.map((t) => (g(t) != null ? String(g(t)) : ""));
      const same = vals.every((v) => v === vals[0]);
      return { value: same ? vals[0] : "", mixed: !same };
    };
    const ratingVals = tracks.map((t) => t.rating ?? 0);
    // Key の手動上書き (#172)。解析行があればそちら (tracks から合成済みで最新) を優先。
    const keyUserVals = tracks.map((t) => {
      const a = analysisByTrack.get(t.trackId);
      return (a ? a.keyCamelotUser : t.keyCamelotUser)?.trim() || "";
    });
    const compVals = tracks.map((t) => t.compilation);
    return {
      compilation: {
        value: compVals.every((v) => v === compVals[0]) ? compVals[0] : false,
        mixed: !compVals.every((v) => v === compVals[0]),
      },
      name: str((t) => t.name),
      artist: str((t) => t.artist),
      albumArtist: str((t) => t.albumArtist),
      album: str((t) => t.album),
      composer: str((t) => t.composer),
      genre: str((t) => t.genre),
      comments: str((t) => t.comments),
      sortName: str((t) => t.sortName),
      sortArtist: str((t) => t.sortArtist),
      sortAlbum: str((t) => t.sortAlbum),
      sortAlbumArtist: str((t) => t.sortAlbumArtist),
      year: num((t) => t.year),
      bpm: num((t) => t.bpm),
      trackNumber: num((t) => t.trackNumber),
      trackCount: num((t) => t.trackCount),
      discNumber: num((t) => t.discNumber),
      discCount: num((t) => t.discCount),
      rating: {
        value: ratingVals.every((v) => v === ratingVals[0]) ? ratingVals[0] : 0,
        mixed: !ratingVals.every((v) => v === ratingVals[0]),
      },
      keyUser: {
        value: keyUserVals.every((v) => v === keyUserVals[0]) ? keyUserVals[0] : "",
        mixed: !keyUserVals.every((v) => v === keyUserVals[0]),
      },
    };
    // analysisByTrack は開いた時点の値で初期化すれば十分 (編集中の再解析で form を揺らさない)。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tracks]);

  const [form, setForm] = useState(() => ({
    name: initial.name.value,
    artist: initial.artist.value,
    albumArtist: initial.albumArtist.value,
    album: initial.album.value,
    composer: initial.composer.value,
    genre: initial.genre.value,
    comments: initial.comments.value,
    sortName: initial.sortName.value,
    sortArtist: initial.sortArtist.value,
    sortAlbum: initial.sortAlbum.value,
    sortAlbumArtist: initial.sortAlbumArtist.value,
    year: initial.year.value,
    bpm: initial.bpm.value,
    trackNumber: initial.trackNumber.value,
    trackCount: initial.trackCount.value,
    discNumber: initial.discNumber.value,
    discCount: initial.discCount.value,
    rating: initial.rating.value,
    compilation: initial.compilation.value,
    keyUser: initial.keyUser.value,
  }));
  const [dirty, setDirty] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [artVersion, setArtVersion] = useState(0);
  const [artMsg, setArtMsg] = useState("");
  const [genreSuggestions, setGenreSuggestions] = useState<string[]>([]);
  // first-class Tags (Genre とは独立)。表示は `mood:dreamy` / free は `bridge`。
  // 複数曲時は共通タグ (intersection) のみ初期表示し、保存時は差分を merge add/remove。
  const [tagList, setTagList] = useState<string[]>([]);
  const [initialTagList, setInitialTagList] = useState<string[]>([]);
  const [tagSuggestions, setTagSuggestions] = useState<string[]>([]);
  const [tagsMixed, setTagsMixed] = useState(false);

  // 補完用に既知のジャンルタグを多い順で取得。
  useEffect(() => {
    libraryApi
      .getAllGenreTags()
      .then((tags) => setGenreSuggestions(tags.map((t) => t.tag)))
      .catch(() => setGenreSuggestions([]));
  }, []);

  // first-class Tags の補完候補 + 対象曲の現在タグ (共通集合)。
  useEffect(() => {
    let alive = true;
    libraryApi
      .getAllTags()
      .then((tags) => {
        if (!alive) return;
        setTagSuggestions(tags.map((t) => formatTagStr(t.namespace, t.value)));
      })
      .catch(() => {
        if (alive) setTagSuggestions([]);
      });

    (async () => {
      try {
        const perTrack = await Promise.all(
          trackIds.map((id) =>
            libraryApi
              .getTrackTags(id)
              .then((tags) =>
                tags.map((t) => formatTagStr(t.namespace, t.value)),
              ),
          ),
        );
        if (!alive) return;
        if (perTrack.length === 0) {
          setTagList([]);
          setInitialTagList([]);
          setTagsMixed(false);
          return;
        }
        // intersection (大小無視で共通、表示は最初の曲の表記を優先)
        const lowerSets = perTrack.map(
          (list) => new Set(list.map((t) => t.toLowerCase())),
        );
        const common = perTrack[0].filter((t) =>
          lowerSets.every((s) => s.has(t.toLowerCase())),
        );
        const allSame =
          perTrack.length === 1 ||
          perTrack.every(
            (list) =>
              list.length === common.length &&
              list.every((t) =>
                common.some((c) => c.toLowerCase() === t.toLowerCase()),
              ),
          );
        setTagList(common);
        setInitialTagList(common);
        setTagsMixed(!allSame);
        setDirty((d) => {
          const n = new Set(d);
          n.delete("tags");
          return n;
        });
      } catch {
        if (!alive) return;
        setTagList([]);
        setInitialTagList([]);
        setTagsMixed(false);
      }
    })();

    return () => {
      alive = false;
    };
  }, [trackIds]);

  // 初期フォーカス: ダイアログが開いたら最初の入力欄へ。
  useEffect(() => {
    firstInputRef.current?.focus();
  }, []);

  // すべての「閉じる」操作はここを通す。dirty なら確認ダイアログを挟む。
  const requestClose = useCallback(() => {
    if (busy) return;
    if (dirty.size > 0) {
      if (!window.confirm("変更を破棄して閉じますか？")) return;
    }
    onClose();
  }, [busy, dirty, onClose]);

  // handleSave を ref に持つことで、keydown リスナーが常に最新版を参照できるようにする。
  const handleSaveRef = useRef<() => void>(() => {});

  // Esc で閉じる / Enter で保存（textarea・select・IME 変換中は除外）。
  // ジャンルのタグ入力など、子要素が Enter を消費するものは stopPropagation で
  // ここに届かないようにしてある（GenreTagInput 参照）。
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        requestClose();
        return;
      }
      const tag = (e.target as HTMLElement)?.tagName;
      if (
        e.key === "Enter" &&
        !e.isComposing &&
        (e as KeyboardEvent & { keyCode: number }).keyCode !== 229 &&
        tag !== "TEXTAREA" &&
        tag !== "SELECT" &&
        // 折りたたみの見出し (読みの欄) は Enter で開閉する。
        tag !== "SUMMARY"
      ) {
        e.preventDefault();
        handleSaveRef.current();
      }
    };
    document.addEventListener("keydown", handleKeyDown);
    return () => document.removeEventListener("keydown", handleKeyDown);
  }, [requestClose]);

  const update = useCallback(
    <K extends keyof typeof form>(key: K, value: (typeof form)[K]) => {
      setForm((f) => ({ ...f, [key]: value }));
      setDirty((d) => {
        const n = new Set(d);
        n.add(key as string);
        return n;
      });
    },
    [],
  );

  const ph = (mixed: boolean) => (mixed && !dirty.size ? "— 複数の値 —" : undefined);

  // 読みの欄を最初から開くか (どれかに値がある・混在している)。開閉はその後ユーザーに任せる。
  const [hasSortValue] = useState(() =>
    (["sortName", "sortArtist", "sortAlbum", "sortAlbumArtist"] as const).some(
      (k) => initial[k].value !== "" || initial[k].mixed,
    ),
  );

  // 単曲の曲名を空にして保存させない (一覧で "(unknown)" になり探せなくなる)。
  const nameEmpty = single && dirty.has("name") && form.name.trim() === "";

  const handleSave = useCallback(async () => {
    if (busy) return;
    if (nameEmpty) {
      setError("曲名を入力してください");
      firstInputRef.current?.focus();
      return;
    }
    setBusy(true);
    setError("");
    try {
      const e: TrackEdit = {};
      if (dirty.has("name")) e.name = form.name;
      if (dirty.has("artist")) e.artist = form.artist;
      if (dirty.has("albumArtist")) e.albumArtist = form.albumArtist;
      if (dirty.has("album")) e.album = form.album;
      if (dirty.has("composer")) e.composer = form.composer;
      // genre は単一曲のみ全置換（並び替え/編集をそのまま反映）。複数曲は保存ループ後に
      // add/remove の差分適用にして各曲の既存ジャンルを上書きしない（= 一括編集は「追加」挙動）。
      if (single && dirty.has("genre")) e.genre = form.genre;
      if (dirty.has("comments")) e.comments = form.comments;
      // 並べ替え用の読み (#156)。空 = 未設定に戻す (表示値で並べる)。
      if (dirty.has("sortName")) e.sortName = form.sortName;
      if (dirty.has("sortArtist")) e.sortArtist = form.sortArtist;
      if (dirty.has("sortAlbum")) e.sortAlbum = form.sortAlbum;
      if (dirty.has("sortAlbumArtist")) e.sortAlbumArtist = form.sortAlbumArtist;
      if (dirty.has("year")) e.year = parseInt2(form.year);
      if (dirty.has("bpm")) e.bpm = parseInt2(form.bpm);
      if (dirty.has("trackNumber")) e.trackNumber = parseInt2(form.trackNumber);
      if (dirty.has("trackCount")) e.trackCount = parseInt2(form.trackCount);
      if (dirty.has("discNumber")) e.discNumber = parseInt2(form.discNumber);
      if (dirty.has("discCount")) e.discCount = parseInt2(form.discCount);
      if (dirty.has("rating")) e.rating = form.rating;
      if (dirty.has("compilation")) e.compilation = form.compilation;
      // 空 = 上書き解除 (ファイルのキー、無ければ解析値へ戻す)。
      if (dirty.has("keyUser")) e.keyCamelotUser = form.keyUser || null;

      // 1 回の保存で呼ぶコマンドは同じ group にして、操作履歴では 1 件にまとめる (#126)。
      const group = newActivityGroup();
      await libraryApi.updateTracks(trackIds, e, group);
      // 複数曲のジャンルは初期セットとの差分を add/remove で各曲にマージ（既存タグを保持）。
      if (!single && dirty.has("genre")) {
        const splitTags = splitGenre;
        const eqi = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
        const before = splitTags(initial.genre.value);
        const after = splitTags(form.genre);
        const added = after.filter((t) => !before.some((x) => eqi(x, t)));
        const removed = before.filter((t) => !after.some((x) => eqi(x, t)));
        // 追加・削除をまとめて 1 回で適用する (1 曲につきファイルの書き込みは 1 回)。
        if (added.length > 0 || removed.length > 0) {
          const result = await libraryApi.editGenreTags(trackIds, added, removed, group);
          const warning = genreFileWriteFailureMessage(result);
          if (warning) pushToast("error", warning);
        }
      }
      // first-class Tags: 初期共通集合との差分を merge add/remove (他曲固有タグは消さない)。
      if (dirty.has("tags")) {
        const eqi = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
        const added = tagList.filter((t) => !initialTagList.some((x) => eqi(x, t)));
        const removed = initialTagList.filter((t) => !tagList.some((x) => eqi(x, t)));
        for (const tag of added) await libraryApi.addTrackTags(trackIds, tag, group);
        for (const tag of removed) await libraryApi.removeTrackTags(trackIds, tag, group);
      }
      // Key 上書きは解析結果マップ (表示・Lint・Similar の実効キー) に合成されるので、
      // 編集した曲だけ引き直して差し替える (全曲を取り直さない。#294)。
      if (dirty.has("keyUser")) {
        try {
          patchAnalyses(trackIds, await analysisApi.getAnalysesForTracks(trackIds));
        } catch (err) {
          console.error("Failed to reload analyses:", err);
        }
      }
      // 成功は操作履歴の記録のトーストで知らせる (戻せないときも要約を出す。#126)。
      onSaved();
      onClose();
    } catch (err) {
      const msg = `${err}`;
      setError(msg);
      pushToast("error", `保存に失敗しました: ${msg}`);
    } finally {
      setBusy(false);
    }
  }, [
    busy,
    nameEmpty,
    form,
    dirty,
    trackIds,
    single,
    initial,
    tagList,
    initialTagList,
    onSaved,
    onClose,
    pushToast,
    patchAnalyses,
  ]);

  // ref を最新の handleSave に追従させる（keydown リスナー用）。
  handleSaveRef.current = handleSave;

  const pasteArtwork = useCallback(async () => {
    setBusy(true);
    setArtMsg("");
    try {
      const img = await readImage();
      const { width, height } = await img.size();
      const rgba = await img.rgba();
      const canvas = document.createElement("canvas");
      canvas.width = width;
      canvas.height = height;
      const ctx = canvas.getContext("2d");
      if (!ctx) throw new Error("canvas unavailable");
      ctx.putImageData(new ImageData(new Uint8ClampedArray(rgba), width, height), 0, 0);
      const blob: Blob | null = await new Promise((res) => canvas.toBlob((b) => res(b), "image/png"));
      if (!blob) throw new Error("PNG encode failed");
      const buf = new Uint8Array(await blob.arrayBuffer());
      const n = await libraryApi.setArtworkFromData(trackIds, toBase64(buf));
      setArtVersion((v) => v + 1);
      bumpArtworkEpoch();
      setArtMsg(`${n} 曲に設定しました`);
      onSaved();
    } catch (e) {
      setArtMsg(`クリップボードから画像を取得できませんでした (${e})`);
    } finally {
      setBusy(false);
    }
  }, [trackIds, onSaved, bumpArtworkEpoch]);

  const chooseArtwork = useCallback(async () => {
    const path = await open({
      multiple: false,
      filters: [{ name: "画像", extensions: ["png", "jpg", "jpeg", "webp"] }],
    });
    if (typeof path !== "string") return;
    setBusy(true);
    setArtMsg("");
    try {
      const n = await libraryApi.setArtworkFromFile(trackIds, path);
      setArtVersion((v) => v + 1);
      bumpArtworkEpoch();
      setArtMsg(`${n} 曲に設定しました`);
      onSaved();
    } catch (e) {
      setArtMsg(`設定に失敗しました (${e})`);
    } finally {
      setBusy(false);
    }
  }, [trackIds, onSaved, bumpArtworkEpoch]);

  const removeArtwork = useCallback(async () => {
    if (!window.confirm("選択中の曲のアートワークを削除します。よろしいですか？")) return;
    setBusy(true);
    setArtMsg("");
    try {
      const n = await libraryApi.removeArtwork(trackIds);
      setArtVersion((v) => v + 1);
      bumpArtworkEpoch();
      setArtMsg(`${n} 曲から削除しました`);
      onSaved();
    } catch (e) {
      setArtMsg(`削除に失敗しました (${e})`);
    } finally {
      setBusy(false);
    }
  }, [trackIds, onSaved, bumpArtworkEpoch]);

  // 単曲のときだけ現在のジャケットをプレビュー (?v= でキャッシュバスト)。
  // プレビュー枠は 88px なので縮小サムネイルで足りる。
  const baseArt = single ? artworkUrl(tracks[0].locationPath, 88) : null;
  const artUrl = baseArt
    ? `${baseArt}${baseArt.includes("?") ? "&" : "?"}v=${artVersion}`
    : null;
  // アートワークが無い / 読めない曲は壊れ画像を出さず、頭文字のプレースホルダに倒す。
  const [artFailedUrl, setArtFailedUrl] = useState<string | null>(null);
  const showArt = artUrl != null && artFailedUrl !== artUrl;
  const seed = single ? tracks[0].album : "multi";
  // 単曲時に Key 欄の横へ出すファイルのキーと解析値 (上書きとは別に常に見せる)。
  const fileKey = single
    ? fileKeyCamelot(tracks[0], analysisByTrack.get(tracks[0].trackId))
    : null;
  const analyzedKey = single
    ? (analysisByTrack.get(tracks[0].trackId)?.keyCamelot ?? null)
    : null;
  const analyzedBpmRaw = single ? (analysisByTrack.get(tracks[0].trackId)?.bpm ?? null) : null;
  const analyzedBpm =
    analyzedBpmRaw != null && analyzedBpmRaw > 0 ? Math.round(analyzedBpmRaw) : null; // 一覧と同じ丸め
  const glyph = single ? tracks[0].name : `${tracks.length}`;

  return (
    <div className="modal-overlay" onClick={requestClose}>
      <div className="modal track-editor" onClick={(e) => e.stopPropagation()}>
        <div className="modal-header">
          <h2>
            <Icon name="info" size={16} />{" "}
            {single ? "曲の情報" : `${tracks.length} 曲を一括編集`}
          </h2>
          <button className="modal-close" onClick={requestClose} disabled={busy}>
            <Icon name="x" size={16} />
          </button>
        </div>

        <div className="modal-body track-editor-body">
          {/* Artwork */}
          <div style={{ display: "flex", gap: 14, alignItems: "center", marginBottom: 6 }}>
            <div
              style={{
                width: 88,
                height: 88,
                borderRadius: 10,
                flexShrink: 0,
                position: "relative",
                overflow: "hidden",
                background: artGradient(seed),
                display: "grid",
                placeItems: "center",
              }}
            >
              {showArt ? (
                <img
                  src={artUrl}
                  alt=""
                  style={{ width: "100%", height: "100%", objectFit: "cover" }}
                  onError={() => setArtFailedUrl(artUrl)}
                />
              ) : (
                <span
                  style={{
                    fontSize: 34,
                    fontWeight: 800,
                    color: "rgba(255,255,255,.92)",
                    textShadow: "0 2px 8px rgba(0,0,0,.35)",
                  }}
                >
                  {single ? leadingGlyph(glyph) : `×${tracks.length}`}
                </span>
              )}
            </div>
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                <button className="toolbar-btn" onClick={pasteArtwork} disabled={busy}>
                  <Icon name="layers" size={14} /> クリップボードから貼付
                </button>
                <button className="toolbar-btn" onClick={chooseArtwork} disabled={busy}>
                  <Icon name="filePlus" size={14} /> ファイルから…
                </button>
                <button className="toolbar-btn" onClick={removeArtwork} disabled={busy}>
                  <Icon name="trash" size={14} /> 削除
                </button>
              </div>
              {artMsg && <div style={{ fontSize: 12, color: "var(--mut)" }}>{artMsg}</div>}
              {!single && (
                <div style={{ fontSize: 12, color: "var(--mut)" }}>
                  アートワークは選択中の {tracks.length} 曲すべてに適用されます。
                </div>
              )}
            </div>
          </div>

          <Field label="曲名">
            {/* 初期フォーカスは最初の入力欄へ */}
            <input
              ref={firstInputRef}
              className="rip-input"
              value={form.name}
              placeholder={ph(initial.name.mixed)}
              onChange={(e) => update("name", e.target.value)}
            />
          </Field>
          <Field label="アーティスト">
            <input
              className="rip-input"
              value={form.artist}
              placeholder={ph(initial.artist.mixed)}
              onChange={(e) => update("artist", e.target.value)}
            />
          </Field>
          <Field label="アルバムアーティスト">
            <input
              className="rip-input"
              value={form.albumArtist}
              placeholder={ph(initial.albumArtist.mixed)}
              onChange={(e) => update("albumArtist", e.target.value)}
            />
          </Field>
          <Field label="アルバム">
            <input
              className="rip-input"
              value={form.album}
              placeholder={ph(initial.album.mixed)}
              onChange={(e) => update("album", e.target.value)}
            />
          </Field>
          <Field label="作曲者">
            <input
              className="rip-input"
              value={form.composer}
              placeholder={ph(initial.composer.mixed)}
              onChange={(e) => update("composer", e.target.value)}
            />
          </Field>
          <Field label="ジャンル">
            <GenreTagInput
              value={splitGenre(form.genre)}
              suggestions={genreSuggestions}
              placeholder={
                initial.genre.mixed && !dirty.has("genre")
                  ? "— 複数の値 — タグを足すと全曲へ適用"
                  : "タグを入力して Enter / 候補から選択"
              }
              onChange={(tags) => update("genre", joinGenre(tags))}
            />
          </Field>
          <Field label="タグ">
            <GenreTagInput
              value={tagList}
              suggestions={tagSuggestions}
              placeholder={
                tagsMixed && !dirty.has("tags")
                  ? "— 共通タグのみ表示 — 追加は全曲へ merge"
                  : "mood:dreamy や bridge を入力して Enter"
              }
              onChange={(next) => {
                setTagList(next);
                setDirty((d) => {
                  const n = new Set(d);
                  n.add("tags");
                  return n;
                });
              }}
            />
          </Field>

          <div className="track-editor-row">
            <Field label="年">
              <input
                className="rip-input"
                type="number"
                value={form.year}
                placeholder={ph(initial.year.mixed)}
                onChange={(e) => update("year", e.target.value)}
              />
            </Field>
            <Field label="BPM">
              <div className="track-editor-rating" style={{ padding: 0 }}>
                <input
                  className="rip-input"
                  style={{ flex: 1, minWidth: 0 }}
                  type="number"
                  value={form.bpm}
                  placeholder={ph(initial.bpm.mixed)}
                  onChange={(e) => update("bpm", e.target.value)}
                />
                {/* Key と同じく、タグとは別に解析値を常に見せる (E8)。 */}
                {single && (
                  <span
                    style={{ fontSize: 12, color: "var(--mut)", whiteSpace: "nowrap" }}
                    title="解析で求めた BPM（タグの BPM が空のときは一覧にこの値が出ます）"
                  >
                    解析値: {analyzedBpm ?? "—"}
                  </span>
                )}
              </div>
            </Field>
          </div>

          <Field label="キー">
            {/* ファイルのキーと解析値が並ぶと 1 行に収まらないことがあるので折り返す。 */}
            <div className="track-editor-rating" style={{ flexWrap: "wrap" }}>
              <select
                className="rip-input"
                value={
                  initial.keyUser.mixed && !dirty.has("keyUser") ? "__mixed__" : form.keyUser
                }
                onChange={(e) => update("keyUser", e.target.value)}
              >
                {initial.keyUser.mixed && !dirty.has("keyUser") && (
                  <option value="__mixed__" disabled>
                    — 複数の値 —
                  </option>
                )}
                <option value="">{noKeyOverrideLabel(tracks.length, fileKey)}</option>
                {ALL_CAMELOT_KEYS.map((k) => {
                  const label = formatKey(k, keyNotation) ?? k;
                  return (
                    <option key={k} value={k}>
                      {keyNotation === "camelot" ? label : `${label} (${k})`}
                    </option>
                  );
                })}
              </select>
              {fileKey && (
                <span style={{ fontSize: 12, color: "var(--mut)", whiteSpace: "nowrap" }}>
                  ファイル: <KeyChip camelot={fileKey} notation={keyNotation} />
                </span>
              )}
              {single && (
                <span style={{ fontSize: 12, color: "var(--mut)", whiteSpace: "nowrap" }}>
                  解析値:{" "}
                  {analyzedKey ? <KeyChip camelot={analyzedKey} notation={keyNotation} /> : "—"}
                </span>
              )}
            </div>
          </Field>

          <div className="track-editor-row">
            <Field label="曲番号">
              <input
                className="rip-input"
                type="number"
                value={form.trackNumber}
                placeholder={ph(initial.trackNumber.mixed)}
                onChange={(e) => update("trackNumber", e.target.value)}
              />
            </Field>
            <Field label="全曲数">
              <input
                className="rip-input"
                type="number"
                value={form.trackCount}
                placeholder={ph(initial.trackCount.mixed)}
                onChange={(e) => update("trackCount", e.target.value)}
              />
            </Field>
            <Field label="ディスク番号">
              <input
                className="rip-input"
                type="number"
                value={form.discNumber}
                placeholder={ph(initial.discNumber.mixed)}
                onChange={(e) => update("discNumber", e.target.value)}
              />
            </Field>
            <Field label="全ディスク数">
              <input
                className="rip-input"
                type="number"
                value={form.discCount}
                placeholder={ph(initial.discCount.mixed)}
                onChange={(e) => update("discCount", e.target.value)}
              />
            </Field>
          </div>

          <Field label="評価">
            <div className="track-editor-rating">
              <Stars
                value={ratingToStars(form.rating)}
                size={18}
                onSet={(n) => update("rating", starsToRating(n))}
              />
              <button
                type="button"
                className="track-editor-clear"
                onClick={() => update("rating", 0)}
              >
                クリア
              </button>
              {initial.rating.mixed && !dirty.has("rating") && (
                <span style={{ fontSize: 12, color: "var(--mut)" }}>(複数の値)</span>
              )}
            </div>
          </Field>

          <Field label="コンピレーション">
            <label className="te-check">
              <input
                type="checkbox"
                checked={form.compilation}
                ref={(el) => {
                  // 混在かつ未編集なら「不定」表示。
                  if (el) el.indeterminate = initial.compilation.mixed && !dirty.has("compilation");
                }}
                onChange={(e) => update("compilation", e.target.checked)}
              />
              <span>コンピレーション（アーティストが曲ごとに異なるアルバム）</span>
            </label>
          </Field>

          <Field label="コメント">
            <textarea
              className="rip-input"
              rows={4}
              value={form.comments}
              placeholder={ph(initial.comments.mixed)}
              onChange={(e) => update("comments", e.target.value)}
              style={{ resize: "vertical", fontFamily: "inherit" }}
            />
          </Field>

          {/* 並べ替え用の読み (#156)。値があるときは開いた状態で出す。 */}
          <details className="te-sort" open={hasSortValue}>
            <summary className="te-sort-title">並べ替え用の読み（Sort）</summary>
            <div className="te-sort-note">
              一覧はここに書いた読みで並びます。空なら曲名などをそのまま使い、かな・カタカナは五十音順に近く並びます。
              漢字の曲名は読みを入れるとその位置に並びます。
            </div>
            <Field label="曲名の読み">
              <input
                className="rip-input"
                value={form.sortName}
                placeholder={ph(initial.sortName.mixed) ?? sortPlaceholder(form.name)}
                onChange={(e) => update("sortName", e.target.value)}
              />
            </Field>
            <Field label="アーティストの読み">
              <input
                className="rip-input"
                value={form.sortArtist}
                placeholder={ph(initial.sortArtist.mixed) ?? sortPlaceholder(form.artist)}
                onChange={(e) => update("sortArtist", e.target.value)}
              />
            </Field>
            <Field label="アルバムアーティストの読み">
              <input
                className="rip-input"
                value={form.sortAlbumArtist}
                placeholder={
                  ph(initial.sortAlbumArtist.mixed) ?? sortPlaceholder(form.albumArtist)
                }
                onChange={(e) => update("sortAlbumArtist", e.target.value)}
              />
            </Field>
            <Field label="アルバムの読み">
              <input
                className="rip-input"
                value={form.sortAlbum}
                placeholder={ph(initial.sortAlbum.mixed) ?? sortPlaceholder(form.album)}
                onChange={(e) => update("sortAlbum", e.target.value)}
              />
            </Field>
          </details>

          {single && tracks[0].locationPath && (
            <Field label="ファイルの場所">
              <div className="track-editor-readonly">{tracks[0].locationPath}</div>
            </Field>
          )}

          {single && (
            <div className="te-info">
              <div className="te-info-title">
                <Icon name="info" size={13} /> 詳細情報
              </div>
              <div className="te-info-grid">
                <InfoCell k="形式" v={fileKind(tracks[0].locationPath, tracks[0].trackType)} />
                <InfoCell k="長さ" v={formatTrackTime(tracks[0].totalTimeMs) || "—"} />
                <InfoCell k="再生回数" v={String(tracks[0].playCount ?? 0)} />
                <InfoCell k="スキップ回数" v={String(tracks[0].skipCount ?? 0)} />
                <InfoCell k="追加日" v={formatDate(tracks[0].dateAdded)} />
                <InfoCell k="更新日" v={formatDate(tracks[0].dateModified)} />
                <InfoCell k="最終再生" v={formatDate(tracks[0].lastPlayed)} />
                <InfoCell
                  k="ファイル"
                  v={tracks[0].fileExists ? "存在します" : "見つかりません"}
                  warn={!tracks[0].fileExists}
                />
              </div>
            </div>
          )}

          {error && <div className="rip-error">{error}</div>}
        </div>
        <div className="modal-footer">
          <button className="toolbar-btn" onClick={requestClose} disabled={busy}>
            キャンセル
          </button>
          <button
            className="toolbar-btn primary"
            onClick={handleSave}
            disabled={busy || nameEmpty}
            title={nameEmpty ? "曲名を入力してください" : undefined}
          >
            {/* 保存中はスピナー相当のラベルに変更してボタンを無効化 */}
            {busy ? "保存中…" : single ? "保存" : `${tracks.length} 曲を保存`}
          </button>
        </div>
      </div>
    </div>
  );
}

/// 読みが空のときの説明 (並べ替えに使う元の値)。
function sortPlaceholder(display: string): string {
  return display.trim() ? `未設定（「${display.trim()}」で並べます）` : "未設定";
}

function Field({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <label className="track-editor-field">
      <span className="track-editor-label">{label}</span>
      {children}
    </label>
  );
}

function InfoCell({ k, v, warn }: { k: string; v: string; warn?: boolean }) {
  return (
    <div className="te-info-cell">
      <span className="te-info-k">{k}</span>
      <span className={"te-info-v" + (warn ? " warn" : "")}>{v}</span>
    </div>
  );
}
