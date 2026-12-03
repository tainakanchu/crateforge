# 曲のドラッグアウト (OS ファイルドラッグ) 設計メモ (2026-12)

- 位置づけ: デスクトップで **曲の行をドラッグしたときの挙動** の仕様。`docs/ui-spec.md` §3.1・§4.1 と
  ユーザーガイド (`website/src/content/docs/{,en/,zh-tw/}guide/`) はこのメモと矛盾してはならない。
  実装前の設計で、未実装。
- 目的: 曲をアプリの外へドラッグできるようにする。
  - エクスプローラー / Finder へ落とすと **ファイルがコピーされる** (移動は絶対にしない)。
  - Traktor のデッキなど、ファイルのドロップを受ける DJ ソフトへ落とすと曲が読み込まれる。
- 方式 (ユーザー決定「案 3」): **曲のドラッグはすべて 1 つの OS ドラッグ** にする。アプリ内のドロップ先
  (サイドバーのプレイリスト・Crate・プレイリストの手動並べ替えなど) も、同じ OS ドラッグを
  Tauri のネイティブ drag-drop イベントで受ける。HTML5 DnD (`draggable` / `dataTransfer`) で曲を運ぶ経路は廃止する。

---

## 1. 現状調査 (main = v0.23.1 + #276)

### 1.1 HTML5 DnD を使っている箇所

| 場所 | 運ぶもの | ドロップ先 / 用途 |
|---|---|---|
| `TrackTable.tsx` 行 (`handleRowDragStart`, `draggable={!editing}`) | 選択中の曲 (未選択の行なら その行) の trackId 列、表示順 (`selection.orderedSelection()`)。`TRACK_IDS_MIME` | サイドバーのプレイリスト (`Sidebar.handleTracksDrop`)、Crate (`RightRail.onCrateListDrop`)、手動順のプレイリスト内並べ替え (`usePlaylistReorder.dragOver/drop`) |
| `RightRail.tsx` Similar の行 (`onSimilarDragStart`) | 1 曲 (`SIMILAR_DRAG_MIME` = `TRACK_IDS_MIME`) | Crate、サイドバーのプレイリスト |
| `RightRail.tsx` Crate の行 (`onDragStart(i)`) | Crate 内の位置 (`application/x-crateforge-crate-reorder`) | Crate 内の並べ替え (`reorderCrate`) |
| `RightRail.tsx` Up Next の行 (`onQueueDragStart(i)`) | キュー内の位置 (ref のみ) | キュー内の並べ替え (drop 時に `moveQueueItem` 1 回) |
| `GenreTagInput.tsx` ジャンルチップ | チップの位置 | チップの並べ替え (曲ではない) |
| `InlineEditInput.tsx` | — | `onDragStart` で `preventDefault` (入力欄の文字をドラッグさせない) |

- TracksView / AlbumsView / ArtistsView / CovTrackRow にはドラッグが無い (本設計でも追加しない。§13 未決 Q5)。
- `ColumnPicker.tsx` と列ヘッダの並べ替え・列幅変更は既に PointerEvent ベース
  (コメント: 「webview の draggable は不安定 (ドラッグが始まらない / drop が落ちる)」)。
- ファイルの取り込みは `useFileDropImport.ts` が `getCurrentWebview().onDragDropEvent` (enter / over / drop / leave) を購読し、
  `DropImportOverlay` を出す。

### 1.2 Tauri の設定とネイティブ drag-drop の実装 (Tauri 2.11.2 / wry 0.55.1 のソースを読んだ結果)

`src-tauri/tauri.conf.json` に `dragDropEnabled` の指定は無い = **既定の `true`** (ネイティブの drag-drop ハンドラが有効)。
`tauri::webview` の doc コメントは「HTML5 DnD を Windows で使うにはこれを無効にする必要がある」と書いている。

| OS | wry の実装 | HTML5 DnD への影響 | イベントの `position` |
|---|---|---|---|
| Windows (WebView2) | WebView2 の子 HWND の `IDropTarget` を `RevokeDragDrop` → 自前のものに差し替える (`webview2/drag_drop.rs`)。`CF_HDROP` が無いデータ (= HTML5 のページ内ドラッグ) は無視 | **ページ内の dragover / drop が届かない** (Chromium の drop target が外されている) | `ScreenToClient(webview の HWND)` = **物理ピクセル**、webview 左上基準 |
| macOS (WKWebView) | `WryWebView` が `draggingEntered:` 等を上書き。Tauri のハンドラは常に `true` を返すので、WKWebView 本来の処理 (`super`) を呼ばない | **ページ内の dragover / drop が届かない可能性が高い** (要実機確認) | `draggingLocation` を webview の高さで上下反転しただけ = **ポイント (論理ピクセル)** |
| Linux (WebKitGTK) | GTK の `drag-motion` 等のシグナルを購読し、`false` を返して WebKit にも流す | 影響なし (HTML5 DnD が動く) | GTK ウィジェット座標 = **論理ピクセル** |

Tauri (`tauri-runtime-wry`) はどの OS でも `PhysicalPosition::new(x, y)` に包むだけで換算しない。
つまり **JS に届く `position` は「物理」と書かれていても、Windows だけが物理、macOS / Linux は論理**。

**帰結 (要ユーザー確認, §13 Q1)**: ソースから読む限り、いまの HTML5 による曲のドラッグ
(プレイリスト / Crate への追加、手動並べ替え、Crate・Up Next の並べ替え、ジャンルチップの並べ替え) は
**Linux でしか動いていない** はず。開発・確認が Linux 中心だったため気付かれなかった可能性がある。
案 3 は、この不具合も同時に解消する (曲のドラッグがすべてネイティブ drag-drop イベント経由になるため)。

