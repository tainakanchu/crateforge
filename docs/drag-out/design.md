# 曲のドラッグアウト (OS ファイルドラッグ) 設計メモ (2026-12)

- 位置づけ: **設計メモ** (2026-12 に実装済み。§16)。仕様ではない。仕様は `docs/ui-spec.md` とユーザーガイド
  (`website/src/content/docs/{,en/,zh-tw/}guide/`) で、実装と **同じ変更 (PR)** でそちらを書き換えた (§10)。
  食い違ったら ui-spec が正。
- スパイク (Step 0) は Windows 11 実機で実施した。結果と、それで決めたことは §12.5「スパイク結果」。
- 2026-12 にレビュー (敵対的レビュー) を受けて改訂した。指摘と対応は §15「レビュー反映」。
- 目的: 曲をアプリの外へドラッグできるようにする。
  - エクスプローラー / Finder へ落とすと **ファイルがコピーされる** (移動は絶対にしない)。
  - Traktor のデッキなど、ファイルのドロップを受ける DJ ソフトへ落とすと曲が読み込まれる。
- 方式 (ユーザー決定「案 3」): **曲のドラッグはすべて 1 つの OS ドラッグ** にする。アプリ内のドロップ先
  (サイドバーのプレイリスト・Crate・プレイリストの手動並べ替えなど) も、同じ OS ドラッグを
  Tauri のネイティブ drag-drop イベントで受ける。HTML5 DnD (`draggable` / `dataTransfer`) で曲を運ぶ経路は廃止する。
  例外はローカルのファイルを 1 曲も持たない選択だけで、OS ドラッグを始められないので PointerEvent によるアプリ内だけの
  ドラッグにする (§6.4)。
- **実装の前に Step 0 (使い捨てのスパイク) を行い、Windows / macOS の実機で前提を確かめる** (§12)。
  §3.3 のスレッドの置き方と §3.4 の許可する操作 (effect mask) はスパイクの結果で確定した (§12.5: Windows はメッセージ専用ウィンドウ、
  マスクはコピーのみ)。macOS は実機が無く、スパイクは行っていない (上流の実装に近い形で入れ、未確認として残す)。

---

## 1. 現状調査 (main = v0.23.1 + #276)

### 1.1 HTML5 DnD を使っている箇所

| 場所 | 運ぶもの | ドロップ先 / 用途 |
|---|---|---|
| `TrackTable.tsx` 行 (`handleRowDragStart`, `draggable={!editing}`) | 選択中の曲 (未選択の行なら その行) の trackId 列、表示順 (`selection.orderedSelection()`)。`TRACK_IDS_MIME` | サイドバーのプレイリスト (`Sidebar.handleTracksDrop`)、Crate (`RightRail.onCrateListDrop`)、手動順のプレイリスト内並べ替え (`usePlaylistReorder.dragOver/drop`) |
| `RightRail.tsx` Similar の行 (`onSimilarDragStart`) | 1 曲 (`SIMILAR_DRAG_MIME` = `TRACK_IDS_MIME`) | Crate、サイドバーのプレイリスト |
| `RightRail.tsx` Crate の行 (`onDragStart(i)`) | Crate 内の位置 (`application/x-crateforge-crate-reorder`) | Crate 内の並べ替え。**`dragover` のたびに `reorderCrate(from, i)` を呼ぶ (ライブで確定。Esc でも戻らない)** |
| `RightRail.tsx` Up Next の行 (`onQueueDragStart(i)`) | キュー内の位置 (ref のみ) | キュー内の並べ替え (ドラッグ中は表示だけ動かし、drop 時に `moveQueueItem` 1 回) |
| `GenreTagInput.tsx` ジャンルチップ | チップの位置 | チップの並べ替え (曲ではない) |
| `InlineEditInput.tsx` | — | `onDragStart` で `preventDefault` (入力欄の文字をドラッグさせない) |
| `Cover.tsx` | — | `<img draggable={false}>` (画像のゴーストドラッグを出さない。DnD の利用ではない) |

- TracksView / AlbumsView / ArtistsView / CovTrackRow にはドラッグが無い。**2026-12 の決定 (ユーザー)**: Albums 表示の展開した曲の行と、
  Artists のアルバム展開の曲の行 (どちらも `CovTrackRow`) も同じ OS ドラッグにする (外へもアプリ内のドロップ先へも)。
  アルバムのカード・アーティストのカードごとのドラッグは範囲外 (今後の課題。§14 Q5)。
- `ColumnPicker.tsx` と列ヘッダの並べ替え・列幅変更は既に PointerEvent ベース
  (コメント: 「webview の draggable は不安定 (ドラッグが始まらない / drop が落ちる)」)。
- ファイルの取り込みは `useFileDropImport.ts` が `getCurrentWebview().onDragDropEvent` (enter / over / drop / leave) を購読し、
  `DropImportOverlay` を出す。
- ui-spec §3.1 (223 行目) は「行のドラッグ: … サイドバーのプレイリスト / Crate へ追加。… 行の間へドロップで並べ替え」を
  **仕様として** 定めている (§7.5 の「未実装」は古い記述)。

### 1.2 Tauri / wry / tao の実装 (Tauri 2.11.2 / tauri-runtime-wry 2.11.2 / wry 0.55.1 / tao 0.35.3 のソースで確認)

`src-tauri/tauri.conf.json` に `dragDropEnabled` の指定は無い = **既定の `true`** (ネイティブの drag-drop ハンドラが有効)。

| OS | wry の実装 | HTML5 DnD への影響 | イベントの `position` |
|---|---|---|---|
| Windows (WebView2) | WebView2 の子 HWND ごとに `RevokeDragDrop` → 自前の `IDropTarget` を `RegisterDragDrop` (`webview2/drag_drop.rs`)。`DragEnter` で `CF_HDROP` を `GetData` できなければ以後そのドラッグを無視 | **ページ内の dragover / drop は届かない (確定)**。Chromium の drop target が外されている。Tauri の doc コメントも「HTML5 DnD を Windows で使うには `disable_drag_drop_handler` が必要」 | `ScreenToClient(webview の子 HWND)` = **物理ピクセル**、webview 左上基準 |
| macOS (WKWebView) | `WryWebView` が `draggingEntered:` / `draggingUpdated:` / `performDragOperation:` / `draggingExited:` を上書き (`wkwebview/drag_drop.rs`)。リスナーが `false` を返したときだけ `super` を呼ぶが、Tauri のリスナーは **常に `true`** を返す | **ページ内の dragover / drop は届かない (確定)**。WebKit 自身のドラッグ処理 (`super`) が一度も呼ばれない | `draggingLocation` を webview の高さで上下反転しただけ = **ポイント (論理ピクセル)** |
| Linux (WebKitGTK) | GTK の `drag-motion` 等のシグナルを購読し、`false` を返して WebKit にも流す。`Enter` は `drag-data-received` (URI リスト) で出す | 影響なし (HTML5 DnD が動く) | GTK ウィジェット座標 = **論理ピクセル** |

Tauri (`tauri-runtime-wry`) はどの OS でも `PhysicalPosition::new(x, y)` に包むだけで換算しない。
つまり **JS に届く `position` は「物理」と書かれていても、Windows だけが物理、macOS / Linux は論理**。

**帰結 (ソースで確定)**: いまの HTML5 による曲のドラッグ (プレイリスト / Crate への追加、手動並べ替え、
Crate・Up Next の並べ替え、ジャンルチップの並べ替え) は **Windows / macOS では動いていない**。ui-spec §3.1 が定める挙動なので
これは不具合で、CHANGELOG では「修正」として書く (§10.3)。実機での症状はスパイク (§12) のついでに記録するが、
それを待たずに確定として扱う。案 3 はこの不具合も同時に解消する。

`dragDropEnabled: false` にして HTML5 に揃える案は採らない。ファイルの取り込み (エクスプローラーからのドロップ) と、
本設計の「自分の OS ドラッグをアプリ内で受ける」経路の両方がネイティブ drag-drop イベントに依存しているため。

#### 1.2.1 ドラッグ中にイベントが JS へ届く経路 (Windows の問題)

- wry の drag-drop リスナー (Tauri が登録) は、イベントを **`proxy.send_event(Message::Webview(..DragDrop..))` でイベントループへ投げるだけ**
  (`tauri-runtime-wry` lib.rs 4864 行付近)。JS への配信 (`emit_to_webview` → `webview.eval`) はイベントループのハンドラの中で行う。
- `Channel::send` も `webview.eval` で、メインスレッド以外から呼ぶと同じくイベントループへのメッセージになる
  (`send_user_message`: メインスレッドから呼ぶとその場で処理、それ以外は `proxy.send_event`。lib.rs 235 行)。
- `AppHandle::run_on_main_thread(f)` は `Message::Task(f)` をイベントループへ送り、**tao のイベントハンドラの中で `f` を実行する**
  (lib.rs 3340 行)。
- tao (Windows) の `EventLoopRunner::send_event` は、ハンドラが実行中 (= `event_handler` が取り出されている) なら
  **イベントを `event_buffer` に積むだけで、ハンドラが戻るまで配らない** (`platform_impl/windows/event_loop/runner.rs` 143, 208–227 行)。

したがって **`run_on_main_thread` の中で `DoDragDrop` を呼ぶと** (旧設計 = `tauri-plugin-drag` / `drag` クレートの呼び方)、
OLE のモーダルループ中に wry の `IDropTarget` が投げたイベントも、Channel のメッセージも、すべてドロップ後まで溜まる。
**ドラッグ中のホバー表示・自動スクロールは出ない**。これを避けるため、`DoDragDrop` は tao のハンドラの外で呼ぶ (§3.3)。

- macOS: `beginDraggingSessionWithItems` はすぐ戻り、ドラッグはハンドラの外 (AppKit のトラッキングループ) で進む。
  tao の proxy の `CFRunLoopSource` は `kCFRunLoopCommonModes` に登録されている (`platform_impl/macos/event_loop.rs` 336 行) ので
  トラッキング中も配られるはず。スパイクで確認する。
- Linux (GTK): モーダルループを持たない。問題なし。

### 1.3 データ

- 曲のファイルは `tracks.location_path` (NULL あり: iTunes XML 由来の URL / ストリームなど) と `tracks.file_exists` (取り込み・
  ヘルスチェック時点の記録。いまの実在とは限らない)。
- 選択は trackId の集合。表示順の ID 列は `orderedSelection()` (同期。全 ID 列を先読みしていればそれ、無ければ読み込み済みの行順)。
- 「曲の情報を読み込む操作」の上限 `SELECTION_TRACKS_MAX = 1000` (`src/lib/selectionLimit.ts`)。
  本設計のアプリ内ドラッグはこれに当たらない (trackId 列を渡すだけで、曲の情報は読まない)。

---

## 2. 決定事項の要約

1. OS ドラッグは **自前の実装** で始める。`drag` クレート (CrabNebula 2.1.1, MIT / Apache-2.0) の各 OS のコードを
   `src-tauri/src/drag_out/{windows,macos,gtk}.rs` に取り込み、直して使う (クレートへの依存は持たない)。`tauri-plugin-drag` も使わない (§3)。
2. **Windows では `DoDragDrop` を tao のイベントハンドラの外で呼ぶ**: アプリ専用の **メッセージ専用ウィンドウの wndproc**
   (UI スレッド) で呼ぶ (スパイクで (a)・(b) とも動き、(a) に決定。§3.3 / §12.5)。
3. 許可する操作は **コピーのみ** (移動は許可しない)。Windows `DROPEFFECT_COPY`、macOS `NSDragOperationCopy`、GTK `COPY`
   (スパイクで Traktor は COPY を選んだ。§3.4 / §12.5)。
