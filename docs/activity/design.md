# 操作履歴と元に戻す (#126 第 1 段)

## 目的

ユーザーが行った変更を時系列で残し、取り消せるものは取り消せるようにする。
曲の一括編集・プレイリストの組み替えなど、気づいてから戻したい操作を安全に戻すのが主眼。

- 第 1 段: メタデータ・評価・タグ・プレイリスト・スマート条件。
- 第 2 段 (今回は記録しない): 曲の削除、ファイル移動、同期 (writeback / eviction)。

## 記録

- `activity_log` テーブルに 1 ユーザー操作 = 1 行で記録する。
- デスクトップ (Tauri コマンド) と HTTP API (LAN / ローカル) の両方を記録し、出所を `source` (`desktop` / `api`) に持つ。
  API は 1 リクエスト = 1 件 (一括 PATCH も 1 件)。
- 対象は persistent ID (曲・プレイリスト) で識別する。persistent ID の無い古い行は行 ID で引く。
- 記録するのは実際に変わった項目だけ (Tags の追加で既に付いていた曲は含めない)。

### kind

`track_edit` / `rating` / `genre_tags` / `tags` / `playlist_tracks` / `playlist_rename` / `playlist_create` /
`playlist_delete` / `playlist_folder_delete` / `smart_criteria` / `artwork` / `undo`

### Undo 可 / 不可

- Undo 可: 曲メタデータ編集 (Key 上書き含む)、評価、ジャンルタグ、Tags、プレイリストの曲の追加 / 削除 / 並べ替え / 全置換、
  プレイリスト名変更、プレイリスト作成、単体 (フォルダでない) プレイリストの削除、スマート条件の変更。
- 記録のみ (Undo 不可、`undo_reason` に理由): アートワークの設定 / 削除 (画像は保存しない)、フォルダの削除、
  取り消し操作そのもの (やり直しは無い)、対象が 5000 件を超える操作 (before / after を保存しない)。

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

- 曲メタデータならファイルのタグ書き戻し・整理も通常どおり動く。`date_modified` が進むので、federation の writeback 差分も自然に変わる。
- 既に母艦へ writeback 済みの変更でも、Undo は新しい逆変更として扱われ次回の差分に乗る。履歴と federation が食い違わない。
- Undo 前に、対象の現在値が記録時の「変更後」と一致するか確かめる。食い違う (その後に別の変更が入った / 対象が消えた) 項目があれば
  **既定では何もせず拒否** し、衝突一覧 `{ target, field, expected, current, reason: changed | missing }` を返す。
  `partial` を指定すると一致する項目だけ戻す。
- Undo 自体も新しい履歴 (`kind = undo`、`undo_of` で元と紐付け) として残り、元の記録は `undone` になる。取り消し済みは再度 Undo できない。

### group 合流

Get Info の保存のように 1 操作で複数コマンドを呼ぶ場合、フロントが同じ group を渡す。
**同じ group・同じ出所・2 分以内・未取り消しの最新行**に合流させる。

- 同じ曲・同じ項目は最初の `before` を保ち `after` を更新する。
- 合流すると `updated_at` と `item_count` と要約が更新され、デスクトップのトーストは同じものが置き換わる。

### 保持上限・巨大 payload

- 最新 1000 件・90 日。記録時に古いものを刈る。
- 対象が 5000 件を超える操作は before / after を保存せず、記録だけ残して Undo 不可にする (DB の肥大化を避ける)。
- アートワークは画像を保存しない (Undo 不可)。

### プレイリストの曲順も persistent ID で持つ

プレイリストの曲順 (曲目の変更の before / after、削除したプレイリストの曲順) は `{ "pid": "<persistent ID>", "id": <track_id> }` の列で保存する。
persistent ID のある曲はそれで識別し、persistent ID の無い曲だけ track_id で引く。Undo と衝突判定 (いまの曲順が after と同じか、
戻す先の曲が残っているか) は、persistent ID をいまの track_id に解決してから行うので、再取り込みなどで track_id が振り直されても戻せる。

## UI / API

- UI の仕様は `docs/ui-spec.md` の「操作履歴と元に戻す」。
- API: `GET /api/activity` / `GET /api/activity/{id}` / `POST /api/activity/{id}/undo`。
  LAN からは GET のみ。Undo は `PATCH /api/tracks` と同じくループバック専用 (LAN からは `403`)。
  詳細は `website/src/content/docs/guide/api-server.md` と `plugins/dj-curator/skills/build-set/reference.md`。