`dragDropEnabled: false` にして HTML5 に揃える案は採らない。ファイルの取り込み (エクスプローラーからのドロップ) と、
本設計の「自分の OS ドラッグをアプリ内で受ける」経路の両方がネイティブ drag-drop イベントに依存しているため。

### 1.3 データ

- 曲のファイルは `tracks.location_path` (NULL あり: iTunes XML 由来の URL / ストリームなど) と `tracks.file_exists` (取り込み・
  ヘルスチェック時点の記録。いまの実在とは限らない)。
- 選択は trackId の集合。表示順の ID 列は `orderedSelection()` (同期。全 ID 列を先読みしていればそれ、無ければ読み込み済みの行順)。
- 「曲の情報を読み込む操作」の上限 `SELECTION_TRACKS_MAX = 1000` (`src/lib/selectionLimit.ts`)。

---

## 2. 決定事項の要約

1. OS ドラッグの開始は **`drag` クレート (CrabNebula, 2.1.1) を自前の Tauri コマンドから直接呼ぶ**。`tauri-plugin-drag` は使わない (§3)。
   Linux だけは URI のエンコードを直した自前の GTK 実装 (§3.3)。
2. 許可する操作は **コピーのみ** (Windows `DROPEFFECT_COPY` / macOS `NSDragOperationCopy` / GTK `GDK_ACTION_COPY`)。
   同じボリュームのエクスプローラーへのドロップでも移動にならない。Shift (移動の要求) やごみ箱へのドロップは「受け付けない」になる。
3. 曲の行のドラッグは **すべて OS ドラッグ** (TrackTable・Similar・Crate・Up Next)。HTML5 の `draggable` は外す。
4. アプリ内のドロップ先は **自己ドラッグセッション** + ネイティブ drag-drop イベント + `document.elementFromPoint` で判定し、
   ホバー中の表示 (挿入線・ハイライト) も出す (§6, §7)。
5. 自己ドラッグはファイル取り込みに回さない (オーバーレイも出さない)。外からのファイルドラッグの扱いは今と同じ。
6. 運ぶのは **ファイルが実在する曲だけ**、**1,000 曲まで**。アプリ内のドロップ先には、ファイルの無い曲も含めた trackId 列を渡す (§5)。
7. 曲以外のドラッグ (ジャンルチップ) は OS ドラッグにしない。HTML5 は Windows / macOS で動かないので PointerEvent 方式に移す (§8)。

---

## 3. OS ドラッグの開始手段

### 3.1 候補の比較

| | `tauri-plugin-drag` 2.1.1 | `drag` 2.1.1 を自前コマンドから | 全部自前 (windows-rs `DoDragDrop` / `NSDraggingSession` / GTK) |
|---|---|---|---|
| 対応 OS | Win / macOS / Linux (GTK) | 同左 | 自分で書く |
| コピーのみ | `options.mode: "copy"` (既定) | `Options { mode: DragMode::Copy }` | 自由 |
| ドラッグ画像 | PNG (base64) / ファイル | `Image::Raw(png)` / `Image::File` | 自由 |
| 終了の通知 | Channel に `Dropped` / `Cancel` + カーソル位置 | クロージャ (同) | 自由 |
| パスの出どころ | **JS が任意のパスを渡す** | Rust が DB から引く | Rust が DB から引く |
| 量 | プラグイン + JS パッケージ + capability | 100 行程度 | Windows だけで 300 行超 (IDataObject / IDropSource / 画像) |

### 3.2 選定: `drag` クレートを直接使う

- コピーのみ・画像・終了通知という必要な機能はすべて揃っている。中身を読んで確認した:
  - Windows: `SHCreateShellItemArrayFromIDLists` → `BHID_DataObject` で Shell のデータオブジェクトを作り (`CF_HDROP` を含む)、
    `DoDragDrop(.., DROPEFFECT_COPY, ..)`。`IDropSource` は Esc で取り消し、左ボタンが離れたらドロップ。**同期** (ドロップまで戻らない)。
  - macOS: ファイルごとに `NSURL` の `NSDraggingItem` を作り `beginDraggingSessionWithItems:event:source:`。
    `sourceOperationMaskForDraggingContext` が `Copy` を返す。**非同期** (すぐ戻り、終了は `draggingSession:endedAtPoint:operation:`)。
  - Linux: `drag_begin_with_coordinates` + `drag-data-get` で URI リスト。
- プラグインにしない理由:
  - JS から任意のパスを渡せるコマンドを公開したくない。パスは trackId から Rust が引く (往復も 1 回で済む)。
  - 開始前の処理 (実在確認・上限・二重開始の防止・ボタンが押されたままかの確認) と、開始の通知 (運んだパス一覧) を
    同じコマンドに入れたい (§5, §6)。
  - プラグインのコマンドも中で `run_on_main_thread` + `drag::start_drag` + Channel をしているだけなので、同じ形を自前で書けば足りる。
- クレートの気になる点と対処:
  - Windows の `dunce::canonicalize(f)?` は 1 つでもファイルが無いと全体がエラー → 事前に実在するものだけに絞る (§5)。
  - Windows の `get_file_data_object(..).unwrap()` は失敗すると panic → 呼び出しを `catch_unwind` で包み、エラーとして返す
    (release も `panic = "unwind"`)。
  - `ILCreateFromPathW` の PIDL を解放していない (ドラッグ 1 回ぶんのリーク。数 KB 程度で実害は小さい)。
  - Windows 用に `windows 0.52` / `windows-core 0.58` が依存に増える (ビルド時間・バイナリサイズ。許容)。
  - 問題が出たら `third_party/drag` に取り込んで直す (libdiscid と同じ置き方)。§13 R2。
- バージョンは `drag = "=2.1.1"` で固定する (挙動を読んで確かめた版)。