4. 曲の行のドラッグは **すべて OS ドラッグ** (TrackTable・Similar・Crate・Up Next、Albums / Artists の展開した曲の行)。HTML5 の `draggable` は外す。
5. **アプリ内のドラッグはファイルの実在に依存しない**。運ぶ trackId 列は JS が持ち、件数の上限も掛けない。
   OS に渡すファイルの一覧は「ローカルのパスがある曲」の先頭 1,000 件 (§5)。開始の経路でファイルの実在確認 (stat) はしない。
6. ドラッグ中かどうかは **Rust の `AtomicBool` が正**。終了 (`Ended`) は drop イベントと同じキューを通して JS へ送り、
   JS では必ず drop → Ended の順に見える (§7)。パスの照合・猶予タイマーは使わない。
7. アプリ内のドロップ先は **自己ドラッグセッション** + ネイティブ drag-drop イベント + `document.elementFromPoint` で判定し、
   ホバー中の表示 (挿入線・ハイライト) と端の自動スクロールも出す (§7)。
8. 自己ドラッグはファイル取り込みに回さない (オーバーレイも出さない)。外からのファイルドラッグの扱いは今と同じ。
9. 曲以外のドラッグ (ジャンルチップ) は OS ドラッグにしない。PointerEvent 方式に移す (§8)。

---

## 3. OS ドラッグの開始手段

### 3.1 候補の比較

| | `tauri-plugin-drag` 2.1.1 | `drag` 2.1.1 を依存に入れる | `drag` のコードを取り込んで直す (採用) |
|---|---|---|---|
| Windows のスレッド | `run_on_main_thread` 内で `DoDragDrop` (§1.2.1 の問題がそのまま) | 同左 (呼ぶ側で変えられるが、クレートは呼ばれたスレッドで `OleInitialize` する) | tao の外で呼ぶ (§3.3) |
| 実在しないパス | Windows は `dunce::canonicalize(f)?` で 1 つでも無いと全体がエラー | 同左 | 自前の `CF_HDROP` データオブジェクト。実在を問わない |
| 失敗時 | Windows は `get_file_data_object(..).unwrap()` で panic | 同左 | `Result` で返す |
| 許可する操作 | `Copy` か `Move` のどちらか 1 つ | 同左 | マスクを自由に指定 |
| その他 | JS から任意のパスを渡せるコマンドが公開される | `windows 0.52` / `windows-core 0.58` が依存に増える | Cargo.lock に既にある版を使う |

### 3.2 取り込み方 (vendoring)

- 置き場所: `src-tauri/src/drag_out/mod.rs` (共通の型・コマンドから呼ぶ入口)、`windows.rs`、`macos.rs`、`gtk.rs`。
  各ファイルの先頭に由来 (`drag` 2.1.1, Copyright 2023 CrabNebula Ltd., SPDX: Apache-2.0 OR MIT) と、何を変えたかを書く。
- ライセンス表記: `third_party/drag/` に上流の `LICENSE_MIT` と `LICENSE_APACHE-2.0` を置き (libdiscid と同じ置き方)、
  `scripts/gen-licenses.mjs` に手動エントリ (`name: "drag (CrabNebula, 取り込み)"`, `version: "2.1.1"`, `kind: "rust"`,
  `license: "Apache-2.0 OR MIT"`, 本文 = 2 つの全文) を足す。依存グラフに現れないので、足さないとライセンス一覧から漏れる。
- 依存: 新しいクレートの版は増やさない。Cargo.lock に既にある `windows` 0.61 系 (tao / wry / tauri と同じ。`windows-implement` 0.60.2 もある)、
  `objc2` 0.6.4 / `objc2-app-kit` 0.3.2 / `objc2-foundation` 0.3.2、`gtk` / `gdk` 0.18.2 を、必要な feature を付けて
  `[target.'cfg(...)'.dependencies]` に直接書く。
