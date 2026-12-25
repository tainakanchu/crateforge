# 操作履歴と元に戻す (#126)

## 目的

ユーザーが行った変更を時系列で残し、取り消せるものは取り消せるようにする。
曲の一括編集・プレイリストの組み替えなど、気づいてから戻したい操作を安全に戻すのが主眼。

- 第 1 段: メタデータ・評価・タグ・プレイリスト・スマート条件。
- 第 2 段: ファイル移動 (整理・参照先の付け替え) と writeback の条件付き Undo、母艦への送信・退避・曲の削除の記録。

## 記録

- `activity_log` テーブルに 1 ユーザー操作 = 1 行で記録する。
- デスクトップ (Tauri コマンド) と HTTP API (LAN / ローカル) の両方を記録し、出所を `source` (`desktop` / `api` / `sync`) に持つ。
  federation の操作 (writeback / 母艦への送信 / 退避) は `sync`。ローカルの編集と履歴で混ざらないようにし、トーストも出さない。
  API は 1 リクエスト = 1 件 (一括 PATCH も 1 件)。
- 対象は persistent ID (曲・プレイリスト) で識別する。persistent ID の無い古い行は行 ID で引く。
- 記録するのは実際に変わった項目だけ (Tags の追加で既に付いていた曲は含めない)。

### kind

`track_edit` / `rating` / `genre_tags` / `tags` / `playlist_tracks` / `playlist_rename` / `playlist_create` /
`playlist_delete` / `playlist_folder_delete` / `smart_criteria` / `artwork` / `undo` /
`track_location` (参照先の付け替え) / `track_delete` / `sync_writeback` / `sync_push` / `sync_push_analysis` / `sync_evict`

整理によるファイル移動は、それを起こした編集 (`track_edit`) の中に `TrackLocation` として入る。

### Undo 可 / 不可

- Undo 可: 曲メタデータ編集 (Key 上書き含む)、評価、ジャンルタグ、Tags、プレイリストの曲の追加 / 削除 / 並べ替え / 全置換、
  プレイリスト名変更、プレイリスト作成、単体 (フォルダでない) プレイリストの削除、スマート条件の変更。
- 条件付き: ファイル移動 (整理)、参照先の付け替え、writeback の pull。下の「ファイル移動」「federation」を参照。
- 記録のみ (Undo 不可、`undo_reason` に理由): アートワークの設定 / 削除 (画像は保存しない)、フォルダの削除、
  取り消し操作そのもの (やり直しは無い)、対象が 5000 件を超える操作 (before / after を保存しない)、
  曲の削除 (ファイルごと「ファイルを削除済み」/ ライブラリからのみ「曲の情報を保存していないため」)、
  母艦への曲・解析の送信 (「母艦へ送信済み」)、退避 (「ファイルを削除済み」)。
- 記録しない: follow の再同期 (`sync_resync`)。母艦の状態に合わせる自動追従で、ユーザーの変更ではない。戻しても次の再同期で上書きされる。

### Change の種類

`TrackField` / `TrackTag` / `PlaylistTracks` / `PlaylistName` / `PlaylistCreated` / `PlaylistDeleted` / `SmartCriteria` / `Artwork` に加えて:

