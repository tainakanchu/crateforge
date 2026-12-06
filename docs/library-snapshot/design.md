# ライブラリのテキストスナップショット (#274)

## 目的

`library.db` の内容を、grep / jq しやすく diff が小さく、AI エージェントが必要な部分だけ読めるチャンク分割 JSON として
ローカルフォルダへ書き出す。書き出したあとの保存先 (同期バックエンド) は選べるようにし、v1 では「フォルダのみ」と
「git (GitHub のプライベートリポジトリ想定)」を持つ。

- iTunes 互換 XML の自動エクスポートと `library.db` のバックアップ (#167) とは別物で、それらは変更しない。
  iTunes XML は Rekordbox / Traktor が読む形式なので対象外。
- 復元用ではない (読む・検索する・履歴を追うためのもの)。

実装: `src-tauri/src/library_snapshot/` (`mod.rs` モデル構築、`paths.rs` サニタイズ・バケット、
`writer.rs` 差分書き込みと掃除、`git.rs` git 同期)、コマンド `src-tauri/src/commands/snapshot.rs`
(`export_library_snapshot(root, sync, auto)`)。

## 出力フォーマット (スキーマ v1)

```
<root>/
  README.md            生成物。読み方 (固定文 + schema_version)
  index.json           全体の目録 (エージェントが最初に読む)
  artists/<bb>/<name>.json
  playlists/<folder>/<...>/<name>.json
```

### 共通ルール

- JSON は 2 スペースインデントの整形、末尾改行あり。キー順は構造体の定義順で固定。
- 値が無い (None / 空文字 / 空配列 / false / 未設定と同義の 0) フィールドは出力しない。
- 日時 (生成日時) を含めない。内容が同じならバイト列も同じ (冪等)。生成日時は git のコミット日時で分かる。
- 内容が既存ファイルと異なるときだけ書く。`artists/` `playlists/` にあって今回生成しなかった `.json` は削除し、
  空になったディレクトリも消す (完全ミラー)。`README.md` / `index.json` 以外の root 直下のファイルや `.git` には触らない。
  大文字小文字だけ違う既存ファイルは消してから書き直す (大文字小文字を区別しない FS でも表記がそろう)。
- 出力先の安全策: 書き出す前に、`<root>/index.json` があって `generator` が `"crateforge"` でない (またはパースできない) とき、
  もしくは index.json が無いのに `artists/` か `playlists/` の下に `.json` が 1 つでもあるときは、何も書かずにエラーにする
  (「出力先に crateforge 以外のファイルがあります。空のフォルダかスナップショット専用のフォルダを指定してください」)。
  任意の既存フォルダを選ばれたとき、完全ミラーで他人のファイルを消さないため。空のフォルダと、`.git` / README / LICENSE だけの
  clone 直後のフォルダは通す (README.md は生成物で上書きする)。
- ファイル名の衝突 (大文字小文字違い・サニタイズ後の同一化) は同じファイルに複数エントリを入れて解決する。
  そのため artist ファイルは `{"schema_version":1,"artists":[...]}`、playlist ファイルは
  `{"schema_version":1,"playlists":[...]}` の配列 (通常は要素 1 個)。配列内は名前の昇順 (同名ならグループキー / persistent_id)。

### グルーピングとパス

- アーティストのグループ名 = album_artist (trim して非空) → compilation なら `Various Artists` → artist → `(Unknown Artist)`。
- グループの同一判定キー = NFC 正規化 + 小文字化した名前。表示名はグループ内で最頻の表記 (同数なら辞書順最小)。
- ファイル名 = 表示名のサニタイズ: NFC、`<>:"/\|?*` と制御文字を `_` に、先頭末尾の空白とドットを除去、
  Windows 予約名 (CON, PRN, AUX, NUL, COM1-9, LPT1-9) なら末尾に `_`、UTF-8 で 120 バイト超なら文字境界で切り詰め、空なら `_`。
  衝突判定はサニタイズ後の小文字キー。
- バケット `<bb>` = サニタイズ後の小文字キーの FNV-1a 64bit ハッシュの下位 8bit (2 桁小文字 hex)。
  256 バケットで 1 ディレクトリが GitHub の一覧上限 (1000) を超えないようにする。同じファイル名は必ず同じバケットに入る。
- プレイリストはフォルダ階層をそのままディレクトリにする (各階層名も同じサニタイズ、大文字小文字違いのディレクトリは最初の表記にそろえる)。
  フォルダ自体はファイルを作らない。

### artists ファイル

```json
{
  "schema_version": 1,
  "artists": [
    {
      "name": "表示名",
      "albums": [
        {
          "title": "...", "album_artist": "...", "year": 2001, "compilation": true, "genre": "...",
          "tracks": [ { ... } ]
        }
      ]
    }
  ]
}
```

- アルバムのまとまり = album の NFC 小文字キー。title / album_artist は最頻の表記、year は最頻の年。
  album_artist はアーティストの表示名と異なるときだけ、genre はアルバム内の全曲で同じときだけ出す。compilation は 1 曲でも真なら真。
- アルバム順は year 昇順 (なしは最後) → title 昇順。曲順は disc_number → track_number (なしは最後) → name → persistent_id。
- 曲のフィールド (この順、無いものは省略): persistent_id, name, artist (グループ名と異なるときだけ), composer,
  genre (アルバム共通値と異なるときだけ), grouping, year (アルバムの year と異なるときだけ), disc ("1/2"), track ("3/12"),
  duration_ms, rating, play_count, skip_count, last_played, date_added, bpm (tracks.bpm),
  key (key_camelot_user ?? track_analysis.key_camelot), analysis ({bpm, key, energy, loudness_lufs}。bpm / loudness は小数 2 桁、
  energy は 3 桁に丸める), tags ("namespace:value" / namespace 空なら "value"、昇順), comments, codec, bitrate_kbps,
  sample_rate_hz, bit_depth, file_size_bytes, disabled, missing (file_exists が偽のとき true)。

### playlists ファイル

```json
{ "schema_version": 1, "playlists": [ { "name": "...", "persistent_id": "...", "folder": ["親", "子"], "smart": true,
  "smart_criteria": { ... }, "tracks": [ {"persistent_id": "...", "artist": "...", "name": "..."} ] } ] }
```

- tracks は通常プレイリストなら playlist_tracks.sort_index 順。スマートプレイリスト (条件あり) は評価済みのメンバー
  (条件の並び + limit 適用後、`PlaylistResolver` で 1 パス評価) を出す。
- smart_criteria は元の文字列が JSON として読めればオブジェクトとして、読めなければ文字列のまま埋め込む。

### index.json

```json
{ "schema_version": 1, "generator": "crateforge", "counts": {"tracks": 0, "artists": 0, "albums": 0, "playlists": 0},
  "artists": [ {"name": "...", "path": "artists/xx/name.json", "albums": 1, "tracks": 1} ],
  "playlists": [ {"name": "...", "folder": ["..."], "path": "playlists/...json", "tracks": 1} ] }
```

`generator` は固定値 `"crateforge"` (schema_version の直後)。出力先が crateforge のスナップショットかの判定に使う。
artists は名前順、playlists はパス順。

## 含めない情報

| 情報 | 理由 |
|---|---|
| location_raw / location_path などファイルパス全般 | ユーザー名等を含むためプライバシー上出さない |
| track_id (DB ローカルの数値 ID) | マシン間・再取り込みで不安定。曲の同一性は persistent_id で保つ |
| 解析の vector / peaks | 大きく、読む用途が無い |
| search_text | 検索用の派生データ |
| date_modified | 変更が多くノイズになる |
| 生成日時 | 冪等性を崩す (日時は git のコミット日時で分かる) |

## 同期バックエンド

`enum SnapshotSync { None, Git }`。形式は共通で、書き出し後の同期だけを切り替える。

- `none`: フォルダへ書き出すだけ。OneDrive / Google Drive の同期フォルダを指定すればクラウドに載る。
- `git`: 書き出し前に `<root>` が git の作業ツリー内か確認し、違えばエラー
  (「出力先が git リポジトリではありません。プライベートリポジトリを clone したフォルダを指定してください」)。アプリはリポジトリを作らない。
  書き出し後に `<root>` 配下だけを `git add -A -- .` → 変更があれば `git commit -m "snapshot: <tracks> tracks / <artists> artists" -- .`
  → 現在のブランチに upstream の設定があり、先行コミットがあれば (upstream の ref がまだ無い初回も含む) push する。
  - 認証はユーザーの git の資格情報 (`gh auth setup-git` 等) に任せる。トークンをアプリで持たない。
    `GIT_TERMINAL_PROMPT=0` で対話プロンプトを出さない。
  - push 前に upstream のリモート URL が github.com を指していて `gh` が使えるなら
    `gh repo view <owner/repo> --json visibility -q .visibility` で確認し、PUBLIC なら push せずエラーにする。
    gh が無い・判定できなければ push は続行する。判定結果は戻り値 `visibility` に入る。
  - git / gh は `proc::no_window` を付けて起動する (Windows でコンソール窓を出さない)。

戻り値 `SnapshotResult` (camelCase): skipped, filesWritten, filesDeleted, filesUnchanged, tracks, artists, playlists,
committed (短縮ハッシュ), pushed, visibility。

## トリガ

- 自動: iTunes XML の自動エクスポートが成功した直後 (`src/App.tsx` の `runAutoExport`、`autoBackupEnabled` と同じ流れ)。
  `auto = true` で呼び、前回の**試行**から 30 分未満ならスキップする (最終試行時刻は app_state `library_snapshot_last_attempt_at`。
  生成の前に記録するので、push の拒否・認証切れなどで失敗し続けても git を叩き直すのもエラーのトーストも 30 分に 1 回まで)。
  最終成功時刻は `library_snapshot_last_success_at` に別に残す。
  失敗してもエクスポート自体は成功扱い (console.error + トースト)。アプリ終了時の書き出しでは走らせない (push を待つと閉じるのが遅れるため)。
- 手動: 設定 → ライブラリ の「今すぐ書き出す」(`auto = false`、間隔に関係なく実行)。
- 設定 (永続化): `snapshotEnabled` (既定 false)、`snapshotPath` (既定 null)、`snapshotSync` ("none" | "git"、既定 "none")。

## スコープ外 (将来 issue)

- スナップショットからの復元。
- Google Drive / S3 などのバックエンド (`SnapshotSync` に足す想定)。
- 全トラックを 1 行 1 曲で並べた JSONL の一覧。