- 上流から直すところ:
  - Windows: `dunce::canonicalize` をやめる (パスは DB のものをそのまま使う。`\\?\` 接頭辞も付かない)。
    Shell のデータオブジェクト (`SHCreateShellItemArrayFromIDLists` → `BHID_DataObject`) をやめ、`CF_HDROP` を返す自前の `IDataObject` にする
    (`ILCreateFromPathW` の PIDL 解放漏れと、親フォルダの違うファイルを混ぜたときの不確かさも同時に無くなる)。
    ドラッグ画像のために `IDragSourceHelper` が `SetData` する形式は内側の `SHCreateDataObject` に任せる (上流の未使用の `DataObject::new` と同じ形)。
    上流は `EnumFormatEtc` が `E_NOTIMPL` なので、`SHCreateStdEnumFmtEtc` で `CF_HDROP` と内側の形式を列挙する
    (列挙で形式を探すドロップ先があるため)。`CFSTR_PREFERREDDROPEFFECT` = `DROPEFFECT_COPY` も載せる。
    `SHDRAGIMAGE.ptOffset` を (0, 0) から画像の中央に直す (カーソルが画像の左上に付かないように)。
    `GlobalAlloc(..).unwrap()` などの `unwrap` を `?` に直す。`OleInitialize` は `static mut` ではなく、`DoDragDrop` を呼ぶスレッドで行う (§3.3)。
  - macOS: `expect` (`window()`, `contentView()`, `NSImage`, `NSEvent`) を `Option` / `Result` に直す。ソース操作のマスクを複数指定できるようにする。
    1,000 件のときに `NSDraggingItem` ごとに画像を載せる重さはスパイクで測り、必要なら先頭の 1 件だけ画像を載せる (§12)。
  - GTK: URI を `glib::filename_to_uri` で作る (上流は `format!("file://{}", path.display())` でパーセントエンコードしない。
    空白・`#`・`%`・`?` を含むパスが壊れる)。優先度は低い (§11 Step 7)。
- `catch_unwind` は使わない。代わりに **panic しないコード** にする (`unwrap` / `expect` / 添字アクセスを置かない)。
  特に Windows の wndproc (`extern "system"`) の中で panic すると unwind できずプロセスが abort するので、ここは厳守する。

### 3.3 Windows: `DoDragDrop` をどのスレッドで呼ぶか (**決定: (a) メッセージ専用ウィンドウ**。§12.5)

§1.2.1 のとおり、tao のハンドラの中 (`run_on_main_thread`) では呼ばない。候補は 2 つで、スパイク (§12) で両方を試して決める。

- **(a) アプリ専用のメッセージ専用ウィンドウ (第一候補)**: 起動時に UI スレッドで `HWND_MESSAGE` を親にしたウィンドウを 1 つ作る。
  コマンドは準備ができたら `PostMessageW(hwnd, WM_APP_START_DRAG, ..)` するだけで戻る。wndproc は tao の外 (`DispatchMessage` から直接)
  で呼ばれるので、ここで `DoDragDrop` を呼べば、OLE のモーダルループ中も tao のハンドラは空いていて、wry のイベント・Channel・
  `eval` が普通に配られる。UI スレッドは tao (`window.rs` の `OleInitialize`) と wry (`CoInitializeEx(APARTMENTTHREADED)`) が既に STA + OLE を初期化済み。
  - 確かめること: モーダルループ中に tao のハンドラが再入しても問題ないか (tao 自身のモーダルループ = ウィンドウのリサイズ中と同じ状況)、
    ホバー中に `over` が JS に届くか、WebView2 の描画が止まらないか。
- **(b) 専用の STA スレッド**: ドラッグ専用スレッドで `OleInitialize` し、`AttachThreadInput(ドラッグスレッド, UI スレッド, TRUE)` で
  入力を共有してから `DoDragDrop`。UI スレッドはまったくブロックされない。
  - 確かめること: マウスのキャプチャが正しく移るか、ドロップ後にボタンが押されたまま扱いにならないか (§14 R5)、`AttachThreadInput` の
    副作用 (フォーカス・キー状態の共有) が残らないか。
- どちらも動かなかった場合 (案 3 の変更になるのでユーザーに相談): ウィンドウの中は PointerEvent によるアプリ内ドラッグ (§6.4 と同じ仕組み) とし、
  ポインタがウィンドウの外へ出た時点で OS ドラッグを始める。

どちらの方式でも、`DoDragDrop` の **直前** にボタンがまだ押されているか (`GetAsyncKeyState`、`SM_SWAPBUTTON` を考慮) を確かめる。
離されていれば始めない (`IDropSource` はボタンが離れていると即ドロップ扱いにするため、確認が無いと「離した位置へ勝手にドロップ」が起きる)。

### 3.4 許可する操作 (effect mask) (**決定: コピーのみ**。§12.5)

- 方針: **移動 (`MOVE`) は許可しない**。元ファイルが消える操作は、どのドロップ先・どの修飾キーでも起きないようにする。
- 候補: Windows は `DROPEFFECT_COPY` か `COPY | LINK`、macOS は `NSDragOperationCopy` か `Copy | Generic`。GTK は `COPY`。
  - コピーのみだと、LINK / Generic を求めるドロップ先 (DJ ソフトの一部がそうである可能性) が受け付けない。
  - LINK を足すと、エクスプローラーで Alt を押したときにショートカットが作られる (同じボリュームでも既定はコピーのままのはず)。
- スパイクで、Traktor / rekordbox / Serato のデッキとブラウザ、エクスプローラー / Finder (同じボリューム / 別ボリューム / 修飾キー / ごみ箱) に
  両方のマスクで落とした結果を記録し (§12.4)、**コピーのみで足りればコピーのみ**、足りなければ LINK / Generic を足す。
- ユーザーガイドには、スパイクで確かめた挙動だけを書く (Shift / Cmd を押したときの挙動を先に約束しない)。

### 3.5 自前のコマンドにする理由 (プラグインにしない理由)

- JS から任意のパスを渡せるコマンドを公開したくない。パスは trackId から Rust が引く (往復も 1 回で済む)。
- 開始前の処理 (二重開始の防止・上限・ボタンの確認) と状態の通知を同じコマンドと Channel にまとめたい (§5)。

---

## 4. 全体の流れ

```
[JS]   pointerdown (行) ─ 5px 動く ─▶ 運ぶ trackId 列を決める (表示順、件数の上限なし)
       ─▶ selfDrag.begin(ids)            … 自己ドラッグセッション開始 (phase = starting)
       ─▶ invoke("start_track_drag", { trackIds, image, onEvent: Channel })   … すぐ戻る
[Rust] (ワーカー) active を false→true (取れなければ NotStarted{busy})
       DB から location_path を引く (ファイルにはアクセスしない) → 先頭 1,000 件のパス → ペイロードを組み立てる
       ─▶ Channel: Started { fileCount, noPath, overCap }   (0 件なら NotStarted{noLocalFiles} → JS は §6.4 へ)
       ─▶ Windows: PostMessage(ドラッグ用ウィンドウ) / macOS・Linux: run_on_main_thread
          ─▶ ボタン確認 → DoDragDrop / beginDraggingSession / drag_begin
       (並行) 実在確認スレッド ─▶ Channel: Missing { count }   … トースト用。開始を待たせない
[OS]   ドラッグ中 … アプリの上なら webview の drag-drop イベント (enter / over / leave / drop)
[JS]   セッションがある → アプリ内の処理 (ホバー表示 / 自動スクロール / ドロップ)。無ければ従来のファイル取り込み
[Rust] 終了 → active = false → (メインスレッド以外から) Channel: Ended { result }
[JS]   (drop があればその後に) Ended を受けてセッションを閉じる。外へのドロップなら運べなかった曲をトースト
```

---

## 5. ペイロード (Rust コマンド `start_track_drag`)

新規 `src-tauri/src/commands/drag_out.rs` (コマンド) + `src-tauri/src/drag_out/` (純粋ロジック `paths.rs` と各 OS の実装)。

```rust
#[tauri::command]
async fn start_track_drag(
    app: AppHandle, window: Window,
    track_ids: Vec<i64>,           // 表示順。重複なし (JS 側で保証、Rust でも除く)。件数の上限なし
    image_png: Option<Vec<u8>>,    // §6.3。無ければ組み込みのアイコン
    on_event: Channel<DragOutEvent>,
) -> Result<(), String>            // 準備を投げたらすぐ戻る。状態は Channel で伝える

#[tauri::command]
fn is_drag_active() -> bool        // JS の見張り用 (§7.1)

enum DragOutEvent {
    Started { file_count: u32, no_path: u32, over_cap: u32, known_missing: u32 },
    NotStarted { reason: "noLocalFiles" | "buttonReleased" | "busy" | "error", message: Option<String> },
    Missing { count: u32 },        // 実在確認の結果 (外へ運んだが見つからないファイル)
    Ended { result: "dropped" | "cancel" },
}
```

1. **二重開始の防止**: `static ACTIVE: AtomicBool` を `compare_exchange(false, true)`。取れなければ `NotStarted { busy }`。
   以後、どの失敗の経路でも必ず `false` に戻す (ガード型の `Drop` で戻す)。
2. **パスを引く**: `SELECT track_id, location_path, file_exists FROM tracks WHERE track_id IN (…)` を引数の順に 1,000 件ずつ読み、
   ファイルが 1,000 件集まったら止める (5 万曲の選択でも読み過ぎない)。結果は **引数の順** に並べ直す。
3. **OS に渡すファイルの一覧** (アプリ内のドロップ先には関係しない。アプリ内へは JS が持つ trackId 列を全部渡す):
   - `location_path` が NULL / 空 / `file://` 以外の URL → `no_path` (ストリームなど)。`file://` URL はパスに直す。
   - DB の `file_exists = 0` → 一覧から外し `known_missing` (DB を読むだけで、ファイルにはアクセスしない)。
   - それ以外は **実在を確かめずに** 一覧に入れる。同じパスの重複は 1 つにする。
   - 先頭 **1,000 件** まで (`FILE_DRAG_MAX`)。超えたぶんは `over_cap`。macOS はスパイクの計測次第で下げる (§12)。
4. 一覧が 0 件 → `NotStarted { noLocalFiles }`。JS は PointerEvent のアプリ内ドラッグに切り替える (§6.4)。
5. ペイロードの組み立ては **ワーカー (コマンドのスレッド)** で行う: Windows は `DROPFILES` + UTF-16 のパス列のバイト列と、PNG を
   デコードしたビットマップの画素、macOS / GTK はパス文字列の列と画像のバイト列。UI スレッドでは、それを包む COM / AppKit の
   オブジェクトを作るだけにする (Windows は O(1)。macOS の `NSDraggingItem` × 件数は UI スレッドで作る必要があり、スパイクで測る)。
6. `Started` を送ってから、Windows はドラッグ用ウィンドウへ `PostMessage`、macOS / Linux は `run_on_main_thread` で開始を依頼し、
   **コマンドはそこで戻る** (ドロップまでワーカーを占有しない)。UI スレッド側は §3.3 のとおりボタンを確かめてから開始する。
   離されていたら `NotStarted { buttonReleased }`。
7. **実在確認は並行・非同期**: 一覧のパスを別スレッドで `Path::is_file()` し、見つからない件数を `Missing { count }` で送る。
   期限は設けない (ネットワークドライブで遅くても、ドラッグの開始にもアプリ内のドロップにも影響しないため)。
   Windows の `IDataObject` は `GetData` のたびに `CF_HDROP` を作るので、その時点で確認が終わっていれば見つからないパスを除いて返す
   (エクスプローラーの「項目が見つかりません」を減らす)。macOS は開始時に一覧が決まるので除けない (Finder が見つからない項目を含む
   コピーをどう扱うかはスパイクで記録する)。**DB の `file_exists` は書き換えない** (ドラッグは副作用を持たない)。
8. 終了: Windows は `DoDragDrop` が戻ったとき、macOS は `draggingSession:endedAtPoint:operation:`、GTK は `drag-end` / `drag-failed`。
   `ACTIVE` を `false` に戻し、`Ended` を **メインスレッド以外から** 送る (§7.2 の順序保証のため。メインスレッドで `Channel::send` すると
   キューを通らずその場で `eval` される)。

**ファイルの中身は読まない。一時フォルダへのコピーもしない。** 運ぶのはパスだけで、コピーはドロップ先 (エクスプローラー等) が行う。

---

## 6. ジェスチャ (JS)

新規 `src/hooks/useTrackDragOut.ts`。行のコンテナに `onPointerDown` を付け、行からは `draggable` を外す
(`onDragStart` は `preventDefault` して、Chromium / WebKit の HTML5 ドラッグ (行内の画像を含む) を始めさせない)。

### 6.1 手順

1. `pointerdown`: 次のときは何もしない (クリック・既存の操作に任せる)。
   - `button !== 0`、`pointerType === "touch"`、macOS の `Ctrl + クリック` (右クリック扱い)。
   - 対象が `input, textarea, select, button, a, [contenteditable], [data-no-track-drag]` の中
     (インライン編集の入力欄、★ のレーティングセル、Crate / Up Next の行ボタン、列幅のつまみなど。★ は `data-no-track-drag` を付ける)。
   - **その行がインライン編集中** (今の `draggable={!editing}` と同じく、編集中の行は行ごとドラッグを始めない)。
   - 自己ドラッグが進行中。
   条件を満たせば開始位置と「掴んだ行」(trackId・行番号) を覚え、`window` に `pointermove` / `pointerup` / `pointercancel` / `blur` を付ける。
   ここでは `preventDefault` しない (クリック・フォーカスを壊さない)。
2. `pointermove`: `(e.buttons & 1) === 0` なら中止 (`pointerup` を取りこぼした)。開始位置から **5 CSS px** 以上動いたらドラッグ開始
   (Windows の既定 `SM_CXDRAG` = 4px 相当)。リスナーを外し、§6.2 へ。
3. `pointerup` / `pointercancel` / `blur` / `Esc`: 中止。そのままクリックとして扱われる (既存の `onClick` が選択を行う)。

macOS で `pointermove` の後に `invoke` で開始しても問題ない: 取り込む実装は `mouseLocationOutsideOfEventStream` の位置で
`LeftMouseDragged` の `NSEvent` を合成して `beginDraggingSessionWithItems` に渡すので、その時点の実イベントを必要としない。
ボタンが離されていないことは §3.3 / §5-6 の確認で担保する。

### 6.2 開始

- 運ぶ曲は今と同じ: 掴んだ行が選択中なら `selection.orderedSelection()` (表示順)、未選択なら その行だけにし、選択もその行へ移す。
  Similar / Crate / Up Next の行は その 1 曲。**件数の上限は掛けない** (アプリ内のドロップ先へは全部渡す)。
- `selfDrag.begin({ trackIds, source })` → `invoke("start_track_drag", …)`。`invoke` の前にセッションを立てる
  (OS の `enter` が `Started` より先に届いても自己ドラッグと分かるように)。
- `NotStarted`: `noLocalFiles` なら §6.4 へ切り替える。`buttonReleased` / `busy` は黙って閉じる。`error` はトーストして閉じる。
- ドラッグ終了後 300 ms 以内の `click` は捨てる (環境によってドロップ後に `click` が届くことがあるため)。
- 既存の「ドラッグ中の行を薄くする」(`reorder.beginDrag` / `draggingIds`) は `begin` / 終了で同じように付け外しする。

### 6.3 ドラッグ画像

- 1 枚の小さな画像: アプリのアイコン + **曲数のバッジ**。曲ごとに描かない。
- JS で `canvas` (64 CSS px × `devicePixelRatio`) に描いて PNG にする。曲数ごとにキャッシュ (`Map<number, Uint8Array>`)。
  初回の描画は 1–2 ms、`toBlob` は数 ms。この間もボタンは押されたままなので問題ない。
- バッジの数は外へ運ぶファイル数ではなく選択の曲数 (アプリ内のドロップ先へ運ぶ数)。
- macOS は複数の `NSDraggingItem` に AppKit が件数バッジを付けるので、バッジ無しの画像を渡す (スパイクで見た目を確認)。
- 描画に失敗したら `image_png: None` (Rust 側で `include_bytes!` の 32×32 アイコンを使う)。

### 6.4 ローカルのファイルが 1 曲も無い選択: PointerEvent によるアプリ内ドラッグ

- `NotStarted { noLocalFiles }` のとき (ストリーム・URL の曲だけの選択など。まれ) だけ、OS ドラッグの代わりにアプリ内だけのドラッグにする。
  外へは運べない (運ぶファイルが無い)。
- 掴んだ要素で `setPointerCapture` し、`pointermove` の位置 (そのまま CSS px) を §7.3 と同じホバー判定・自動スクロールに流し、
  `pointerup` で同じドロップ処理を呼ぶ。`Esc` / `pointercancel` / `blur` で取り消し。
- ホバー判定・ドロップ先の登録表・自動スクロールは OS ドラッグと共通で、違うのは位置の出どころだけ
  (`selfDrag` のセッションに `transport: "os" | "pointer"` を持たせる)。
- 「アプリ内のプレイリスト追加はドラッグで今どおりできる」ことを保つための経路で、仕様変更にはしない。

---

## 7. 自己ドラッグセッションとイベントの振り分け

### 7.1 セッション (純粋ロジック `src/lib/selfDrag.ts`)

```ts
type SelfDragSession = {
  trackIds: number[];            // 表示順。アプリ内のドロップ先へはこれを渡す (件数の上限なし、ファイルの無い曲も含む)
  source: "tracks" | "similar" | "crate" | "queue";
  sourceIndex?: number;          // Crate / Up Next の並べ替え用
  transport: "os" | "pointer";   // §6.4
  phase: "starting" | "active";  // starting = invoke 済み・Started 待ち
  droppedInApp: boolean;         // 自己ドロップを処理したか (Ended のときに外へのドロップかを見分ける)
  notCarried: { noPath: number; overCap: number; knownMissing: number; missing: number | null };
};
```

| 入力 | 動作 |
|---|---|
| `begin` | `phase = starting`。既存のセッションがあれば捨てる |
| Channel `Started` | `phase = active`、`notCarried` を埋める |
| Channel `NotStarted` | `noLocalFiles` なら `transport = pointer` に切り替え、それ以外は閉じる |
| Channel `Missing` | `notCarried.missing` を埋める (Ended の後に来たらトーストを更新) |
| native `drop` | その位置のドロップ先で処理し `droppedInApp = true`。セッションは **閉じない** (Ended で閉じる) |
| Channel `Ended` | 閉じる。`result = dropped` かつ `droppedInApp = false` (= 外へのドロップ) で運べなかった曲があればトースト |
| 見張り | 下記 |

- **ドラッグ中かどうかは Rust の `ACTIVE` が正**。システムで同時に進む OS ドラッグは 1 つだけなので、セッションがある間に来た
  drag-drop イベントはすべて自己ドラッグとみなす。パスの照合はしない (旧設計の「パス一致」「Ended 後 500 ms の猶予」「10 分の保険」は削除)。
- **順序の保証**: 自己ドロップでは、wry の `IDropTarget::Drop` / `performDragOperation:` / GTK `drag-drop` が drop イベントを
  イベントループへ投げ、その **後で** `DoDragDrop` が戻る / `endedAtPoint` / `drag-end` が来る。`Ended` もメインスレッド以外から
  `Channel::send` (= 同じイベントループのキューへ) 送るので、JS には必ず drop → Ended の順に届く (スパイクで確認する)。
- **見張り** (`Ended` の取りこぼしで セッションが残り、外からのファイル取り込みを妨げないように):
  - セッションがある状態で `enter` / `pointerdown` / ウィンドウの `focus` が来たら、`is_drag_active` を非同期で問い合わせる。
    `false` (かつ `phase = active`) ならセッションを捨て、以後のイベントは外部のドラッグとして扱う
    (外からのドロップでは `enter` から `drop` までの間に答えが返るので、取り込みは正しく動く)。
  - `starting` のまま 3 秒 `Started` / `NotStarted` が来なければ閉じる (Rust が応答しない場合の保険)。
- 運べなかった曲のトーストの文言: 「N 曲はアプリの外へ運べませんでした (ファイルなし x / 1,000 曲を超えたぶん y / 見つからない z)」。
  0 の項目は出さない。キャンセル・アプリ内へのドロップでは出さない。

### 7.2 振り分け (`useNativeDragDrop` — `useFileDropImport` の購読をここへ移す)

`onDragDropEvent` の購読はアプリで 1 つにし、次の規則で振り分ける。

- セッションがあれば (`transport = os`) 自己ドラッグ:
  - `enter` / `over`: 位置を覚えて、ホバー判定を `requestAnimationFrame` で 1 フレーム 1 回にまとめる (§7.3)。
  - `leave`: ホバー表示を消し、自動スクロールを止める。セッションは閉じない (ウィンドウの外へ出て戻ってくることがある)。
  - `drop`: その位置のドロップ先で処理する。ドロップ先が無い場所なら何もしない (**取り込まない**)。
  - 取り込みのオーバーレイは出さない。
- セッションが無ければ従来どおり (`looksImportable` でオーバーレイ、`drop` で取り込み)。

Tauri は `drop` のパスを fs のスコープに追加する (`allow_file`)。自己ドロップでもライブラリのファイルが追加されるが、
アプリは既にそれらを読んでいるので実害は無い。

### 7.3 ドロップ先の判定

**座標の換算** (純粋関数 `dragPointToClient(pos, platform, devicePixelRatio)`。`transport = pointer` では換算しない):

| OS | `position` の単位 | CSS px への換算 |
|---|---|---|
| Windows | 物理ピクセル (webview 左上基準) | `÷ devicePixelRatio` (WebView2 の DPR = OS の倍率 × ページのズーム) |
| macOS | ポイント (webview 左上基準) | そのまま |
| Linux | GTK の論理座標 | そのまま |

OS は `navigator.userAgent` で見分ける (既存の `disc.ts` と同じ)。換算の誤りに早く気付けるよう、開発ビルドでは
ドラッグ開始時の `pointermove` の位置と最初の `enter` の位置を比べ、5 px 以上ずれていたら `console.warn` する
(OS ドラッグは webview の上で始まるので、最初の `enter` はほぼ開始位置に来る)。
Tauri が将来 macOS / Linux も物理ピクセルで返すように直した場合はこの警告で分かる (§14 R4)。

**判定**: `document.elementFromPoint(x, y)?.closest("[data-drop-kind]")` で要素を引き、`data-drop-kind` と付随する属性から
ドロップ先を決める (純粋関数 `resolveDropTarget(dataset)` で、テストできる形にする)。

| `data-drop-kind` | 付ける要素 | 受け付ける条件 | ホバー表示 | ドロップ |
|---|---|---|---|---|
| `playlist` (+ `data-playlist-id`) | サイドバーの通常プレイリストの行 | `canDropTracks(pl)` (通常のみ。表示中のプレイリスト自身は除く) | `dropTargetId` (`.dragover`) | `addTracksToPlaylist(id, trackIds)` + トースト (今と同じ) |
| `crate` | Crate のリスト全体 | 常に (source = crate のときは並べ替え) | `crateExternalOver` | Crate に無い曲を追加 (今の `onCrateListDrop` と同じ解決) |
| `crate-row` (+ `data-index`) | Crate の行 | source = crate | 並べ替えのプレビュー (表示だけ動かす) | `reorderCrate(from, to)` を 1 回 (**挙動の変更**, §10.1) |
| `track-row` (+ `data-row-index`) | TrackTable の行 | `manualReorder` かつ source = tracks | 挿入線 (`dropIndex`。行の上半分なら手前、下半分なら後ろ。今と同じ規則) | `reorder.move(ids, at)` |
| `track-list` | TrackTable のスクロール領域 (行の無い下の余白) | 同上 | 末尾の挿入線 | 末尾へ |
| `queue-row` (+ `data-index`) | Up Next の行 | source = queue | 並べ替えのプレビュー | `moveQueueItem` (1 回) |

- 各コンポーネントは `useSelfDropTarget(kind, { accepts, onHover, onLeave, onDrop })` で処理を登録する (登録表 1 つ)。
  判定は DOM 属性、処理は登録表という分担にし、コンポーネントの外から state を触らない。
- ホバーの state は **ドロップ先 (またはプレイリスト ID・挿入位置) が変わったときだけ** 更新する (今の `usePlaylistReorder` と同じ)。
- **自動スクロール**: HTML5 のドラッグではブラウザが端でスクロールしていたが、OS ドラッグでは起きない。
  TrackTable と Crate / Up Next のリストでは、最後に分かっているホバー位置がスクロール領域の上下 40 px 以内にある間、
  `requestAnimationFrame` でスクロールし続ける (端に近いほど速く)。止めるのは **`leave` / `drop` / `Ended` / 位置が端から外れたとき** だけで、
  「`over` がしばらく来ない」では止めない (GTK の `drag-motion` はマウスが動いたときしか来ないし、OS によって `over` の間隔が違うため)。
  スクロールで行が動いたら、同じ位置でホバー判定をやり直す (挿入線を追従させる)。

---

## 8. 曲以外のドラッグ

- **ジャンルチップの並べ替え** (`GenreTagInput`): OS ドラッグにはしない (アプリの外へ出す意味が無い)。
  §1.2 のとおり HTML5 DnD は Windows / macOS で動かないので、`ColumnPicker` と同じ PointerEvent + pointer capture 方式に書き換える。
  本機能とは独立した修正だが、HTML5 DnD をアプリから無くすために同じ PR 群で行う (§11 Step 8)。
- `InlineEditInput` の `onDragStart` 抑止は残す (入力欄の文字選択のドラッグを止めるため)。
- 以後、アプリ内で HTML5 DnD を使わない。`tests/desktop/noHtml5Dnd.test.ts` で `src/` を検査する (再発防止):
  - 禁止: `dataTransfer`、`onDrop` / `onDragOver` / `onDragEnter`、`draggable` (属性だけ、または `draggable={true}` / `draggable={式}`)。
  - 許可: `draggable={false}` (`Cover.tsx` の画像など。ドラッグを止める側の指定)、`onDragStart` で `preventDefault` だけするもの
    (`InlineEditInput`、行コンテナ)。許可はファイル名ではなくパターンで書き、理由をテストにコメントする。

---

## 9. 性能

- ドラッグ開始の経路: SQL (IN 句 ≤ 1,000 件ずつ、ファイルが 1,000 件集まるまで) + 文字列の組み立てだけ。**ファイルシステムには触らない**。
  実在確認は別スレッドで、開始を待たせない。
- UI スレッドでの処理: Windows はボタン確認 + COM オブジェクトを包む O(1) の処理 + `DoDragDrop`。macOS は `NSDraggingItem` × ファイル数
  (1,000 件で何 ms かをスパイクで測る。重ければ macOS の上限を下げるか、2 件目以降の画像を省く)。
- 画像は 1 枚 (数 KB)。曲数ごとにキャッシュ。
- Channel のメッセージは数個で小さい (パス一覧は JS へ送らない)。
- `over` イベント: Tauri が 1 回ごとに JS へ送る (マウス移動ごと + OS によっては定期)。JS では位置を ref に書くだけにし、
  `elementFromPoint` とホバー判定は rAF で 1 フレーム 1 回。位置が変わっていなければ判定しない。
- 再描画はドロップ先・挿入位置が変わったときだけ。ドラッグ中の行の薄表示は開始と終了の 2 回。
- 再生は別スレッドなので影響しない (Windows (a) では UI スレッドは OLE のモーダルループの中でメッセージを回し続ける)。

---

## 10. 仕様への影響

**ui-spec・ユーザーガイド・CHANGELOG は、挙動を変える実装と同じ PR で更新する** (先に仕様だけ書き換えない)。
下の各項目に、それを入れる Step を書く (§11)。

### 10.1 `docs/ui-spec.md`

- §3.1 インタラクション「行のドラッグ」(現 223 行目) を書き換える (Step 5)。**仕様変更** として明記:
  - 行のドラッグは OS のファイルドラッグになる。エクスプローラー / Finder へ落とすと **コピー** (移動はしない)、
    ファイルのドロップを受けるアプリ (Traktor のデッキなど。スパイクで確かめたもの) へ落とすと そのアプリが読み込む。
  - アプリの外へ運ぶのはローカルのファイルがある曲の **先頭 1,000 曲** まで。ファイルの無い曲・ファイルでない曲・1,000 曲を超えたぶんは外へは
    運ばれず、外へドロップしたときに件数をトーストで知らせる。**アプリ内のプレイリスト / Crate への追加・並べ替えには件数の上限も
    ファイルの有無も関係しない** (今と同じ)。
  - 行の上で 5 px 動かすとドラッグが始まる。入力欄・★・ボタンの上、インライン編集中の行からは始まらない。
  - プレイリストへの追加・手動並べ替え・Crate への追加の挙動 (受け付ける先、挿入位置の規則、書き込みのまとめ方) は今と同じ。
    リストの上下端でホバーすると自動でスクロールする。
- §4.1「ファイル / フォルダの取り込み」に追記 (Step 4): アプリ自身の曲のドラッグをウィンドウに戻して落としても取り込まない
  (オーバーレイも出さない)。
- 右ペイン (Similar / Crate / Up Next) のドラッグは ui-spec に記述が無いので、§3.1 の近くに「曲の行のドラッグ (全ビュー共通)」として
  1 項にまとめて書く (Step 6):
  - Similar・Crate・Up Next の行も同じ OS ドラッグで、外へ運べる (**仕様変更**: 従来はアプリ内だけ)。
  - **Crate の並べ替えはドロップしたときに確定する** (**仕様変更**: 従来は行の上を通るたびに並びが確定し、Esc でも戻らなかった。
    新しくは Up Next と同じく、ドラッグ中は表示だけが動き、ドロップで 1 回書き込む。Esc で元に戻る)。
- §7.5「ドラッグ&ドロップでのプレイリスト追加・並び替えが未実装」は古い記述なので消す (挙動の変更ではない。Step 5)。

### 10.2 ユーザーガイド (ja / en / zh-tw の 3 言語とも)

| ページ | 箇所 | 変更 | Step |
|---|---|---|---|
| `guide/customize.md` | 「行をサイドバーのプレイリストへドラッグ＆ドロップ」(ja 71 行目付近 / en 64 行目付近)、操作一覧表の「ドラッグ＆ドロップ」行 (ja 179 / en 172) | 外へのドラッグ (コピー / DJ ソフト) を追記。外へ運ぶのは先頭 1,000 曲・ファイルのある曲だけ | 5 |
| `guide/playback.md` | Up Next の並び替え (161)、Crate への追加 (187) | Crate / Up Next の行も外へドラッグできること。Crate の並べ替えはドロップで確定 | 6 |
| `guide/dj-analysis.md` | Similar 候補を Crate へドラッグ (84) | 外 (DJ ソフトのデッキ) へもドラッグできること | 6 |
| `guide/import.md` | 「フォルダごと取り込む (… / ドラッグ＆ドロップ)」(41–44) | アプリ内の曲をドラッグして戻しても取り込まれないこと | 4 |
| (新規の節) `guide/playback.md` か `guide/customize.md` | 「曲をエクスプローラー / Finder / DJ ソフトへドラッグする」 | 常にコピーになり元のファイルは動かないこと、スパイクと §13 で確かめた DJ ソフトの受け方。**修飾キー (Shift / Cmd / Alt) やごみ箱の挙動は、実機で確かめた内容だけを書く** | 5 |

### 10.3 CHANGELOG (ja / en)

- 「仕様変更」として別々の項目で書く (一括修正の 1 行に埋めない): 外へのドラッグの追加、外へ運ぶのは先頭 1,000 曲・ファイルのある曲だけ、
  右ペインの行も外へ運べる、Crate の並べ替えがドロップで確定になる。
- 「修正」として書く: Windows / macOS で、曲の行のドラッグ (プレイリスト / Crate への追加、手動並べ替え、Crate・Up Next の並べ替え) と
  ジャンルチップの並べ替えが効いていなかった (§1.2 でソースから確定)。

---

## 11. 実装手順

各 Step は単独でビルド・テストが通る単位。挙動を変える Step の PR には §10 の該当分 (ui-spec・ガイド・CHANGELOG) を含める。

| Step | 内容 | 主なファイル |
|---|---|---|
| 0 | **スパイク** (使い捨てのブランチ。main には入れない)。§12 の計画どおり作って CI でビルドし、ユーザーに Windows / macOS で記録してもらう。結果でこのメモの §3.3・§3.4・§5 の上限・§14 を更新してから Step 1 へ | `spike/drag-out` ブランチ |
| 1 | Rust: パス解決 (`resolve_drag_files(conn, ids) -> { files, no_path, over_cap, known_missing }`: 1,000 件ずつのクエリ・順序保持・重複除去・URL 除外・上限。**ファイルにはアクセスしない**) と単体テスト | `src-tauri/src/drag_out/paths.rs`、`src-tauri/src/db/tracks.rs` (クエリ) |
| 2 | Rust: `drag_out/{mod,windows,macos}.rs` (取り込んで直した OS 実装。スパイクで決めたスレッドの置き方とマスク)、コマンド `start_track_drag` / `is_drag_active` (Channel、`ACTIVE`、ボタン確認、非同期の実在確認、Ended の送り方)。`third_party/drag/` のライセンスと `gen-licenses.mjs` の手動エントリ。組み込みアイコン | `src-tauri/src/drag_out/`、`commands/drag_out.rs`、`commands/mod.rs`、`lib.rs`、`Cargo.toml`、`third_party/drag/`、`scripts/gen-licenses.mjs` |
| 3 | TS 純粋ロジック: `selfDrag.ts` (セッション状態機械)、`dragPointToClient`、`resolveDropTarget`、ドラッグしきい値、自動スクロールの速度 | `src/lib/selfDrag.ts`、`src/lib/dragGeometry.ts`、`tests/desktop/selfDrag.test.ts`、`tests/desktop/dragGeometry.test.ts` |
| 4 | ネイティブ drag-drop の購読を 1 つにまとめ、自己ドラッグと取り込みに振り分ける。`useSelfDropTarget` の登録表と rAF のホバー判定・自動スクロール。ui-spec §4.1・`guide/import.md` | `src/hooks/useNativeDragDrop.ts` (新規。`useFileDropImport` の購読部分を移す)、`src/hooks/useSelfDropTarget.ts`、`DropImportOverlay.tsx` |
| 5 | TrackTable: ジェスチャ (`useTrackDragOut`)、`draggable` を外す、ドラッグ画像、`track-row` / `track-list` のドロップ先、§6.4 の PointerEvent 経路。Sidebar: `playlist` のドロップ先に置き換え、HTML5 のハンドラを削除。`usePlaylistReorder` の `dragOver(e)` / `drop(e)` を位置ベース (`hoverAt(index)` / `dropAt()`) に変更。ui-spec §3.1・§7.5、`guide/customize.md`・新規の節、CHANGELOG | `TrackTable.tsx`、`Sidebar.tsx`、`usePlaylistReorder.ts`、`src/lib/trackDrag.ts` (`TRACK_IDS_MIME` 系を削除。`moveIdsWithin` / `anchorsForDrop` は残す) |
| — | **Windows / macOS の実機確認** (§13 の 1–12, 16–20)。ここで問題が出たら設計を見直す | — |
| 6 | RightRail: Similar / Crate / Up Next の行を OS ドラッグに。`crate` / `crate-row` / `queue-row` のドロップ先。Crate の並べ替えをプレビュー + ドロップ確定に。ui-spec (右ペインの項)、`guide/playback.md`・`guide/dj-analysis.md`、CHANGELOG | `RightRail.tsx` |
| 7 | Linux: `drag_out/gtk.rs` (URI エンコード) | `src-tauri/src/drag_out/gtk.rs` |
| 8 | ジャンルチップの並べ替えを PointerEvent 方式に。`noHtml5Dnd` の検査。CHANGELOG (修正) | `GenreTagInput.tsx`、`tests/desktop/noHtml5Dnd.test.ts` |

Step 5 までの間 (Step 1–4) は、新しい経路がまだ使われないので挙動は変わらない。

### 11.1 テストで固定する仕様の要点

`tests/desktop/` (node 環境・純粋ロジックのみ):

- `selfDrag.test.ts`
  - `begin` → `Started` → `enter` / `over` / `drop` は自己ドラッグ。`starting` 中の `enter` も自己ドラッグ。
  - `drop` → `Ended(dropped)` で閉じ、`droppedInApp = true` ならトーストしない。`Ended(dropped)` だけ (外へのドロップ) で運べなかった曲があればトースト、
    無ければしない。`Ended(cancel)` はトーストしない。`Missing` が `Ended` の後に来たらトーストを更新する。
  - `leave` でセッションは閉じない。`NotStarted(noLocalFiles)` で `transport = pointer` に切り替わる。それ以外の `NotStarted` で閉じる。
  - 見張り: `is_drag_active = false` の答えでセッションが閉じ、続く `drop` は取り込みに回る。`starting` 3 秒の保険 (偽のタイマー)。
  - アプリ内のドロップ先へ渡す trackId 列に件数の上限が無い (1,500 件をそのまま渡す)。
- `dragGeometry.test.ts`
  - `dragPointToClient`: Windows は DPR (1 / 1.25 / 1.5 / 2) で割る、macOS / Linux はそのまま。
  - しきい値: 4 px は開始しない、5 px で開始 (斜めの距離)。
  - `resolveDropTarget`: 各 `data-drop-kind` と、受け付けない条件 (スマート / フォルダ / 表示中のプレイリスト、`manualReorder` でない一覧の行)。
  - 行の上半分 / 下半分 → 挿入位置 (今の規則を移したもの)。自動スクロールの速度 (端からの距離)、`over` が来なくても止まらないこと。
- `noHtml5Dnd.test.ts` (§8)。`draggable={false}` を誤検知しないことも確かめる。
- 既存の `moveIdsWithin` / `anchorsForDrop` のテストはそのまま (無ければ追加)。

Rust (`drag_out/paths.rs` の `#[cfg(test)]`):

- 引数の順序を保つ、重複パスを 1 つにする、`location_path` NULL / 非 file URL は `no_path`、`file://` URL はパスに直す、
  `file_exists = 0` は `known_missing`、**実在しないパスでも一覧に入る** (ファイルにアクセスしない)、1,001 件目以降は `over_cap`、
  ファイルが 1,000 件集まったらそれ以降のクエリをしない。
- Windows の `DROPFILES` バイト列の組み立て (純粋関数。どの OS でもテストできる形にする): 二重 NUL 終端、`fWide`、`pFiles`。

---

## 12. Step 0: スパイク計画

### 12.1 目的

実装の前提のうち、Windows / macOS の実機でしか確かめられないもの (ここ = Linux の開発環境・CI では確かめられない) を、
使い捨てのビルドで先に確かめる。結果で決めるのは次のとおり。

| 確かめること | 決めるもの |
|---|---|
| ドラッグ中に drag-drop イベント (`over`) と Channel のメッセージが JS に届くか。tao のハンドラ内 (旧方式) / (a) / (b) で比べる | §3.3 のスレッドの置き方 |
| 自己ドロップで JS に drop → Ended の順に届くか | §7.1 の順序の前提 |
| DJ ソフト・エクスプローラー / Finder が各マスクでどう受けるか | §3.4 のマスク、ガイドに書ける内容 |
| 1,000 ファイルでの開始までの時間 (Windows / macOS) | §5 の上限 (特に macOS) |
| 見つからないパスを含むドロップの扱い | §5-7 の扱い、トースト |
| 座標の単位とずれ (倍率 100% / 150%、Retina) | §7.3 の換算 |
| ドラッグ後にクリックが普通に効くか | §14 R5 |

### 12.2 スパイクの作り (ブランチ `spike/drag-out`。main には入れない)

- Rust: `drag_out` の最小実装 (§3.2 の直し方で書く。ただし品質は問わない) と、デバッグ用コマンド
  `spike_start_drag({ paths, variant, mask, fakeMissing })` / `spike_now()`。
  - `paths`: JS から渡す (スパイク限定。本実装では trackId から Rust が引く)。
  - `variant` (Windows): `"taoHandler"` (`run_on_main_thread` 内で `DoDragDrop` = 旧方式) / `"msgWindow"` ((a)) / `"staThread"` ((b))。
  - `mask`: Windows `"copy"` / `"copyLink"`、macOS `"copy"` / `"copyGeneric"`。
  - Rust 側の各時点 (コマンド受信、ペイロード完成、UI スレッドで開始直前、`DoDragDrop` に入った / 戻った (結果と effect)、`endedAtPoint`)
    を、起動からの経過 ms 付きで Channel に送る (送るのは常にメインスレッド以外から = 本実装と同じ経路)。
- JS: 隠しパネル `DragSpikePanel` (`import.meta.env.VITE_DRAG_SPIKE === "1"` のときだけバンドルに入り、`Ctrl + Alt + Shift + D` で開く)。
  - 「ファイルを選ぶ」(dialog プラグインで複数選択) / 「フォルダから N 件」(選んだフォルダの音声ファイルを先頭から N 件。N = 1 / 50 / 1,000) /
    「存在しないパスを 1 件混ぜる」のチェック。
  - 方式 (`variant`) とマスクのラジオボタン。
  - 「ここを掴んでドラッグ」の領域 (本実装と同じ 5 px のしきい値で開始)。
  - ドロップ先の箱を 3 つ (`data-drop-kind` 付き。ホバー中は色が変わる) と、200 行のスクロールするリスト (上下端で §7.3 の自動スクロール)。
    箱の上で落とすと「自己ドロップ: 箱 2」とログに出る。
  - ログ欄 (画面上。release ビルドでは DevTools が無いため): `performance.now()` の ms と Rust の ms を並べて、
    pointerdown / しきい値 / invoke / Channel の各メッセージ / `enter` (位置・CSS px への換算後・`elementFromPoint` の要素) /
    `over` (件数と 1 秒あたりの回数、最後の位置。1 件ずつは出さない) / `leave` / `drop` / `Ended` を出す。
  - 自動判定の行: 「ドラッグ中に over が届いた: はい (最初の over は開始から n ms) / いいえ (Ended の後にまとめて n 件)」、
    「順序: drop → Ended ✔ / ✘」、「開始時の座標のずれ: n px」。
  - 「ログをコピー」ボタン (クリップボードへ。Issue やチャットに貼ってもらう)。
- スパイクのビルドは、ユーザーの普段のアプリとぶつからないよう **別のアプリとして** 作る:
  `--config '{"identifier":"com.tainakanchu.crateforge.dragspike","productName":"Crateforge Drag Spike"}'`
  (データフォルダが分かれてライブラリの DB に触れない。単一インスタンスのプラグインで既存のアプリに吸収されない)。
  パネルは DB を使わない。

### 12.3 CI でのビルド

- **今日の状態**: `release.yml` は `workflow_dispatch` を持ち、任意のブランチを指定して手動実行できる
  (`gh workflow run release.yml --ref spike/drag-out`)。Windows (exe / ポータブル zip / インストーラ)・Linux・macOS (arm64, 未署名 dmg) を
  ビルドして artifact (30 日) に上げ、Release を作るジョブはタグのときだけなので **Release は作られない**。
  つまり今すぐでもブランチから Windows / macOS のテスト用ビルドは作れる。
  ただし Android の署名付き APK (`build-android`。本番のキーストアの secrets を使う) と Linux まで走り、時間と資源を使う。
  また identifier を変えるには release.yml の `tauri build` の引数を変える必要がある。`ci.yml` は Windows でも `cargo check` だけで、成果物は作らない。
- **推奨**: スパイクのブランチにだけ `.github/workflows/drag-spike.yml` を置く (main には入れない)。
  - 起動: `on: push: branches: ["spike/drag-out"]` (+ `workflow_dispatch`)。`workflow_dispatch` は既定ブランチに無いワークフローでは
    使えないが、`push` の起動ならブランチにだけあるワークフローでも動く。
  - ジョブ: Windows (`windows-latest`) と macOS (`macos-15`) の 2 つだけ。手順は release.yml の build / build-macos を写し
    (macOS は libdiscid のビルドを含む)、`VITE_DRAG_SPIKE=1` と上記の `--config` を付けて
    Windows は `pnpm tauri build --no-bundle` → `crateforge.exe` を、macOS は `pnpm tauri build --bundles app` → `.app` を `ditto -c -k` で zip にして、
    `actions/upload-artifact` (保持 7 日) に上げる。署名・Release・Android は無し。`permissions: contents: read`。
  - ユーザーの手順: Actions の該当の実行から artifact を落とす。Windows は exe をそのまま実行 (SmartScreen の「詳細情報 → 実行」)。
    macOS は未署名なので、展開した `.app` を右クリック → 開く (または `xattr -dr com.apple.quarantine <app>`)。

### 12.4 ユーザーに記録してもらうこと

各項目で「ログをコピー」の内容を添えてもらう。表は Windows / macOS それぞれで埋める。

**A. イベントの流れ** (1 ファイル。方式ごと: Windows は `taoHandler` / `msgWindow` / `staThread`、macOS は 1 つ)

| # | 手順 | 記録 |
|---|---|---|
| A1 | 掴んでパネル内を 3 秒動かし、箱 2 の上で 2 秒止めてから落とす | 箱の色がドラッグ中に変わったか / 自動判定「over が届いた」/ 止めている間の over の回数 / 「drop → Ended」 |
| A2 | 掴んでリストの下端で止める | ドラッグ中にスクロールしたか、止まらずに続いたか |
| A3 | 掴んでウィンドウの外へ出し、戻って箱 1 に落とす | leave / enter が出たか、自己ドロップになったか |
| A4 | ドラッグ中に再生中の曲・シークバー | 止まったか |
| A5 | ドロップ直後に別のボタンをクリック、テキストを範囲選択 | 普通に効いたか (押しっぱなし扱いにならないか) |
| A6 | 表示倍率 100% と 150% (Win) / Retina と外部モニタ (mac) で A1 | 自動判定「座標のずれ」の px、ハイライトの位置が合っているか |

**B. ドロップ先** (1 ファイルと 3 ファイル (別々のフォルダから)。マスク 2 種類それぞれで。`msgWindow` (または A で良かった方式) で)

| # | ドロップ先 | 記録 (マスクごとに) |
|---|---|---|
| B1 | エクスプローラー / Finder、**ライブラリと同じボリューム** のフォルダ | 受けたか、コピー / 移動 / ショートカット、元ファイルが残ったか |
| B2 | 同、別のボリューム | 同上 |
| B3 | B1 で Shift / Ctrl / Alt (Win)、Cmd / Option / Cmd+Option (mac) を押しながら | 同上 (カーソルの形も) |
| B4 | ごみ箱 (デスクトップ / Dock) | 受けたか、元ファイルが残ったか |
| B5 | Traktor のデッキ A | 読み込まれたか |
| B6 | Traktor のブラウザ (プレイリスト / Explorer 欄) | 追加されたか |
| B7 | rekordbox のコレクション / プレイリスト / デッキ | 同上 |
| B8 | Serato のクレート / デッキ | 同上 |
| B9 | 「存在しないパスを 1 件混ぜる」で B1・B5 | エクスプローラー / Finder のエラーの出方 (残りはコピーされたか、全体が止まったか)、DJ ソフトの反応 |

**C. 量** (`msgWindow` (または A で良かった方式)、マスクは copy)

| # | 手順 | 記録 |
|---|---|---|
| C1 | フォルダから 1,000 件でパネル内へドラッグ | ログの「invoke → UI スレッドで開始 → 最初の enter」の ms、ドラッグがカクつくか |
| C2 | 1,000 件を別ボリュームのフォルダへ | 全部コピーされたか、ドラッグ画像の見た目 (mac は件数バッジ) |

使っていない DJ ソフトは「未確認」でよい。結果はこのメモの §12.5 に表で残す (スパイクのブランチは消す)。

### 12.5 スパイク結果 (Windows 11 実機・表示倍率 150% (dpr 1.5)、2026-12)

ユーザーが `spike/drag-out` のビルドを Windows 11 で動かし、ログを共有してもらった結果。macOS は実機が無いため未実施。

**A. イベントの流れ** (`msgWindow` と `staThread` の両方)

| 項目 | 結果 |
|---|---|
| ドラッグ中に drag-drop イベントが JS へ届くか | **届く**。`enter` / `over` がドラッグ中に届き、`over` は毎秒 50〜70 回。最初の `over` は `DoDragDrop` に入ってから 5〜13 ms |
| 自己ドロップの順序 | **drop → Ended** の順 (drop から Ended まで 0.3〜6 ms) |
| 座標の換算 | `position ÷ devicePixelRatio` で正しい (開始位置とのずれ 1〜10 px。マウスの移動ぶんだけ) |
| 開始の遅れ | invoke から最初の `enter` まで 8〜14 ms |
| ボタンの確認 | 最初の `QueryContinueDrag` の keyState = 1 (左ボタン)。`DoDragDrop` 直前のボタン確認で問題なし |

**B. ドロップ先** (マスク COPY | LINK で Traktor のデッキへ)

- Traktor は自分用の形式 `native-instruments.<guid>` を問い合わせた (載せていない。問題なし)。ドラッグ画像のヘルパー経由で
  Shell IDList Array / DropDescription / IsComputingImage なども問い合わせ、内側のシェルのデータオブジェクトはエラーを返した (問題なし)。
- フィードバックは受け付けない場所で NONE、受け付ける場所で COPY に切り替わり、最終の effect は **COPY**、結果は dropped で、
  **曲はデッキに読み込まれた**。
- → Traktor は COPY を選ぶので、マスクは設計どおり **コピーのみ (`DROPEFFECT_COPY`)** にする。
- 未確認 (§13 の実機確認で見る): コピーのみのマスクでの Traktor、エクスプローラーへのドロップ (同じ / 別のボリューム・修飾キー・ごみ箱)、
  rekordbox / Serato、1,000 ファイル (C)、見つからないパスを含むドロップ (B9)。

**決めたこと**

- Windows の方式は **(a) メッセージ専用ウィンドウ** (`msgWindow`)。UI スレッドで動くので、スレッドをまたぐアパートメントの問題
  ((b) の `AttachThreadInput` の副作用) が無い。COM オブジェクトは UI スレッドだけで使うので `#[implement(.., Agile = false)]`。
  `GetCanonicalFormatEtc` は `ptd = NULL` にして `DATA_S_SAMEFORMATETC` を返す。
- マスクはコピーのみ (上記)。
- "Shell IDList Array" (`CFSTR_SHELLIDLIST`) は **載せない**: シェル (ドラッグ画像のヘルパー) が問い合わせたが、エクスプローラーと
  Traktor は `CF_HDROP` で受ける。IDList を作るには `ILCreateFromPathW` (ファイルの実在が要る) か `SHSimpleIDListFromPath`
  (実在しない項目の不完全な PIDL) が要り、「開始の経路でファイルにアクセスしない / 実在しなくても始められる」方針 (§5) と合わないため。
- 範囲 (ユーザーの既定の決定。後で変えられる): Up Next の行も外へドラッグできる (Q4)。Albums 表示の展開した曲の行と Artists の
  アルバム展開の曲の行もドラッグできる (後からの追加の決定。§1.1)。カードごとのドラッグは範囲外 (Q5)。
- macOS は実機が無いので、上流の `drag` クレートの macOS 実装 (広く使われている) にできるだけ近い形で入れ、未確認として残す
  (`NSDraggingItem` × 1,000 件の重さ (R3)・件数バッジ (R7)・見つからないファイル (R6) も未確認)。

---

## 13. 実機確認 (本実装の後。Linux 以外はここでは確かめられない)

ここ (CI・開発環境) で確かめられるのは Linux (WebKitGTK) とテストだけ。以下は Windows 11 と macOS の実機で行う。
スパイクで確かめた項目も、本実装で崩れていないかをもう一度見る。

| # | 手順 | 期待 | Win | mac | Linux |
|---|---|---|---|---|---|
| 1 | 1 曲をエクスプローラー / Finder の **ライブラリと同じボリューム** のフォルダへ | コピーされる。元ファイルは残る | ☐ | ☐ | ☐ |
| 2 | 同じことを **別のボリューム** へ | コピー | ☐ | ☐ | ☐ |
| 3 | 1 と同じで修飾キーを押しながら / ごみ箱へ | スパイクで確かめた挙動 (どの場合も元ファイルは残る) | ☐ | ☐ | — |
| 4 | 別のフォルダにある曲を含む 50 曲を選んでエクスプローラーへ | 全部コピー | ☐ | ☐ | ☐ |
| 5 | DJ ソフト (スパイクで確かめたもの) のデッキ / ブラウザへ | 読み込まれる / 追加される | ☐ | ☐ | — |
| 6 | サイドバーの通常プレイリストへ | ホバーでハイライト、ドロップで追加・トースト。スマート / フォルダ / 表示中のプレイリストは受けない | ☐ | ☐ | ☐ |
| 7 | 手動順のプレイリストで並べ替え (上・下・末尾の余白、長いリストで上下端に止めたままの自動スクロール) | 挿入線が追従し、ドロップ位置へ移動。書き込みは 1 回 | ☐ | ☐ | ☐ |
| 8 | Crate へ (一覧から / Similar から)、Crate 内の並べ替え (Esc で戻る)、Up Next の並べ替え | 追加は今と同じ。Crate の並べ替えはドロップで確定 | ☐ | ☐ | ☐ |
| 9 | ドラッグ中に Esc | 何も起きない。挿入線・ハイライトが消える。次のクリックが普通に効く | ☐ | ☐ | ☐ |
| 10 | ウィンドウの外へ出してから戻ってプレイリストへ | 追加される (取り込みのオーバーレイは出ない) | ☐ | ☐ | ☐ |
| 11 | ウィンドウの外へ出して戻り、何も無い場所へドロップ | 何も起きない (取り込まれない) | ☐ | ☐ | ☐ |
| 12 | 表示倍率 150% (Win) / Retina (mac) / 外部モニタ (倍率違い) へウィンドウを移して 6・7 | ホバー位置とハイライト・挿入線がずれない | ☐ | ☐ | ☐ |
| 13 | エクスプローラーから音声ファイルをドロップ (自己ドラッグの直後にも) | 今と同じく取り込み | ☐ | ☐ | ☐ |
| 14 | ファイルの無い曲・見つからない曲を含む選択を外へ | ある曲がコピーされ、運べなかった件数のトースト | ☐ | ☐ | ☐ |
| 15 | 1,500 曲を選んでプレイリストへ / 外へ | プレイリストには 1,500 曲。外へは先頭 1,000 曲 + トースト | ☐ | ☐ | ☐ |
| 16 | ストリームの曲だけを選んでプレイリストへドラッグ | PointerEvent の経路で追加される。外へは出ない | ☐ | ☐ | ☐ |
| 17 | 素早いクリック・ダブルクリック・Ctrl/Shift クリック・★・インライン編集 (F2 中の行・別の行) | 今と同じ。編集中の行からはドラッグが始まらない。ドラッグ後に押しっぱなし扱いにならない | ☐ | ☐ | ☐ |
| 18 | ドラッグ中に再生が続く・シークバーが動く | 止まらない | ☐ | ☐ | ☐ |
| 19 | 日本語・空白・`#`・`%` を含むファイル名 | 正しくコピーされる | ☐ | ☐ | ☐ |
| 20 | ネットワークドライブ上の曲 (切断中を含む) | ドラッグがすぐ始まる。アプリ内へのドロップは普通に効く | ☐ | ☐ | ☐ |

---

## 14. リスク・未決事項

### ユーザーに決めてもらうこと

- **Q2. ローカルのファイルが 1 曲も無い選択** → **決定**: §6.4 の PointerEvent 経路 (推奨どおり。挙動は今と同じ)。
- **Q4. Up Next の行も外へドラッグできるようにするか** → **決定 (既定)**: 対象にする。後で変えられる。
- **Q5. Albums / Artists からのドラッグ** → **決定**: 展開した曲の行 (`CovTrackRow`) はドラッグできる。アルバム / アーティストのカードごとの
  ドラッグ (アルバムごと Traktor へ等) は範囲外で、今後の課題。
- **Q6. (a)・(b) のどちらも駄目だった場合** → 不要 (スパイクで両方動いた。§12.5)。

(旧 Q1「HTML5 ドラッグは Windows / macOS で動いているか」はソースで確定したので削除。旧 Q3「1,000 曲の上限をアプリ内にも掛けるか」は
アプリ内に上限を掛けない設計にしたので削除。§15)

### リスク

- **R1. Windows のスレッドの置き方。** → 解消 (スパイクで (a) でドラッグ中に `over` と Channel が届くことを確認。§12.5)。
- **R2. DJ ソフトの受け方。** Traktor は COPY | LINK のマスクで COPY を選んだので、コピーのみで受けるはず。コピーのみのマスクでの
  Traktor と、rekordbox / Serato は §13 で確かめる (受けないものがあれば LINK / Generic を足すか検討)。
- **R3. macOS の量。** `NSDraggingItem` × 1,000 件を UI スレッドで作る時間と、ドラッグ中の描画の重さ。スパイクで測り、上限を下げるか
  2 件目以降の画像を省く。
- **R4. 座標の単位。** §1.2 の表は wry 0.55.1 のソースから読んだもの。Tauri / wry の更新で変わりうる。開発ビルドの警告 (§7.3) と
  §13-12 で確認する。`Cargo.lock` の wry / tao を上げるときはこのメモ (§1.2・§1.2.1) を見直す。
- **R5. ドラッグ後の WebView2 のマウス状態。** `DoDragDrop` がマウスを捕まえるので、WebView2 が `mouseup` を受け取らず
  「押したまま」と思い込むことがある ((b) の方式で特に)。スパイクの A5 で確かめる。出たら `Ended` の後に JS 側のジェスチャ状態を必ず戻し、
  `buttons === 0` の `pointermove` を「離した」とみなす。それでも残るなら Rust から webview の HWND へ `WM_LBUTTONUP` を送る。
- **R6. 見つからないファイルを含むドロップ。** macOS は開始時に一覧が決まるので、見つからないファイルも Finder に渡る。Finder がコピー全体を
  止めるようなら (スパイク B9)、macOS だけ `NSPasteboardItem` のデータプロバイダ (ドロップ時に URL を渡す) にして、確認が終わっていれば除く。
- **R7. ドラッグ画像。** macOS の件数バッジと自前のバッジの重複 (§6.3) は見た目だけの問題。スパイクで確認する。

---

## 15. レビュー反映 (2026-12)

敵対的レビューの指摘と対応。「確認」はクレートのソース (drag 2.1.1 / tauri-plugin-drag 2.1.1 / wry 0.55.1 / tauri 2.11.2 /
tauri-runtime-wry 2.11.2 / tao 0.35.3) を読んで指摘の前提を確かめた結果。

| # | 指摘 | 確認 | 対応 |
|---|---|---|---|
| B1 | Windows: `run_on_main_thread` 内の `DoDragDrop` は tao のハンドラの中で走り、tao はハンドラが戻るまで全イベント (wry の `IDropTarget` が proxy で投げるものや emit を含む) を溜める → ドラッグ中にホバー・自動スクロールが出ない。tao の外 ((a) メッセージ専用ウィンドウ / (b) STA スレッド + `AttachThreadInput`) で呼び、スパイクで決める。R1 の「ホバーなし」の代案は消す | 正しい。tao `runner.rs` の `should_buffer` / `send_event`、`tauri-runtime-wry` の drag-drop リスナー (`proxy.send_event`) と `Message::Task` の実行箇所で確認。`Channel::send` (`eval`) も同じ経路で溜まる | **採用**。§1.2.1 に経路を記述、§3.3 に (a) / (b)、R1 を書き換え。両方駄目なときの代案は「ホバーなし」ではなく「ウィンドウ内は PointerEvent、外へ出たら OS ドラッグ」とし、案 3 の変更なのでユーザーに相談 (Q6) |
| B2 | アプリ内ドラッグをファイルの実在に依存させない。開始の経路で同期の stat・1 秒の期限・放置スレッドをやめ、ローカルのパスがある曲は全部運び、実在確認はトースト用に非同期。パスが 1 つも無い選択だけは PointerEvent のアプリ内ドラッグ。Windows のデータオブジェクトは実在を要求しないもの (自前の `CF_HDROP`、`canonicalize` なし) | 正しい。上流 Windows は `dunce::canonicalize(f)?` で 1 件でも無いと全体がエラー | **採用** (一部補足)。§5 で開始の経路からファイルアクセスを除いた。補足 2 点: (1) DB の `file_exists = 0` はファイルにアクセスせず分かるので外へのペイロードからは除く (アプリ内には影響しない)。(2) Windows の `GetData` は確認が終わっていれば見つからないパスを除いて返す。macOS は除けないので Finder の挙動をスパイク (B9) で確かめる (R6)。パスが無い選択は §6.4、Q2 は推奨を「PointerEvent 経路」に変更 |
| B3 | Step 0 として使い捨てのスパイクを Windows / macOS で: ドラッグ中のイベントの流れ、Traktor / rekordbox / Serato のデッキとブラウザへの COPY と COPY\|LINK (Win)・Copy と Copy\|Generic (mac)、エクスプローラー / Finder の同じボリュームで各マスクがコピーのままか、Shift / Cmd / ごみ箱。マスクは結果で決める | — | **採用**。§12 にスパイク計画 (作り・CI・記録表)、§3.4 でマスクを未決に |
| M1 | JS の推測によるセッション管理をやめ、Rust の `AtomicBool` を正に。Ended を drop と同じ FIFO で送り (JS は drop → Ended の順に見る)、パスの照合・paths の送信・500 ms の猶予・10 分のタイマーを削除。`is_drag_active` の見張りは残す | 正しい。drop は wry → `proxy.send_event`、`DoDragDrop` が戻る / `endedAtPoint` はその後。注意点として、メインスレッドから `Channel::send` すると `send_user_message` がキューを通さずその場で `eval` するので、Ended は **メインスレッド以外から** 送る必要がある | **採用**。§5-8、§7.1。見張りは `enter` / `pointerdown` / `focus` で問い合わせる形に |
| M2 | データオブジェクトの組み立てを UI スレッドの外で。`DoDragDrop` の直前にボタンを再確認。スパイクで 1,000 ファイルを測る。コマンドはすぐ戻り (状態は Channel)、ドロップまでワーカーを塞がない | 正しい。上流は UI スレッドで `ILCreateFromPathW` × 件数と Shell の配列を作る | **採用** (形を調整)。COM / AppKit のオブジェクト自体はアパートメントの都合で UI スレッドで作るが、中身 (`DROPFILES` のバイト列・画像の画素・パス文字列) はワーカーで作り、UI スレッドは包むだけ (§5-5)。macOS の `NSDraggingItem` × 件数は UI スレッドでしか作れないので測る (R3) |
| M3 | プラットフォームのコードを `src-tauri/src/drag_out/{windows,macos,gtk}.rs` に MIT / Apache の表記付きで取り込む (`third_party/` とライセンス生成の流儀に合わせる)。windows / objc2 は Cargo.lock の版。`drag` の固定依存はやめる。unwrap・PIDL リーク・ptOffset を直す。`catch_unwind` は不要 | 正しい。`gen-licenses.mjs` は cargo の依存グラフから集めるので、取り込んだコードは手動エントリが要る (libdiscid と同じ) | **採用**。§3.2。`catch_unwind` の代わりに「panic しないコード」を規則にした (wndproc 内の panic は abort になるため)。Shell のデータオブジェクトをやめたので PIDL の問題自体が無くなる。上流の `EnumFormatEtc` 未実装も直す |
| M4 | `dragDropEnabled = true` で HTML5 DnD が Windows / macOS で壊れていることはソースで確定した事実として書く。CHANGELOG の「修正」は妥当 | 正しい。Windows は `RevokeDragDrop` + `CF_HDROP` 以外を無視、macOS は Tauri のリスナーが常に `true` を返すので WKWebView の `super` が呼ばれない | **採用**。§1.2 の帰結を確定に、旧 Q1 を削除、§10.3 |
| M5 | 自動スクロールは leave / drop / Ended まで最後の位置で続ける。1 秒のタイムアウトはやめる (GTK の `drag-motion` は動いたときしか来ない) | 正しい。wry GTK は `drag-motion` シグナルでだけ `Over` を出す | **採用**。§7.3 |
| M6 | アプリ内ドラッグの ID には上限を掛けない。上限はファイルのペイロードだけ (先頭 1,000 ファイル + トースト)。macOS の `NSDraggingItem` ごとのコストを確かめ、必要なら mac の上限を下げる | 正しい。上流 macOS はファイルごとに `NSDraggingItem` を作り、それぞれに画像を載せる | **採用**。§5-3、§7.1、§10.1 (「1,000 曲を超える選択はドラッグできない」という旧案の仕様変更は無くなった)。旧 Q3 を削除 |
| 小 1 | macOS は `NSEvent` を合成するので `pointermove` の後の `invoke` で問題ない | 正しい (`mouseEventWithType(LeftMouseDragged, mouseLocationOutsideOfEventStream, ..)`) | **採用**。§6.1 に記述。旧 R6 は削除 (ボタン確認だけ残す) |
| 小 2 | `noHtml5Dnd` の検査が `draggable={false}` (`Cover.tsx`) に引っかからないように | 正しい | **採用**。§8 |
| 小 3 | インライン編集中は行ごとドラッグさせない (今の `draggable={!editing}`) を保つ | 正しい | **採用**。§6.1 |
| 小 4 | Crate のライブ並べ替え → プレビュー + ドロップ確定は挙動の変更なので §10 に載せる | 正しい (`onDragOver` が毎回 `reorderCrate`) | **採用**。§10.1 / §10.2 / §10.3 に仕様変更として記載 |
| 小 5 | スパイクの前に Shift / Cmd の挙動をガイドで約束しない | 正しい | **採用**。§3.4、§10.2 |
| 小 6 | ui-spec はコードと同じ変更で編集する。設計メモはまだ仕様だと名乗らない | 正しい (CLAUDE.md の手順とも合う) | **採用**。冒頭の位置づけ、§10 冒頭、§11 の各 Step に仕様書の更新を割り当て |

却下した指摘は無い。B2・M2・M3 は前提を確かめたうえで、上の「対応」欄の補足どおり形を調整して採用した。

---

## 16. 実装の記録 (2026-12)

スパイクの結果 (§12.5) を受けて Step 1–8 をまとめて実装した。設計からの違いと、その理由。

### 16.1 ファイルの置き場所

| 役割 | ファイル |
|---|---|
| ファイルの一覧を決める純粋ロジック (判定・上限・重複除去・`DROPFILES`・`file://` URI・見つからないパスの除外) | `src-tauri/src/drag_out/paths.rs` |
| 共通の型 (`DragOutEvent`・`ACTIVE`・`EndNotifier`・`DragJob`・画像) | `src-tauri/src/drag_out/mod.rs` |
| 各 OS の実装 (`drag` 2.1.1 から取り込んで直したもの) | `src-tauri/src/drag_out/{windows,macos,gtk}.rs` |
| コマンド `start_track_drag` / `is_drag_active` / `active_drag_id` / `force_end_drag` | `src-tauri/src/commands/drag_out.rs` |
| DB のクエリ `for_each_drag_location` | `src-tauri/src/db/tracks.rs` |
| 座標・しきい値・挿入位置・自動スクロール・ドロップ先の判定 (純粋) | `src/lib/dragGeometry.ts` |
| セッションの状態機械 (純粋) | `src/lib/selfDrag.ts` |
| 実行部 (登録表・ホバー・自動スクロール・Tauri イベントの振り分け・PointerEvent の経路・見張り) | `src/lib/selfDragController.ts` |
| ジェスチャ・ドロップ先の登録 (`useTrackDragGesture` / `useSelfDropTarget` / `useSelfDragSession`) | `src/hooks/useSelfDrag.ts` |
| ドラッグ画像 | `src/lib/dragImage.ts` |

### 16.2 設計からの違い

- **パスの引き方** (§5-2): 1,000 件ずつのクエリではなく、`json_each` + `LEFT JOIN` の **1 回のクエリ** を引数の順に読み、
  ファイルが 1,000 件集まったらそこで読むのをやめる (残りの行は読まない)。`over_cap` は「読まなかった曲の数」で、
  そのうちファイルが無い曲も区別せずに数える (トーストの「1,000 曲を超えたぶん」)。一時再生曲 (負の ID。「このアプリで開く」) は
  レジストリのパスを使う。
- **終了の知らせ方**: `ACTIVE` のガードと Channel の送り口を `EndNotifier` にまとめた。`finish` で `ACTIVE` を戻してから `Ended` を送り、
  呼ばれずに落とされた場合 (macOS でコールバックが来ないままソースが解放された・ジョブが UI スレッドに届かなかった) も Drop で
  `Ended(cancel)` を送る。Channel への送信はドラッグごとの転送スレッド 1 本から (メインスレッド以外・送る順も固定)。
- **`Started` はボタンの確認より前に送る** (ワーカーで一覧が決まった時点)。UI スレッドでボタンが離されていたと分かったら、その後に
  `NotStarted(buttonReleased)` が来る。JS はどちらの順でも閉じる。
- **画像**: Windows は PNG の画素へのデコード (乗算済み BGRA) もワーカーで行い、UI スレッドはビットマップを作るだけ。
- **購読の場所** (§7.2): 新しい `useNativeDragDrop` は作らず、既存の `useFileDropImport` の購読の先頭で
  `handleNativeDragEvent` に回す形にした (購読はアプリで 1 つのまま。変更が小さい)。
- **ドロップ先の判定**: `elementFromPoint` の要素から外側へ `data-drop-kind` を順にたどり、**最初に受け付けるもの** を使う
  (Crate 以外から Crate の行の上へ運んだときは、Crate のリスト全体が受ける)。受け付ける条件は純粋関数 `acceptsDrop`。
- **運ぶ元** (`source`): `tracks` / `albums` / `artists` / `similar` / `crate` / `queue`。プレイリストと Crate (リスト全体) は
  Crate 自身以外のどこから運んだ曲でも受ける (Up Next の行から Crate へ、なども追加できるようになった)。
- **Up Next の並べ替え**: Crate と同じく、ドラッグ中は表示だけ動かし、**行の上でドロップしたときだけ** `moveQueueItem` を 1 回呼ぶ。
  Esc・外へのドロップ・行の無い場所へのドロップでは元に戻る (従来の HTML5 では dragend で常に確定していた)。
- **ジャンルチップの並べ替え**: ColumnPicker と同じく、ポインタの下のチップへ移るたびにその位置へ動かす (ライブ。従来はドロップ時)。
- **ドラッグ直後のクリック**: ドラッグの終了から 300 ms 以内の `click` はウィンドウ全体で捨てる (行に限らない)。
- **Albums / Artists**: 展開した曲の行 (`CovTrackRow`) もドラッグできる (§1.1 の決定)。Albums は選択中の行なら **そのアルバムの選択中の曲
  (アルバムの曲順)**、未選択ならその曲だけ (選択もそこへ移す。右クリックの対象と同じ規則)。Artists の曲の行には選択が無いので、その曲だけ。
  これらの一覧はドロップ先ではない。

### 16.3 未確認 (実機が無い / CI で確かめられない)

- macOS 全体 (§12.5)。`aarch64-apple-darwin` の型検査だけ通している。
- Windows: コピーのみのマスクでの Traktor・エクスプローラー・rekordbox / Serato、1,000 ファイル、見つからないパスを含むドロップ。
- Linux (GTK): 開発環境に画面が無いので、ビルドと単体テストだけ。

### 16.4 実装後のレビューで直したこと (2026-12)

- **パスの判定の panic**: `classify` が `file://` かどうかを `raw[..7]` で見ていて、7 バイト目が複数バイト文字の途中に来るパス
  (`C:\音楽\…` など) で panic していた (準備のスレッドが落ち、ドラッグが黙って取り消される)。`raw.get(..7)` に直し、テストで固定した。
- **ドロップの順序**: 実行部がドロップのときに `leave` を `drop` より先に呼んでいて、hover で決めた挿入位置を `leave` で消す
  一覧の手動並べ替えが、ドロップしても何も起きなかった。ドロップは **ドロップ位置で hover → drop → leave** の順にした
  (hover はフレームごとにまとめているので、ドロップ位置で hover をやり直してから drop する)。
  `tests/desktop/selfDragController.test.ts` で固定した。
- **見張りと取り込みのオーバーレイ**: 見張りでセッションを捨てたときに取り込みのオーバーレイへ回す `enter` は、そのドラッグがまだ
  ウィンドウの上にあるものだけにした (`leave` / `drop` の後や次のドラッグの開始で忘れる)。`Ended` が届く直前に見張りの答えが
  返ったときに、自分のドラッグのパスでオーバーレイが出たままになるのを防ぐ。
- **Windows**: `DoDragDrop` が `DRAGDROP_S_DROP` でも effect が `NONE` (離した場所が受け付けなかった) なら `Ended(cancel)` にした
  (macOS の `operation != None` と同じ扱い。運べなかった曲のトーストを出さない)。`GetCanonicalFormatEtc` は入力を写してから
  `ptd = NULL` にする (出力を未初期化のまま成功コードを返さない)。
- Windows / macOS の型検査は、`drag_out/` に加えてコマンド (`commands/drag_out.rs`) と `lib.rs` の登録・`setup` の呼び出しも
  Tauri を依存に入れた作業用クレートで通した (`x86_64-pc-windows-msvc` / `aarch64-apple-darwin`)。

### 16.5 2 回目のレビューで直したこと (2026-12)

- **自動スクロールの条件**: `data-drag-autoscroll` の領域は、そのドラッグを **受け付けるドロップ先がある** ときだけ動かす
  (領域自身が受け付ける = 並べ替えの一覧・Crate、または中に受け付けるドロップ先 = プレイリストの行など)。並べ替えできない表示の
  一覧の端でドラッグを始めても、一覧が動かなくなった。動き出したら従来どおり `leave` / `drop` / `Ended` / 端から外れるまで続ける。
- **サイドバーのプレイリスト** (`.cb-pl`) にも自動スクロールを付けた (上の条件で、受け付けるプレイリストがあるときだけ)。
- **残ったドラッグの逃げ道**: OS が終わりを知らせない (Wayland の GTK で `drag-end` が来ないなど) と `ACTIVE` が残り、次のドラッグが
  `busy` に、外からの取り込みも自分のドラッグとして捨て続けていた。`EndNotifier` の中身を共有にして、OS のドラッグを始める
  呼び出しの直前に `mark_in_os` した (準備中は対象外) ものを、コマンド `active_drag_id` / `force_end_drag(id)` で `Ended(cancel)` にできる
  ようにした (後から OS が終わりを知らせても何も送らない。`Ended` は 1 回のまま)。JS が呼ぶのは「OS のドラッグ中ではありえない」
  **証拠** があるときだけ: ウィンドウ内の `pointerdown` か、ボタンを離した `pointermove` (OS のドラッグ中は OS がマウスを持つので
  どちらも来ない。ポインタがウィンドウの外にあるときは何も来ないので、時間だけでは終えない)。さらに OS ドラッグのセッションがあれば、
  Started 済みで drag-drop イベントが 1.5 秒来ていないこと。id で終えるので、間に始まった次のドラッグは終えない。
  Rust 側の時間切れ (ボタンを離してから一定時間で終える) は入れていない (JS の逃げ道で足りるため)。GTK で `drag-end` が来ないまま
  終えた場合、そのドラッグのシグナルハンドラは次のドラッグの `drag-end` まで残る (害は無い)。
- **開始待ちの時間切れの後の Started**: JS が 3 秒で諦めた後に Rust の準備が終わって Started が来たら、そのセッションを開き直す
  (`reopened`。ドラッグ中かどうかは Rust が正。開き直さないと、自分のドラッグを外部のドラッグとして取り込んでしまう)。
  別のセッションが始まっていれば開き直さない (そちらは `busy` で閉じる)。
- **ドラッグ直後のクリック** (§16.2): 捨てるのは、実際にドラッグした後 (`Ended`・見張りで閉じた OS ドラッグ、アプリ内の pointer の
  ドラッグ) だけにした。`NotStarted(buttonReleased)` (しきい値を超えてすぐ離した) や時間切れの後のクリックは捨てない。
- **macOS のドラッグ画像**: `NSImage` の大きさを 64×64 pt に決めた (`setSize`)。JS の PNG は `devicePixelRatio` 倍の画素なので、
  画素数のままだと Retina で 2 倍の大きさに出ていた。