### 3.3 Linux: 自前の GTK 実装

`drag` の GTK 実装は URI を `format!("file://{}", path.display())` で作っており、**パーセントエンコードしない**。
空白・`#`・`%`・`?` を含むパス (曲名由来のファイル名では普通にある) が壊れる。
Linux だけは同じ流れ (`drag_source_set` → `drag_begin_with_coordinates` → `drag-data-get` で `set_uris`、
`drag-failed` / `drop-performed` で終了通知) を `glib::filename_to_uri` で書き直した 80 行程度の自前実装にする
(`drag` のコードは MIT / Apache-2.0。由来をコメントに残す)。Linux は優先度が低いので、手順の最後に回す (§11 Step 7)。

---

## 4. 全体の流れ

```
[JS] pointerdown (行) ─ 5px 動く ─▶ 運ぶ trackId 列を決める (表示順)
     ─▶ selfDrag.begin(ids)          … 自己ドラッグセッション開始 (phase = starting)
     ─▶ invoke("start_track_drag", { trackIds, image, onEvent: Channel })
[Rust] (ブロッキングスレッド) DB から location_path を 1 クエリで引く → 実在確認 → 上限
       ─▶ Channel: { kind: "started", paths, skipped } (0 件なら { kind: "notStarted", reason })
       ─▶ run_on_main_thread: ボタンが押されたままか確認 → drag::start_drag(.., Copy)
[OS]   ドラッグ中 … アプリの上なら webview の drag-drop イベント (enter / over / leave / drop)
[JS]   selfDrag がアクティブ & パスが一致 → アプリ内の処理 (ホバー表示 / ドロップ)
       そうでなければ従来のファイル取り込み
[Rust] 終了 ─▶ Channel: { kind: "ended", result: "dropped" | "cancel" }
[JS]   猶予 (500 ms) のあとセッションを閉じる (drop イベントが来たらその場で閉じる)
```

---

## 5. ペイロード (Rust コマンド `start_track_drag`)

新規 `src-tauri/src/commands/drag_out.rs` (+ 純粋ロジックは `src-tauri/src/drag_out.rs`)。

```rust
#[tauri::command]
async fn start_track_drag(
    app: AppHandle, window: Window,
    track_ids: Vec<i64>,           // 表示順。重複なし (JS 側で保証、Rust でも除く)
    image_png: Option<Vec<u8>>,    // §6.3。無ければ組み込みのアイコン
    on_event: Channel<DragOutEvent>,
) -> Result<(), String>

enum DragOutEvent {
    Started { paths: Vec<String>, skipped_missing: u32, skipped_no_file: u32 },
    NotStarted { reason: "tooMany" | "noFiles" | "buttonReleased" | "busy" | "error", message: Option<String> },
    Ended { result: "dropped" | "cancel" },
}
```

1. **上限**: `track_ids.len() > 1000` なら `NotStarted { tooMany }`。JS が先に `selectionTooLargeMessage(n, "ドラッグ")` で止めるので、
   Rust の判定は保険。
2. **パスを 1 回で引く**: `SELECT track_id, location_path, file_exists FROM tracks WHERE track_id IN (…)` (1,000 件なら 1 クエリ。
   既存の `get_tracks_by_ids` と同じ IN 句の組み立て)。結果を **引数の順** に並べ直す。
3. **除外**:
   - `location_path` が NULL / 空 / `file://` 以外の URL → `skipped_no_file` (ストリームなど、ファイルの無い曲)。
   - `file_exists = 0` → 確認せず `skipped_missing`。
   - それ以外は `Path::is_file()` で確認。偽なら `skipped_missing` (取り外したドライブ・マウントしていないボリュームもここ)。
     **DB の `file_exists` は書き換えない** (ドラッグは副作用を持たない)。
   - 確認全体に **1 秒の期限**。超えたら `NotStarted { error, "ファイルの確認に時間がかかっています…" }`
     (オフラインのネットワークドライブで 1 件ごとに数秒待たされる場合に、ボタンを押したまま固まらないように)。
   - 同じパスの重複は 1 つにする (同じ曲がプレイリストに 2 回ある場合など)。
4. 残りが 0 件 → `NotStarted { noFiles }` (§13 Q2)。
5. `Started` を送ってから、メインスレッドで:
   - **ボタンがまだ押されているか** を確かめる (Windows `GetAsyncKeyState(VK_LBUTTON)`、左右入れ替え設定は
     `GetSystemMetrics(SM_SWAPBUTTON)` を見る / macOS `NSEvent::pressedMouseButtons() & 1` / GTK はポインタの modifier)。
     離されていれば始めない (`NotStarted { buttonReleased }`)。Windows の `IDropSource` はボタンが離れていると即ドロップ扱いにするため、
     この確認が無いと「離したあとに、その位置へ勝手にドロップ」が起きる。
   - 二重開始の防止: `AtomicBool` (ドラッグ中なら `busy`)。
   - `drag::start_drag(&window, DragItem::Files(paths), Image::Raw(png), callback, Options { mode: Copy, skip_animatation_on_cancel_or_failure: true })`
     を `catch_unwind` で包んで呼ぶ。callback で `Ended` を送り、`AtomicBool` を戻す。
6. Windows では `start_drag` がドロップまで戻らないので、コマンドの `await` もそれまで終わらない (macOS / Linux はすぐ終わる)。
   JS はコマンドの完了ではなく Channel のメッセージで状態を進める。

**ファイルの中身は読まない。一時フォルダへのコピーもしない。** 運ぶのはパスだけで、コピーはドロップ先 (エクスプローラー等) が行う。

---

## 6. ジェスチャ (JS)

