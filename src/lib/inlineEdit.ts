// 曲の一覧のインライン編集 (F2 / 右クリック「曲名を編集」) の純ロジック。
// どの列を編集できるか、Tab / Shift+Tab の移動先、入力値の解釈 (保存する / しない / 不正)。
// tests/desktop/inlineEdit.test.ts で固定。配線は TrackTable / AlbumsView と components/InlineEditInput.tsx。

import type { FieldKey, Track, TrackEdit } from "../types";

/**
 * インライン編集できる列。曲名 (先頭の固定セル) と、Get Info と同じ保存経路 (`update_track`) で
 * そのまま書ける単純な文字列・数値のタグだけ。評価・ジャンル (タグの集合。専用の編集がある)・
 * 時間・再生回数・日付・解析値・技術情報は対象外。
 */
export type InlineEditColumn = "name" | "artist" | "album" | "albumArtist" | "year" | "trackNumber" | "bpm";

/** 一覧の列 (FieldKey) のうち編集できるもの。 */
const EDITABLE_FIELDS: ReadonlySet<FieldKey> = new Set<FieldKey>([
  "artist",
  "album",
  "albumArtist",
  "year",
  "trackNumber",
  "bpm",
]);

const NUMERIC: ReadonlySet<InlineEditColumn> = new Set<InlineEditColumn>(["year", "trackNumber", "bpm"]);

export function isNumericColumn(col: InlineEditColumn): boolean {
  return NUMERIC.has(col);
}

/** 列が編集できるか。 */
export function isEditableField(field: FieldKey): field is FieldKey & InlineEditColumn {
  return EDITABLE_FIELDS.has(field);
}

/**
 * 表示中の列 (表示順) から、インライン編集で巡回する列を表示順で返す。曲名は常に先頭の固定セルなので
 * いつも最初に入る (F2 は曲名から始める)。
 */
export function editableColumns(fields: readonly FieldKey[]): InlineEditColumn[] {
  const out: InlineEditColumn[] = ["name"];
  for (const f of fields) {
    if (isEditableField(f) && !out.includes(f)) out.push(f);
  }
  return out;
}

/**
 * Tab (dir = 1) / Shift+Tab (dir = -1) の移動先の列。端の列では null (その列に留まる。折り返さない)。
 * current が巡回する列に無い (列を隠した) ときは、dir の向きの端の列から始める。
 */
export function nextEditableColumn(
  columns: readonly InlineEditColumn[],
  current: InlineEditColumn,
  dir: 1 | -1,
): InlineEditColumn | null {
  if (columns.length === 0) return null;
  const i = columns.indexOf(current);
  if (i < 0) return dir === 1 ? columns[0] : columns[columns.length - 1];
  const j = i + dir;
  return j >= 0 && j < columns.length ? columns[j] : null;
}

type EditableValues = Pick<Track, InlineEditColumn>;

/** 編集を始めるときに入力欄へ入れる値。BPM はタグの値 (解析値ではない)。 */
export function initialEditValue(track: Partial<EditableValues>, col: InlineEditColumn): string {
  const v = track[col];
  return v == null ? "" : String(v);
}

export type InlineEditResult =
  /** 保存しない (変わっていない / 曲名が空)。 */
  | { kind: "skip" }
  /** 入力が不正 (数値の列に数値以外)。保存せず、編集を続ける。 */
  | { kind: "invalid"; message: string }
  | { kind: "save"; edit: TrackEdit };

/**
 * 入力値を解釈する。
 * - 曲名: 空 (空白だけ) なら保存しない (一覧で "(unknown)" になり探せなくなるため。Get Info と同じ)。
 * - 文字列の列: そのまま保存する (空にすると消える)。
 * - 数値の列 (年・曲番号・BPM): 前後の空白を除いて、空なら消す (null)、0 以上の整数ならその値、
 *   それ以外は不正。
 * - 元の値と同じなら保存しない。
 */
export function parseInlineEdit(
  col: InlineEditColumn,
  original: Partial<EditableValues>,
  input: string,
): InlineEditResult {
  if (NUMERIC.has(col)) {
    const t = input.trim();
    let n: number | null;
    if (t === "") n = null;
    else if (/^\d+$/.test(t)) n = Number(t);
    else return { kind: "invalid", message: "数値を入力してください" };
    if ((original[col] ?? null) === n) return { kind: "skip" };
    return { kind: "save", edit: { [col]: n } };
  }
  if (col === "name" && input.trim() === "") return { kind: "skip" };
  if ((original[col] ?? "") === input) return { kind: "skip" };
  return { kind: "save", edit: { [col]: input } };
}

// ---- 入力欄のイベントの解釈 ----

/**
 * 入力欄の blur を確定 (保存して閉じる) として扱うか。
 * ウィンドウが非アクティブになっただけの blur (別のアプリへ切り替えた・別のウィンドウを押した。
 * このとき `document.hasFocus()` は false) では確定しない: 書きかけの値を保存せず、欄も閉じない
 * (ウィンドウへ戻ると同じ欄にフォーカスが戻り、続きを打てる)。
 * ウィンドウの中でフォーカスが移った blur (別の行のクリックなど) は確定する。
 */
export function shouldCommitOnBlur(documentHasFocus: boolean): boolean {
  return documentHasFocus;
}

/**
 * IME の変換に使われているキーか (変換の確定の Enter・取り消しの Esc を、編集の確定・取り消しにしない)。
 * WebKit (macOS) は変換を確定する Enter の keydown を isComposing = false で届けるので、keyCode 229 も見る。
 */
export function isImeKeyEvent(e: { isComposing?: boolean; keyCode?: number }): boolean {
  return e.isComposing === true || e.keyCode === 229;
}

// ---- 曲名のコピー ----

/** クリップボードに入れる文字列 (曲名を渡した順に改行でつなぐ。曲名が無い曲は空行)。 */
export function titlesClipboardText(tracks: readonly { name: string | null }[]): string {
  return tracks.map((t) => t.name ?? "").join("\n");
}

/** コピーできたときのトーストの文言。 */
export function copiedTitlesMessage(count: number): string {
  return count === 1 ? "曲名をコピーしました" : `${count} 曲の曲名をコピーしました`;
}