| 種類 | 中身 | Undo |
| --- | --- | --- |
| `TrackLocation` | `from` / `to` / `moved` (実ファイルを動かしたか) / `size` / `mtime` (移動後のファイルの指紋) | 条件付き |
| `PathRemap` | パスの一括付け替え (#88): `from` / `to` (正規化した先頭) / `tracks` (書き換えた track_id) / `library_root` (整理先フォルダも書き換えたときの前後) | 条件付き |
| `MasterTrackField` | writeback で母艦へ送った曲の項目 (送る前の母艦の値 → 送った値) | しない (衝突 `sent`) |
| `MasterPlaylist` | writeback で母艦へ送ったプレイリスト操作 (作成 / 名前 / 曲順) | しない (衝突 `sent`) |
| `TrackEvent` | 曲単位の出来事 (`deleted` / `removed` / `evicted` / `pushed` / `analysisPushed`) | しない |

## テーブル

| 列 | 内容 |
| --- | --- |
| `id` | 主キー |
| `created_at` / `updated_at` | 記録時刻 / 最終更新 (group 合流で進む) |
| `source` | `desktop` / `api` |
| `kind` | 上記の種類 |
| `summary` | 一覧・トースト用の要約 |
| `item_count` | 対象の件数 |
| `group_key` | フロントが渡す合流キー (無ければ NULL) |
| `undo_state` | `available` / `unavailable` / `undone` |
| `undo_reason` | Undo 不可の理由 |
| `payload` | JSON。`changes: [{ target, field, before, after }]` と、復元に要る補助情報 |
| `undone_at` / `undo_activity_id` | 取り消した時刻 / 取り消しの記録の id |
| `undo_of` | `kind = undo` の行が指す元の記録の id |

## 設計判断

### SQLite トリガではなくアプリ層で記録する

- `tracks` / `track_analysis` には、別途トリガで `cache_generation` を進める仕組み (#216) が入る予定。
  ジャーナルが `tracks` にトリガやスキーマ変更を足すと、これと衝突しやすい。
- どの操作を「ユーザー操作 1 件」にまとめるかはアプリ層でしか分からない (Get Info の保存は複数コマンドを呼ぶ、
  一括編集は N 行の UPDATE になる)。トリガだとこの粒度が取れず、ファイルのタグ書き戻しや整理による副次的な更新も拾ってしまう。
- Undo は通常の書き込み経路を通すので、将来のトリガとも自然に整合する。

### persistent ID で識別する

行 ID は DB の作り直し・同期・iTunes 取り込みで変わりうる。persistent ID なら、記録の後に行が作り直されても同じ曲・同じプレイリストを指せる。
persistent ID の無い古い行だけ行 ID で引く。

### 逆操作モデル

履歴を巻き戻すのではなく、**現在の状態に逆の変更を通常の書き込み経路で適用する**。

- 曲メタデータは DB を戻したあと、**記録した操作と同じ範囲で** ファイルのタグを書き戻す。ジャンルタグの操作 (ジャンルだけを書く) の Undo は
  ジャンルのタグだけ、評価だけなら DB だけ、曲の編集は全項目。**整理 (ファイル移動) はやり直さない** (ファイルを動かすのは、記録した移動を元のパスへ戻すときだけ。
  ジャンルの Undo が整理先へのリネームを起こし、それを戻せない、ということを避ける)。`date_modified` が進むので、federation の writeback 差分も自然に変わる。
- タグを書いたあとのファイルサイズ (`file_size_bytes`, #291) は記録しない (メタデータの再読み取りであってユーザーの変更ではない)。
  Undo のタグ書き戻しも通常の書き戻しと同じくサイズを揃え直すので、戻した後も一致する。
- 以前の版で取り込んだ曲のアルバムアーティスト・コンピレーション・ジャンル・M4A の BPM の読み直し (`library::tag_recheck`) も記録しない。
  編集・取り消しのタグ書き戻しの前に済ませ、記録する「変更前」には読み直した後の値 (`TrackEditOutcome::before`) を使う。
  ジャンルタグの操作も同じ。先に読んだ値を使うと、読み直しまで編集として記録され、Undo が読み直す前の値をファイルへ
  書き戻してしまう。
- 既に母艦へ writeback 済みの変更でも、Undo は新しい逆変更として扱われ次回の差分に乗る。履歴と federation が食い違わない。
- Undo 前に、対象の現在値が記録時の「変更後」と一致するか確かめる。食い違う (その後に別の変更が入った / 対象が消えた) 項目があれば
  **既定では何もせず拒否** し、衝突一覧 `{ target, field, expected, current, reason }` を返す。
  `reason` は `changed` (その後に変わった) / `missing` (対象・ファイルが無い) / `occupied` (戻す先のパスに別のファイルがある) /
  `modified` (移動後のファイルのサイズか更新時刻が変わった) / `sent` (母艦へ送信済み)。
  `partial` を指定すると一致する項目だけ戻す。
- Undo 自体も新しい履歴 (`kind = undo`、`undo_of` で元と紐付け) として残り、元の記録は `undone` になる。取り消し済みは再度 Undo できない。
- プレイリスト作成の Undo (= 削除) は、曲・子・スマート条件・名前が作成時 (同じ記録の中の変更を含む) のままのときだけ。変わっていたら衝突。
  削除したプレイリストの復元は `is_user_created` も元に戻す (取り込み・同期で来たプレイリストを、同期の作成対象にしない)。

### 原子性と順序

- **Undo**: 記録の読み取り・衝突の確認・DB を戻す・取り消しの記録・元の記録を `undone` にする、までを 1 つの書き込みトランザクション
  (BEGIN IMMEDIATE) で行う。途中で失敗したら何も変わらず、元の記録は `available` のまま (もう一度試せる)。
  ファイルのタグはトランザクションにできないので **確定した後で** 書き戻す。書き戻しの失敗はログに残し、DB は戻したまま
  (通常の編集のタグ書き戻しと同じ扱い)。DB の書き込み手順 (曲の更新・プレイリストの全置換・評価の一括) は外側のトランザクションに入れ子で入る。
- **記録**: 変更を書いてから記録する (別のトランザクション)。記録の失敗は操作の失敗にしない。ログに残し、id 0・Undo 不可の通知を出す
  (フロントは要約だけの成功トーストを出す)。合流先の読み取りから書き込みまでは 1 つの書き込みトランザクションで、Undo と割り込み合わない。

### group 合流

Get Info の保存のように 1 操作で複数コマンドを呼ぶ場合、フロントが同じ group を渡す。
**同じ group・同じ出所・2 分以内・未取り消しの最新行**に合流させる。

- 同じ曲・同じ項目は最初の `before` を保ち `after` を更新する。
- 合流すると `updated_at` と `item_count` と要約が更新され、デスクトップのトーストは同じものが置き換わる。
- 合流は合流先の payload を読み直して書き直すので、1 操作で呼ぶコマンドの数を少なく保つ。Get Info の保存は、全曲への同じ編集を
  1 コマンド (`update_tracks`) で行い、ジャンル・Tags の変更だけが合流する (曲ごとに記録を書き直さない)。
- 取り消し済みの行には合流しない。合流の途中 (Get Info の保存中) にトーストから取り消すと、そこで group は閉じ、残りのコマンドは新しい記録になる。
- 合流で上限 (5000) を超えて payload を捨てた後も、`item_count` は記録済みの値を下回らない (最後のコマンドの件数で上書きしない)。

### 保持上限・巨大 payload

- 出所 (`desktop` / `api` / `sync`) ごとに最新 1000 件・90 日。記録時に古いものを刈る。件数を出所ごとに数えるのは、API を 1 曲ずつ呼ぶスクリプトの
  記録がデスクトップの履歴を押し出さないため。
- 対象が 5000 件を超える操作は before / after を保存せず、記録だけ残して Undo 不可にする (DB の肥大化を避ける)。
  選択が 5000 曲を超える評価・ジャンルタグ・Tags は、曲の行を読まずに件数だけ記録する (id だけで処理する経路を保つ)。
  5000 曲を超えるプレイリストの曲目の変更は曲順を保存しない。
- 一覧 (`GET /api/activity`・履歴ダイアログ) は payload を読まない。
- 取り消しの `activity-recorded` には、Key の上書き (`keyCamelotUser`) を戻した曲の id (`analysisTrackIds`) を入れる。
  画面はその曲だけ解析結果を引き直す (空なら引き直さない。全曲の再取得はしない)。
- アートワークは画像を保存しない (Undo 不可)。

### プレイリストの曲順も persistent ID で持つ

プレイリストの曲順 (曲目の変更の before / after、削除したプレイリストの曲順) は `{ "pid": "<persistent ID>", "id": <track_id> }` の列で保存する。
persistent ID のある曲はそれで識別し、persistent ID の無い曲だけ track_id で引く。Undo と衝突判定 (いまの曲順が after と同じか、
戻す先の曲が残っているか) は、persistent ID をいまの track_id に解決してから行うので、再取り込みなどで track_id が振り直されても戻せる。

### ファイル移動

- 編集の副作用の整理 (`organizer::relocate_after_edit`) でファイルが動いたら、`Journal::edit_track` が移動前後のパスと
  移動後のファイルの指紋 (サイズ + 更新時刻。音源はコピーしない) を `TrackLocation { moved: true }` で残す。
- Undo の条件: DB の location が `to` のまま、`to` のファイルがあり指紋が同じ、`from` が空いている。満たせば `to` → `from`
  (同じボリュームは rename、別ボリュームはコピーして元を消す) と DB の location を戻してから、メタデータを
  **整理を抑止して** 戻す (`apply_checked_edit_with(.., organize = false)`。タグの書き戻しは行う)。
  抑止しないと、戻したメタデータで整理が動き、元のパスとは別の場所 (同名回避の連番など) へ動いてしまう。
- 指紋が記録時と違っても、アプリ自身が最後に書き換えた指紋 (`activity_file_writes`。タグの書き戻し・アートワークのたびに
  `record_file_size_after_write` が曲ごとに最後の 1 回を残す) と同じなら変更扱いにしない。後の編集・同じ記録のジャンル変更・
  取り消しのタグの書き戻しで「変更済み」にならないため。アプリの外で書き換えられたら (どちらの指紋とも違う) 衝突。
- 元の場所にファイルがあっても、移動後のファイルと同じファイル (大文字小文字を区別しないファイルシステムでの大文字小文字だけの改名・
  ハードリンク。`same_file`) なら空いているとみなし、一時的な名前を経由して付け直す。
- 同じ曲の変更がどれか衝突したら、ファイルは動かさない (メタデータが一部残ったまま元の場所へ戻って、整理の規則と
  ファイルの位置が食い違うのを避ける)。partial では衝突しないメタデータだけ戻す (DB とタグ。ファイルは今の場所のまま)。
- group 合流で同じ曲が続けて動いた (A → B → C) ときは `from` = A、`to` = C。A に戻ったら記録から外す。
- 「ファイルの場所を指定…」(`relocate_track_file`) は `TrackLocation { moved: false }` (kind `track_location`)。
  記録時に `from` のファイルが無ければ (切れた参照の付け直し) 戻せない記録にする (戻すと必ず衝突するため)。
  ファイルは動かさず、今の参照先が `to` のままで `from` にファイルがあるときだけ参照先を戻す (技術情報も元のファイルから読み直す)。

- パスの一括付け替え (`relocate_paths` / `POST /api/admin/library/relocate`) は 1 回 = 1 件の `PathRemap` (kind `track_location`)。
  曲ごとの前後のパスは持たないので、件数は `tracks` の数で数え、5000 件の上限に掛からない (何万曲でも戻せる)。
  戻すときは、今も `to` の下にある曲だけを `to` → `from` で付け替え直す (区切りは `from` の形式。戻す先を別の曲が使っている曲は飛ばす)。
  戻せる曲が 1 曲も無く、整理先フォルダも書き換えたままでなければ衝突 (`changed`)。

### federation

- writeback 1 回 = 1 件 (kind `sync_writeback`、出所 `sync`、要約「母艦へ書き戻し: N 曲、プレイリスト M 件」)。
  失敗で途中終了しても、それまでに成立した分は記録する。
- pull (母艦 → 手元) は通常の `TrackField` で、第 1 段と同じ「今の値が after のままなら before に戻す」。
  戻した値は普通のローカル変更なので、次回の writeback で母艦へ送る差分になる。
- push (手元 → 母艦) とプレイリスト操作は記録のみ (`MasterTrackField` / `MasterPlaylist`)。Undo では衝突 `sent` として出す
  (partial で pull 分だけ戻せる)。pull が 1 つも無い writeback は Undo 不可 (「母艦へ送信済み」)。
- 母艦側を戻さない理由: 母艦の値を戻すと、手元の sync 基準 (`sync_track.base_meta` / selection の基準) も同時に戻さないと、
  次回の 3-way 比較が「母艦が変わった」と判定して古い値を手元へ取り込んでしまう。母艦への PATCH と手元の基準の更新は
  原子的にできず、母艦側でも整理・タグ書き込みが走り、プレイリストの作成の取り消しは母艦のプレイリスト削除になる。
  失敗時の食い違いが大きいので、送った分は戻さず、戻したいときは手元で編集し直して再度書き戻す。

## UI / API

- UI の仕様は `docs/ui-spec.md` の「操作履歴と元に戻す」。
- API: `GET /api/activity` / `GET /api/activity/{id}` / `POST /api/activity/{id}/undo`。
  LAN からは GET のみ。Undo は `PATCH /api/tracks` と同じくループバック専用 (LAN からは `403`)。
  詳細は `website/src/content/docs/guide/api-server.md` と `plugins/dj-curator/skills/build-set/reference.md`。
- コマンドパレット「元に戻す」/ `Ctrl/Cmd+Z`: 出所 `desktop` で `available` の最新の記録を戻す (`latestUndoableActivity`)。
  衝突なら履歴ダイアログで衝突一覧を開く。入力欄の中・ダイアログ表示中の `Ctrl/Cmd+Z` は奪わない。