新規 `src/hooks/useTrackDragOut.ts`。行のコンテナに `onPointerDown` を付け、行からは `draggable` を外す
(`onDragStart` は `preventDefault` して、Chromium / WebKit の HTML5 ドラッグを始めさせない)。

### 6.1 手順

1. `pointerdown`: 次のときは何もしない (クリック・既存の操作に任せる)。
   - `button !== 0`、`pointerType === "touch"`、macOS の `Ctrl + クリック` (右クリック扱い)。
   - 対象が `input, textarea, select, button, a, [contenteditable], [data-no-track-drag]` の中
     (インライン編集の入力欄、★ のレーティングセル、Crate / Up Next の行ボタン、列幅のつまみなど。★ は `data-no-track-drag` を付ける)。
   - 自己ドラッグが進行中。
   条件を満たせば開始位置と「掴んだ行」(trackId・行番号) を覚え、`window` に `pointermove` / `pointerup` / `pointercancel` / `blur` を付ける。
   ここでは `preventDefault` しない (クリック・フォーカスを壊さない)。
2. `pointermove`: `(e.buttons & 1) === 0` なら中止 (`pointerup` を取りこぼした)。開始位置から **5 CSS px** 以上動いたらドラッグ開始
   (Windows の既定 `SM_CXDRAG` = 4px 相当)。リスナーを外し、§6.2 へ。
3. `pointerup` / `pointercancel` / `blur` / `Esc`: 中止。そのままクリックとして扱われる (既存の `onClick` が選択を行う)。

### 6.2 開始

- 運ぶ曲は今と同じ: 掴んだ行が選択中なら `selection.orderedSelection()` (表示順)、未選択なら その行だけにし、選択もその行へ移す。
  Similar / Crate / Up Next の行は その 1 曲。
- 1,000 曲を超えたら `selectionTooLargeMessage(n, "ドラッグ")` をトーストして始めない。
- `selfDrag.begin({ trackIds, source })` → `invoke("start_track_drag", …)`。`invoke` の前にセッションを立てる
  (OS の `enter` が `started` より先に届いても自己ドラッグと分かるように)。
- `NotStarted` を受けたらセッションを閉じ、理由に応じてトースト (`buttonReleased` / `busy` は黙る)。
- ドラッグ終了後 300 ms 以内の `click` は捨てる (環境によってドロップ後に `click` が届くことがあるため)。
- 既存の「ドラッグ中の行を薄くする」(`reorder.beginDrag` / `draggingIds`) は `begin` / 終了で同じように付け外しする。

### 6.3 ドラッグ画像

- 1 枚の小さな画像: アプリのアイコン + **曲数のバッジ**。曲ごとに描かない。
- JS で `canvas` (64 CSS px × `devicePixelRatio`) に描いて PNG にする。曲数ごとにキャッシュ (`Map<number, Uint8Array>`)。
  初回の描画は 1–2 ms、`toBlob` は数 ms。この間もボタンは押されたままなので問題ない。
- macOS は複数の `NSDraggingItem` に AppKit が件数バッジを付けるので、バッジ無しの画像を渡す (要実機確認, §12)。
- 描画に失敗したら `image_png: None` (Rust 側で `include_bytes!` の 32×32 アイコンを使う)。

---

## 7. 自己ドラッグセッションとイベントの振り分け

### 7.1 セッション (純粋ロジック `src/lib/selfDrag.ts`)

```ts
type SelfDragSession = {
  trackIds: number[];            // 表示順。アプリ内のドロップ先へはこれを渡す (ファイルの無い曲も含む)
  source: "tracks" | "similar" | "crate" | "queue";
  sourceIndex?: number;          // Crate / Up Next の並べ替え用
  paths: string[] | null;        // Started で埋まる
  phase: "starting" | "active" | "ending";
  startedAt: number;
};
```

| 入力 | 動作 |
|---|---|
| `begin` | `phase = starting`。既存のセッションがあれば捨てる |
| Channel `Started` | `paths` を入れ `phase = active` |
| Channel `NotStarted` | 閉じる |
| Channel `Ended` | `phase = ending`、**500 ms 後に閉じる** (Windows では `Ended` が `drop` イベントより先に JS に届きうる: wry の `Drop` はイベントループへ投げるだけで、`DoDragDrop` が戻る方が早い) |
| `starting` のまま 3 秒 | 閉じる (Rust が応答しない場合の保険) |
| 開始から 10 分 | 閉じる (取りこぼしの保険。正常なドラッグは `Ended` で閉じる) |

### 7.2 振り分け (`useNativeDragDrop` — `useFileDropImport` の購読をここへ移す)

`onDragDropEvent` の購読はアプリで 1 つにし、次の規則で振り分ける。

- **自己ドラッグか**: セッションがあり、かつ
  - `enter` / `drop` の `paths` がセッションの `paths` と一致する (件数とファイル名の集合で比べる。Windows は大文字小文字を無視、
    `\\?\` 接頭辞を除く)。`paths` がまだ無い (`starting`) ときは一致とみなす。
  - 一致しなければ外からのドラッグとみなしてセッションを閉じる (取りこぼしで残ったセッションが取り込みを妨げないように)。
- 自己ドラッグなら:
  - `enter` / `over`: 位置を覚えて、ホバー判定を `requestAnimationFrame` で 1 フレーム 1 回にまとめる (§7.3)。
  - `leave`: ホバー表示を消す。**セッションは閉じない** (ウィンドウの外へ出て戻ってくることがある)。
  - `drop`: その位置のドロップ先で処理し、セッションを閉じる。ドロップ先が無い場所なら何もしない (**取り込まない**)。
  - 取り込みのオーバーレイは出さない。
- 自己ドラッグでなければ従来どおり (`looksImportable` でオーバーレイ、`drop` で取り込み)。

Tauri は `drop` のパスを fs のスコープに追加する (`allow_file`)。自己ドロップでもライブラリのファイルが追加されるが、
アプリは既にそれらを読んでいるので実害は無い。

### 7.3 ドロップ先の判定

**座標の換算** (純粋関数 `dragPointToClient(pos, platform, devicePixelRatio)`):

| OS | `position` の単位 | CSS px への換算 |
|---|---|---|
| Windows | 物理ピクセル (webview 左上基準) | `÷ devicePixelRatio` (WebView2 の DPR = OS の倍率 × ページのズーム) |
| macOS | ポイント (webview 左上基準) | そのまま |
| Linux | GTK の論理座標 | そのまま |

OS は `navigator.userAgent` で見分ける (既存の `disc.ts` と同じ)。換算の誤りに早く気付けるよう、開発ビルドでは
ドラッグ開始時の `pointermove` の位置と最初の `enter` の位置を比べ、5 px 以上ずれていたら `console.warn` する
(OS ドラッグは webview の上で始まるので、最初の `enter` はほぼ開始位置に来る)。
Tauri が将来 macOS / Linux も物理ピクセルで返すように直した場合はこの警告で分かる (§13 R4)。

**判定**: `document.elementFromPoint(x, y)?.closest("[data-drop-kind]")` で要素を引き、`data-drop-kind` と付随する属性から
ドロップ先を決める (純粋関数 `resolveDropTarget(dataset)` で、テストできる形にする)。

| `data-drop-kind` | 付ける要素 | 受け付ける条件 | ホバー表示 | ドロップ |
|---|---|---|---|---|
| `playlist` (+ `data-playlist-id`) | サイドバーの通常プレイリストの行 | `canDropTracks(pl)` (通常のみ。表示中のプレイリスト自身は除く) | `dropTargetId` (`.dragover`) | `addTracksToPlaylist(id, trackIds)` + トースト (今と同じ) |
| `crate` | Crate のリスト全体 | 常に (source = crate のときは並べ替え) | `crateExternalOver` | Crate に無い曲を追加 (今の `onCrateListDrop` と同じ解決) |
| `crate-row` (+ `data-index`) | Crate の行 | source = crate | 並べ替えのプレビュー | `reorderCrate(from, to)` |
| `track-row` (+ `data-row-index`) | TrackTable の行 | `manualReorder` かつ source = tracks | 挿入線 (`dropIndex`。行の上半分なら手前、下半分なら後ろ。今と同じ規則) | `reorder.move(ids, at)` |
| `track-list` | TrackTable のスクロール領域 (行の無い下の余白) | 同上 | 末尾の挿入線 | 末尾へ |
| `queue-row` (+ `data-index`) | Up Next の行 | source = queue | 並べ替えのプレビュー | `moveQueueItem` (1 回) |

- 各コンポーネントは `useSelfDropTarget(kind, { accepts, onHover, onLeave, onDrop })` で処理を登録する (登録表 1 つ)。
  判定は DOM 属性、処理は登録表という分担にし、コンポーネントの外から state を触らない。
- ホバーの state は **ドロップ先 (またはプレイリスト ID・挿入位置) が変わったときだけ** 更新する (今の `usePlaylistReorder` と同じ)。
- **自動スクロール**: HTML5 のドラッグではブラウザが端でスクロールしていたが、OS ドラッグでは起きない。
  TrackTable と Crate / Up Next のリストでは、ホバー位置がスクロール領域の上下 40 px 以内にある間、
  `requestAnimationFrame` でスクロールする (端に近いほど速く。最後の `over` から 1 秒来なければ止める)。
  Windows / macOS はマウスが止まっていても `over` が定期的に届く。

---

## 8. 曲以外のドラッグ

- **ジャンルチップの並べ替え** (`GenreTagInput`): OS ドラッグにはしない (アプリの外へ出す意味が無い)。
  §1.2 のとおり HTML5 DnD は Windows / macOS で動かないので、`ColumnPicker` と同じ PointerEvent + pointer capture 方式に書き換える。
  本機能とは独立した修正だが、HTML5 DnD をアプリから無くすために同じ PR 群で行う (§11 Step 8)。
- `InlineEditInput` の `onDragStart` 抑止は残す (入力欄の文字選択のドラッグを止めるため)。
- 以後、アプリ内で HTML5 DnD (`draggable` / `onDrop`) を使わない。`tests/desktop` に「`src/` に `draggable` / `dataTransfer` が無い」
  ことを確かめる簡単な検査を置く (再発防止。`InlineEditInput` は除外)。

---

## 9. 性能

- ドラッグ開始: SQL 1 回 (IN 句 ≤ 1,000) + `is_file` ≤ 1,000 回 (ローカルディスクならキャッシュに乗って数 ms〜数十 ms)。
  ファイルの中身は読まない、一時コピーは作らない。Windows の `drag` は開始時に `canonicalize` をもう一度行う (同程度)。
- 画像は 1 枚 (数 KB)。曲数ごとにキャッシュ。
- `Started` のパス一覧は最大 1,000 件 (〜100 KB の JSON)。1 回だけ。
- `over` イベント: Tauri が 1 回ごとに JS へ送る (マウス移動ごと + 定期)。JS では位置を ref に書くだけにし、
  `elementFromPoint` とホバー判定は rAF で 1 フレーム 1 回。位置が変わっていなければ判定しない。
- 再描画はドロップ先・挿入位置が変わったときだけ。ドラッグ中の行の薄表示は開始と終了の 2 回。
- Windows では `DoDragDrop` の間メインスレッドが OLE のモーダルループに入る。メッセージは回るので UI・イベントは止まらない想定
  (要実機確認, §12)。再生は別スレッドなので影響しない。

---

## 10. 仕様への影響

### 10.1 `docs/ui-spec.md`

- §3.1 インタラクション「行のドラッグ」(現 223 行目) を書き換える。**仕様変更** として明記:
  - 行のドラッグは OS のファイルドラッグになる。エクスプローラー / Finder へ落とすと **コピー** (移動はしない)、
    ファイルのドロップを受けるアプリ (Traktor のデッキなど) へ落とすと そのアプリが読み込む。
  - アプリの外へ運ぶのはファイルが実在する曲だけ。ファイルの無い曲・ファイルでない曲は外へは運ばれない
    (アプリ内のプレイリスト / Crate への追加には含まれる)。外へドロップしたときに運べなかった曲があれば件数をトーストで知らせる。
  - **1,000 曲まで** (超える選択はドラッグを始めずトースト)。従来はプレイリストへのドラッグ追加に上限が無かった (**仕様変更**)。
    大量の追加は右クリック「プレイリストに追加」を使う (こちらは上限なし)。
  - ファイルが 1 つも無い選択はドラッグできない (§13 Q2 の決定次第。**仕様変更**)。
  - 行の上で 5 px 動かすとドラッグが始まる。入力欄・★・ボタンの上からは始まらない。
  - プレイリストへの追加・手動並べ替え・Crate への追加の挙動 (受け付ける先、挿入位置の規則、書き込みのまとめ方) は今と同じ。
    リストの上下端でホバーすると自動でスクロールする。
- §4.1「ファイル / フォルダの取り込み」に追記: アプリ自身の曲のドラッグをウィンドウに戻して落としても取り込まない
  (オーバーレイも出さない)。
- 右ペイン (Similar / Crate / Up Next) のドラッグは ui-spec に記述が無いので、§3.1 の近くに「曲の行のドラッグ (全ビュー共通)」として
  1 項にまとめて書く: Similar・Crate・Up Next の行も同じ OS ドラッグで、外へ運べる (**仕様変更**: 従来はアプリ内だけ)。
- §7.5「ドラッグ&ドロップでのプレイリスト追加・並び替えが未実装」は実装済みで古い記述なので消す (挙動の変更ではない)。

### 10.2 ユーザーガイド (ja / en / zh-tw の 3 言語とも)

| ページ | 箇所 | 変更 |
|---|---|---|
| `guide/customize.md` | 「行をサイドバーのプレイリストへドラッグ＆ドロップ」(ja 71 行目付近 / en 64 行目付近)、操作一覧表の「ドラッグ＆ドロップ」行 (ja 179 / en 172) | 外へのドラッグ (コピー / DJ ソフト) を追記。1,000 曲の上限、ファイルの無い曲の扱い |
| `guide/playback.md` | Up Next の並び替え (161)、Crate への追加 (187) | Crate / Up Next の行も外へドラッグできること |
| `guide/dj-analysis.md` | Similar 候補を Crate へドラッグ (84) | 外 (Traktor のデッキ) へもドラッグできること |
| `guide/import.md` | 「フォルダごと取り込む (… / ドラッグ＆ドロップ)」(41–44) | アプリ内の曲をドラッグして戻しても取り込まれないこと |
| (新規の節) `guide/playback.md` か `guide/customize.md` | 「曲をエクスプローラー / Finder / DJ ソフトへドラッグする」 | 常にコピーになる (Shift を押しても移動しない、ごみ箱へは落とせない)、Traktor のデッキへ落とすと読み込まれる |

CHANGELOG (ja / en) には「仕様変更」として、外へのドラッグの追加・1,000 曲の上限・ファイルの無い曲の扱いを別々の項目で書く
(一括修正の 1 行に埋めない)。Windows / macOS で HTML5 のドラッグが効いていなかった件 (§13 Q1 で確認できた場合) は「修正」として書く。

---

## 11. 実装手順

各 Step は単独でビルド・テストが通る単位。Step 1–5 で TrackTable の行が Windows / macOS で動くところまで行き、実機確認 (§12) を挟む。

| Step | 内容 | 主なファイル |
|---|---|---|
| 1 | Rust: パス解決 (`resolve_drag_paths(conn, ids) -> { paths, skipped_missing, skipped_no_file }`: 1 クエリ・順序保持・重複除去・URL 除外・期限付き実在確認) と単体テスト | `src-tauri/src/drag_out.rs`、`src-tauri/src/db/tracks.rs` (クエリ) |
| 2 | Rust: コマンド `start_track_drag` (Channel、上限、`AtomicBool`、ボタン確認、`run_on_main_thread`、`catch_unwind`)。`drag = "=2.1.1"` を Windows / macOS の依存に追加。組み込みアイコン | `src-tauri/src/commands/drag_out.rs`、`commands/mod.rs`、`lib.rs` (invoke_handler)、`Cargo.toml` |
| 3 | TS 純粋ロジック: `selfDrag.ts` (セッション状態機械、パスの一致判定)、`dragPointToClient`、`resolveDropTarget`、ドラッグしきい値の判定 | `src/lib/selfDrag.ts`、`src/lib/dragGeometry.ts`、`tests/desktop/selfDrag.test.ts`、`tests/desktop/dragGeometry.test.ts` |
| 4 | ネイティブ drag-drop の購読を 1 つにまとめ、自己ドラッグと取り込みに振り分ける。`useSelfDropTarget` の登録表と rAF のホバー判定・自動スクロール | `src/hooks/useNativeDragDrop.ts` (新規。`useFileDropImport` の購読部分を移す)、`src/hooks/useSelfDropTarget.ts`、`DropImportOverlay.tsx` |
| 5 | TrackTable: ジェスチャ (`useTrackDragOut`)、`draggable` を外す、ドラッグ画像、`track-row` / `track-list` のドロップ先 (並べ替え)。Sidebar: `playlist` のドロップ先に置き換え、HTML5 のハンドラを削除。`usePlaylistReorder` の `dragOver(e)` / `drop(e)` を位置ベース (`hoverAt(index)` / `dropAt()`) に変更 | `TrackTable.tsx`、`Sidebar.tsx`、`usePlaylistReorder.ts`、`src/lib/trackDrag.ts` (`TRACK_IDS_MIME` 系を削除。`moveIdsWithin` / `anchorsForDrop` は残す) |
| — | **Windows / macOS の実機確認** (§12 の 1–10)。ここで R1–R3 が出たら設計を見直す | — |
| 6 | RightRail: Similar / Crate / Up Next の行を OS ドラッグに。`crate` / `crate-row` / `queue-row` のドロップ先 | `RightRail.tsx` |
| 7 | Linux: 自前の GTK 実装 (URI エンコード) | `src-tauri/src/drag_out/gtk.rs` |
| 8 | ジャンルチップの並べ替えを PointerEvent 方式に。`draggable` / `dataTransfer` が `src/` に残っていないことの検査 | `GenreTagInput.tsx`、`tests/desktop/noHtml5Dnd.test.ts` |
| 9 | 仕様書・ユーザーガイド (3 言語)・CHANGELOG (§10) | `docs/ui-spec.md`、`website/src/content/docs/**` |

### 11.1 テストで固定する仕様の要点

`tests/desktop/` (node 環境・純粋ロジックのみ):

- `selfDrag.test.ts`
  - `begin` → `Started` → `enter`(一致) は自己ドラッグ / `enter`(不一致) は外部扱いでセッションが閉じる。
  - `starting` 中の `enter` は自己ドラッグ扱い。
  - `Ended` のあと 500 ms 以内の `drop` は自己ドラッグ、過ぎたら外部 (偽のタイマーで確認)。
  - `leave` でセッションは閉じない、`drop` で閉じる、`NotStarted` で閉じる、`starting` 3 秒・10 分の保険。
  - パスの一致: Windows は大文字小文字・`\\?\` を無視、件数違いは不一致。
- `dragGeometry.test.ts`
  - `dragPointToClient`: Windows は DPR (1 / 1.25 / 1.5 / 2) で割る、macOS / Linux はそのまま。
  - しきい値: 4 px は開始しない、5 px で開始 (斜めの距離)。
  - `resolveDropTarget`: 各 `data-drop-kind` と、受け付けない条件 (スマート / フォルダ / 表示中のプレイリスト、`manualReorder` でない一覧の行)。
  - 行の上半分 / 下半分 → 挿入位置 (今の規則を移したもの)。自動スクロールの速度 (端からの距離)。
- 既存の `moveIdsWithin` / `anchorsForDrop` のテストはそのまま (無ければ追加)。

Rust (`drag_out.rs` の `#[cfg(test)]`):

- 引数の順序を保つ、重複パスを 1 つにする、`location_path` NULL / URL は `skipped_no_file`、`file_exists = 0` は確認せず `skipped_missing`、
  実在しないパスは `skipped_missing`、1,001 件は `tooMany`。

---

## 12. 実機確認 (Linux 以外はここでは確かめられない)

ここ (CI・開発環境) で確かめられるのは Linux (WebKitGTK) とテストだけ。以下は Windows 11 と macOS の実機で行う。

| # | 手順 | 期待 | Win | mac | Linux |
|---|---|---|---|---|---|
| 1 | 1 曲をエクスプローラー / Finder の **ライブラリと同じボリューム** のフォルダへ | コピーされる。元ファイルは残る | ☐ | ☐ | ☐ |
| 2 | 同じことを **別のボリューム** へ | コピー | ☐ | ☐ | ☐ |
| 3 | 1 と同じで Shift (Win) / Cmd (mac) を押しながら | 受け付けない (禁止カーソル)。元ファイルは残る | ☐ | ☐ | — |
| 4 | ごみ箱 (デスクトップ / Dock) へ | 受け付けない | ☐ | ☐ | — |
| 5 | 別のフォルダにある曲を含む 50 曲を選んでエクスプローラーへ | 全部コピー (親フォルダが違う曲が混ざっても落ちない) | ☐ | ☐ | ☐ |
| 6 | Traktor のデッキ A へ 1 曲 | デッキに読み込まれる | ☐ | ☐ | — |
| 7 | Traktor のブラウザ (プレイリスト) へ複数曲 | 追加される (Traktor の仕様次第。記録だけ) | ☐ | ☐ | — |
| 8 | サイドバーの通常プレイリストへ | ホバーでハイライト、ドロップで追加・トースト。スマート / フォルダ / 表示中のプレイリストは受けない | ☐ | ☐ | ☐ |
| 9 | 手動順のプレイリストで並べ替え (上・下・末尾の余白、長いリストで上下端の自動スクロール) | 挿入線が追従し、ドロップ位置へ移動。書き込みは 1 回 | ☐ | ☐ | ☐ |
| 10 | Crate へ (一覧から / Similar から)、Crate 内の並べ替え、Up Next の並べ替え | 今と同じ結果 | ☐ | ☐ | ☐ |
| 11 | ドラッグ中に Esc | 何も起きない。挿入線・ハイライトが消える。次のクリックが普通に効く | ☐ | ☐ | ☐ |
| 12 | ウィンドウの外へ出してから戻ってプレイリストへ | 追加される (取り込みのオーバーレイは出ない) | ☐ | ☐ | ☐ |
| 13 | ウィンドウの外へ出して戻り、何も無い場所へドロップ | 何も起きない (取り込まれない) | ☐ | ☐ | ☐ |
| 14 | 表示倍率 150% (Win) / Retina (mac) / 外部モニタ (倍率違い) へウィンドウを移して 8・9 | ホバー位置とハイライト・挿入線がずれない | ☐ | ☐ | ☐ |
| 15 | エクスプローラーから音声ファイルをドロップ | 今と同じく取り込み | ☐ | ☐ | ☐ |
| 16 | ファイルの無い曲を含む選択を外へ | ある曲だけコピー、運べなかった件数のトースト | ☐ | ☐ | ☐ |
| 17 | 1,001 曲を選んでドラッグ | 始まらずトースト | ☐ | ☐ | ☐ |
| 18 | 素早いクリック・ダブルクリック・Ctrl/Shift クリック・★・インライン編集 (F2 中に別の行をドラッグ) | 今と同じ。ドラッグ後に押しっぱなし扱いにならない | ☐ | ☐ | ☐ |
| 19 | ドラッグ中に再生が続く・シークバーが動く | 止まらない | ☐ | ☐ | ☐ |
| 20 | 日本語・空白・`#`・`%` を含むファイル名 | 正しくコピーされる | ☐ | ☐ | ☐ |

---

## 13. リスク・未決事項

### ユーザーに決めてもらうこと

- **Q1. いまの HTML5 ドラッグは Windows / macOS で動いていますか。** ソースからは「Linux でしか動かない」と読める (§1.2)。
  動いていないなら CHANGELOG で「修正」と書く。動いているなら §1.2 の読みが違うので、Windows / macOS での受け方を見直す。
- **Q2. ファイルが 1 つも無い曲 (ファイルなし・URL の曲だけ) の選択をどうするか。** OS ドラッグはファイルが無いと始められない。
  案 A (推奨): ドラッグを始めず「ファイルが見つからない曲は外へドラッグできません。プレイリストへの追加は右クリックから」と
  トースト (アプリ内へのドラッグ追加ができなくなる = 仕様変更)。案 B: その場合だけ PointerEvent による アプリ内専用のドラッグにする
  (実装が 2 系統になる)。
- **Q3. 1,000 曲の上限をアプリ内へのドラッグ (プレイリスト追加) にも掛けてよいか。** 案 3 では外とアプリ内が同じドラッグなので分けられない。
  上限を上げる場合、macOS は曲ごとに `NSDraggingItem` を作るので数千件で重くなる。
- **Q4. Up Next の行も外へドラッグできるようにするか。** 「曲のドラッグはすべて OS ドラッグ」に従うなら対象 (本設計の既定)。
  キューの並べ替えだけに留めるなら、Up Next は PointerEvent 方式の並べ替えにする。
- **Q5. Albums / Artists / カード表示からのドラッグ (アルバムごと Traktor へ等) を加えるか。** 本設計では加えない (今もドラッグが無い)。

### リスク (実機で確かめるまで分からないこと)

- **R1. Windows の `DoDragDrop` 中に Tauri のイベントが JS に届くか。** wry の `IDropTarget` はイベントをイベントループへ投げるだけで、
  処理は OLE のモーダルループの中で回るメッセージに頼る。届かない場合、ホバー表示が出ず、`drop` もドラッグ終了後にまとめて届く。
  そのときは「ホバー表示なし・ドロップ位置だけで判定」に落とす (`drop` の位置は正しいので追加・並べ替え自体はできる)。
- **R2. `drag` クレートの Windows 実装。** 親フォルダの違うファイルを混ぜた Shell データオブジェクト (`BHID_DataObject`) が作れるか (§12-5)。
  作れない場合は panic → `catch_unwind` でエラーになるので、`third_party/drag` に取り込んで `CF_HDROP` だけの自前 `IDataObject` に直す。
- **R3. Traktor がコピーのみ (`DROPEFFECT_COPY`) のドラッグを受けるか。** エクスプローラーからのドラッグは COPY | MOVE | LINK を許可しているので、
  Traktor が LINK だけを求めていると受け付けない。その場合は COPY | LINK を許可する (エクスプローラーへは Alt を押さない限りコピーのまま。
  `drag` はどちらか 1 つしか指定できないので fork が要る)。
- **R4. 座標の単位。** §1.2 の表は wry 0.55.1 のソースから読んだもの。Tauri / wry の更新で変わりうる。開発ビルドの警告 (§7.3) と
  §12-14 で確認する。`Cargo.lock` の wry を上げるときはこのメモを見直す。
- **R5. ドラッグ後の WebView2 のマウス状態。** `DoDragDrop` がマウスを捕まえるので、WebView2 が `mouseup` を受け取らず
  「押したまま」と思い込むことがある。症状が出たら、`Ended` の後に JS 側のジェスチャ状態を必ず戻し、`buttons === 0` の `pointermove` を
  「離した」とみなす。それでも残るなら Rust から webview の HWND へ `WM_LBUTTONUP` を送る。
- **R6. macOS の非同期開始。** `invoke` がメインスレッドに届くまでにボタンが離されると、合成した `LeftMouseDragged` イベントで始めた
  セッションがすぐ終わるか、残る。§5 の「ボタンが押されたままか」の確認で防ぐ。
- **R7. ネットワークドライブ。** 実在確認に 1 秒の期限を付けたが、1 件目の `is_file` 自体が 1 秒以上戻らないと期限も効かない
  (同期の stat は中断できない)。その場合は確認をワーカースレッドで行い、期限で見切って `NotStarted` を返す (スレッドは放置)。
- **R8. ドラッグ画像。** Windows の `InitializeFromBitmap` は位置 (0, 0) を基準にするのでカーソルが画像の左上に付く。気になるなら fork で
  `ptOffset` を画像の中央にする。macOS の件数バッジの重複 (§6.3) も見た目だけの問題。
