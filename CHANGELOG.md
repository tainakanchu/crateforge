# Changelog

All notable changes to this project will be documented in this file.

The format is loosely based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

各バージョンは **日本語** と **English** の 2 ブロックを併記します。
Each release is documented in both Japanese and English.

## [Unreleased]

### 日本語

#### 仕様変更
- **取り込みがコンピレーションのフラグを読むようになった**: ID3 TCMP / MP4 cpil / Vorbis COMPILATION を読み、フラグのある曲はライブラリでコンピレーションとして扱う（アルバム一覧では 1 枚にまとまり、アーティスト一覧では Various Artists に入る）。整理先フォルダを設定しているときは、アルバムアーティストがあっても `<整理先>/Compilations/<アルバム>/` へ入る（iTunes XML から取り込んだ曲を編集したときと同じ規則）。これまではフラグを無視していて、アルバムアーティストの無いコンピレーションはアーティストごとのフォルダに分かれていた。CD から取り込んだコンピレーション（アルバムアーティストが「Various Artists」）もライブラリに印が付く（もともと `Compilations/` に置かれていたが、最初の編集で `Various Artists/` へ移っていた）。
- **以前の版で取り込んだ曲のアルバムアーティスト・コンピレーション・ジャンルを、更新後に 1 回だけ読み直す（取り込み済みの曲の値が変わることがある）**: v0.27.0 以前の取り込みは、アルバムアーティストをアーティストで代用し、フラグを読まず、ジャンルは 1 つ目だけを読んでいた。起動の約 15 秒後に裏でタグを読み、次の場合にライブラリの値を直す。アルバムアーティストは、ファイルのアーティストが同じで値だけが違うとき。コンピレーションは、ファイルにフラグがあってライブラリに無いとき。ジャンルは、ファイルに 2 つ以上あり、ライブラリの値がその 1 つ目と同じとき（全部をつないだ値にする）。フラグと下の項のキーを確かめるために全曲（iTunes XML から取り込んだ曲も含む）を 1 回読むので、初回は時間がかかる。ファイルは書き換えず、動かさない（更新日時も変えず、操作履歴にも残さない）。読めない曲（ドライブが外れているなど）や、クラウドにだけあるファイル（裏ではダウンロードしない）は、次の起動か、その曲を編集・置き換え・変換・母艦へ送信する直前に確かめる。整理先フォルダを設定しているときは、直した曲は次に編集したとき移る（コンピレーションは `Compilations/<アルバム>/`）。更新後に自分で設定した値と、母艦から取り寄せた曲は対象外（後者は、母艦を更新したあとの同期で直る）。ヘッドレスのサーバーでも同じ。以前の版で編集してファイルのタグから失われた値は戻せない（入力し直しが必要）。
- **取り込みがファイルのキーを読み、解析結果より優先するようになった（取り込み済みの曲のキーが変わることがある）**: ID3 TKEY / MP4 initialkey / Vorbis INITIALKEY・KEY を、Camelot（`8A`）・Open Key（`1m`）・音楽表記（`Am`・`A minor`・`Amin` など）で読む。一覧・`key:` 検索・スマートプレイリスト・似た曲・Set Lint・アシスト・USB 書き出し・スナップショット・API が使うキーは、手動の上書き、ファイルのキー、解析結果の順に決まる（`*` が付くのは手動の上書きだけ）。これまではファイルのキーを読まず、手動の上書きか解析結果を使っていた。以前の版で取り込んだ曲も、更新後の 1 回だけの読み直し（上の項）でキーを読むので、解析結果と違うキーがファイルにある曲は、一覧や検索のキーが変わる。ただし、ファイルのキーが、手動の上書きや解析結果をアプリが書くときの表記と同じ文字なら、以前の版が書いた値とみなし、ファイルのキーとしては扱わない。母艦から取り寄せた曲は、母艦を更新した後の同期で入る。iTunes XML にはキーが無いので、XML から新しく足した曲は取り込み後に裏でファイルから読む。API の `Track` には `keyCamelotFile`（ファイルから読んだキー。無ければ `null`）を追加し、`GET /api/tracks/{id}/analysis` の `keyCamelot` / `keyName` も同じ順で返す。
- **曲を編集しても、ファイルにあるキーを解析結果で書き換えないようにした**: 解析結果を書くのはキーの無いファイルだけ。もとからあるキーや、Mixed In Key などほかのアプリが書いたキーは残す（`8A/9A` のように読めない値も残す）。手動の上書きはこれまでどおり書く。同じキーで表記だけが違うとき（`8A` と `Am`）は書き換えない。アプリが前に書いた値だけは書き直す。上書きを解除・取り消すと、ファイルのキー、無ければ解析結果に戻し（どちらも無ければ消す）、解析し直してキーが変わった曲は次の編集で更新する。FLAC / Ogg に `KEY`（VirtualDJ・Engine DJ が読む名前）があれば `INITIALKEY` とともに更新する（これまでは消えていた）。別のファイルへの「置き換え」と CD の取り込み直しでは、手動の上書きかファイルのキーを新しいファイルへ書き、解析結果しか無いときは新しいファイルのキーを残して読む。「変換して置き換え」では、元のファイルのキーをそのまま写す（手動の上書きがあれば、それを書く）。これまでは編集のたびに手動の上書きか解析結果を書いていた。v0.12.0〜v0.27.0 で編集した解析済みの曲は、ファイルのキーが解析結果に置き換わっていることがあり、元のキーは戻せない。

#### API
- **CD 取り込みの API を追加**: `GET /api/disc/drives`（ドライブの一覧）・`GET /api/disc`（ディスクの有無と TOC）・`GET /api/disc/lookup`（MusicBrainz の候補。disc id で見つからなければ TOC で照会）・`POST /api/rip`（取り込みの開始、`202` + `jobId`）・`GET /api/rip`（状態・トラックごとの進捗・取り込んだ曲の ID）・`POST /api/rip/cancel`（中止）。画面の無いサーバー（`--server --headless`）やスマホからも CD を取り込める。取り込みはデスクトップの画面からのものと合わせて同時に 1 つだけ（取り込み中は `409`）。進捗は `GET /api/events` の `rip-progress` でも届く。LAN から開始・中止できるのは sync ロールのトークンだけ。サーバー専用ビルドでは `501`。あわせて、MusicBrainz の TOC 照会で最初のトラック番号が抜けていて照会が外れていたのを直した。 (#88)

#### デスクトップ
- ロゴタイプを新しくした（README・サイト・ドキュメント・OG 画像・アプリのサイドバーと設定の「情報」）。原本は `scripts/brand-wordmark.mjs`、書き出しは `assets/brand/`。あわせて、紹介文と OG 画像から「iTunes 風」の表現を外した。
- **曲のファイルパスの先頭をまとめて書き換える「パスの付け替え」を追加した**: 設定 › ライブラリの「パスの付け替え…」で、付け替え元（例 `D:\Music`）と付け替え先（例 `/srv/music`）を入れてプレビューし、一致した曲数・付け替え先にファイルがある曲数・付け替え例を確かめてから適用する。フォルダ名の途中では一致せず、Windows のパスは大文字小文字を区別しない。Windows ↔ Linux / macOS の付け替えでは区切り文字も変換する。付け替え先を別の曲が使っている曲は飛ばし、整理先フォルダが付け替え元の下にあれば一緒に書き換える。ファイルは動かさない。操作履歴に 1 件残り、元に戻せる。リンク切れの曲が多いフォルダを候補として出す。ヘッドレスのサーバーでは `crateforge relocate --from <元> --to <先> [--dry-run]`（候補は `crateforge relocate suggest`）と管理 API `POST /api/admin/library/relocate` で同じことができる。 (#88)
- **USB 書き出しで「対象のプレーヤー」を選べるようにした**: 「古い機種」（CDJ-350・XDJ-RX・CDJ-900/2000・XDJ-700 など）を選ぶと、FLAC・ALAC・AAC などを AIFF に変換して書き出す（元のファイルは変えない）。選択は USB ごとに記憶する。古い機種のときは、exFAT / NTFS の USB、変換する曲数と増える容量の目安、曲数が 10,000（XDJ-RX の上限）を超えることを、当てはまるときだけ 1 行で知らせる（書き出しは止めない）。既定は「最近の機種」で、従来どおり変換しない。 (#283)
- 同じアートワークのサムネイルを同時に要求されたとき、作るのを 1 回にまとめるようにしました (#298)
- **取り込みがアルバムアーティストのタグを読まず、あとで編集するとファイルの値が失われる問題を修正**: 取り込みはアルバムアーティストのタグ（ID3 TPE2 / MP4 aART / Vorbis ALBUMARTIST）を読まず、アーティストで代用していた。そのため、コンピレーションが整理先でアーティストごとのフォルダに分かれ、取り込んだ曲のコメントなどを編集しただけで、ファイルのアルバムアーティストがアーティスト名に書き換わっていた。取り込みでタグを読むようにした（ファイル・フォルダ・zip・M3U・API のどれでも）。タグが無い曲は、今までどおりアーティストで代用する。
- **曲を編集すると、触っていないタグが失われる問題を修正**: ファイルの値が既に同じ項目には手を付けないようにした。違う項目が無ければファイルは書き換えない。これまではコメントなどを変えただけで、1 つのファイルに複数あるアーティスト / アルバムアーティスト / ジャンル / 作曲者（FLAC・Ogg・MP3・M4A など）の 2 つ目以降、コンピレーションのフラグ、BPM タグの小数（`128.50`）、別の種類のコメント（iTunes のギャップレス再生の情報 `iTunSMPB` など）が失われることがあった。MP3 などの `A1` のような曲番号は `0/A1` になり、FLAC / Ogg のタグ名は標準の名前に変わっていた（`TOTALTRACKS` → `TRACKTOTAL`、`KEY` → `INITIALKEY` など）。一部の ID3v2.4 のファイル（非同期化されたもの）では、Serato や Traktor が埋め込んだ情報も壊れていた。自分で変えた項目は、新しい値だけが残る。Key の扱いは「仕様変更」のとおり。
- **取り込みがすべてのジャンルを読むようにした**: ジャンルが複数あるファイル（`House` と `Techno`）は、ライブラリで `House Techno` になる。これまでは 1 つ目だけを読み、アプリでジャンルタグを足すと残りがファイルから消えていた。ファイル内の別々の値は、ジャンルを変えるまでそのまま残る。
- **`key:` 検索に日本語などを入れるとエラーになる問題を修正**: `key:ハ長調` や `key:8A♭` のように ASCII 以外の文字で終わる値で、検索が失敗していた。読めない値は、ほかと同じく語そのもので探す。
- **タグを読み書きするライブラリ（lofty）を 0.26 に更新した**: 曲を編集したときに、アプリが扱わないタグ（MusicBrainz の録音 ID・歌詞の言語など）が失われる問題が直った。foobar2000 などが書く空白入りの `ALBUM ARTIST` も、アルバムアーティストとして読む。「変換して置き換え」では、作曲者などの複数値と、種類の違うコメントを保つ。`RATING` タグのある FLAC を MP3 へ変換できなかったのも直った（尺度が違うので、評価のタグは MP3 へは写さない）。INFO タグの文字が UTF-8 でない WAV（Shift_JIS など）も取り込めるようになった（INFO しか無い曲は、読めない文字の曲名をファイル名で補う）。

### English

#### Spec changes
- **Import now reads the compilation flag**: ID3 TCMP / MP4 cpil / Vorbis COMPILATION. A flagged track is treated as a compilation in the library (one album in the Albums view, and under Various Artists in the Artists view) and, with an organize folder set, goes to `<organize folder>/Compilations/<album>/` even if it has an album artist (the same rule as when editing a track imported from an iTunes XML). Before, the flag was ignored and compilations without an album artist were split into one folder per artist. A compilation ripped from a CD (album artist "Various Artists") is now marked in the library too (it was already placed in `Compilations/`, but moved to `Various Artists/` on the first edit).
- **The album artist, compilation flag and genres of tracks imported by an older version are re-read once after the update (values of existing tracks can change)**: v0.27.0 and older used the track artist as the album artist, did not read the flag and read only the first genre. About 15 seconds after startup the app reads the tags in the background and corrects the library in these cases: the album artist, when the file has the same artist but a different album artist; the flag, when the file has it and the library does not; the genre, when the file has two or more and the library value equals the first (it becomes the full list). Because of the flag and the key (next item), every track (including those imported from an iTunes XML) is read once, so the first pass takes longer. Files are not rewritten or moved (the modified date does not change and nothing is added to the activity history). Tracks that cannot be read, for example on an unplugged drive, and cloud-only files (not downloaded in the background) are checked on the next start or right before they are edited, replaced, converted or sent to a main server. With an organize folder set, a corrected track moves the next time you edit it (compilations to `Compilations/<album>/`). Values you set yourself after the update and tracks fetched from a main server are not touched (the latter are corrected by a sync once the main server is updated). The headless server does the same. Values that editing with an older version removed from a file's tags cannot be restored and have to be entered again.
- **Import now reads the key in the file, and it takes precedence over the analysis result (keys of existing tracks can change)**: ID3 TKEY / MP4 initialkey / Vorbis INITIALKEY and KEY, in Camelot (`8A`), Open Key (`1m`) or musical notation (`Am`, `A minor`, `Amin` and so on). The key used by the track list, `key:` search, smart playlists, Similar, Set Lint, Assist, USB export, snapshots and the API is the manual override, else the key in the file, else the analysis result (only a manual override gets the `*`). Before, the key in the file was not read. Tracks imported by an older version get it in the one-time re-read after the update (above), so a track whose file holds a key different from the analysis result changes its key in the list and in search. A file key written exactly as the app writes the manual override or the analysis result is taken to be a value an older version wrote, and is not treated as the file's own key. Tracks fetched from a main server get it from a sync after the main server is updated. An iTunes XML has no key, so it is read from the files in the background for tracks newly added from an XML. The API `Track` gains `keyCamelotFile` (the key read from the file, or `null`), and `keyCamelot` / `keyName` of `GET /api/tracks/{id}/analysis` follow the same order.
- **Editing a track no longer overwrites the key in its file with the analysis result**: the analysis result is written only to files without a key. A key that was already there, or written by another app such as Mixed In Key, is kept (including values the app cannot read, like `8A/9A`). A manual override is written as before. A key that differs only in notation (`8A` and `Am`) is not rewritten. Only a value the app itself wrote earlier is rewritten: clearing or undoing an override goes back to the key in the file, or else the analysis result (and removes the key if there is neither), and a key changed by a re-analysis is updated on the next edit. If a FLAC / Ogg file has `KEY` (the name VirtualDJ and Engine DJ read), it is updated along with `INITIALKEY` (before, it was removed). "Replace" with a different file and re-ripping a CD write the manual override or the file key to the new file; with only an analysis result, the new file's own key is kept and read. "Convert and replace" copies the key in the original file as it is (a manual override is written if there is one). Before, every edit wrote the manual override or the analysis result. Analysed tracks edited with v0.12.0 to v0.27.0 may already have the analysis result in place of the file's original key, which cannot be restored.

#### API
- **Added a CD ripping API**: `GET /api/disc/drives` (drive list), `GET /api/disc` (disc presence and TOC), `GET /api/disc/lookup` (MusicBrainz candidates; falls back to a TOC lookup when the disc ID has no match), `POST /api/rip` (start a rip, `202` + `jobId`), `GET /api/rip` (status, per-track progress, ripped track IDs) and `POST /api/rip/cancel`. CDs can now be ripped from a headless server (`--server --headless`) or from a phone. Only one rip runs at a time, shared with the desktop UI (`409` while busy). Progress is also delivered as `rip-progress` on `GET /api/events`. Only sync-role tokens can start or cancel over the LAN. Server-only builds return `501`. Also fixed the MusicBrainz TOC lookup, which omitted the first track number and so never matched. (#88)

#### Desktop
- New logotype across the README, the website, the docs, the OG image and the app (sidebar and Settings › About). Source: `scripts/brand-wordmark.mjs`; exported files in `assets/brand/`. The intro text and OG image no longer describe the app as "iTunes-style".
- **USB export now lets you choose the target players**: with "Older models" (CDJ-350, XDJ-RX, CDJ-900/2000, XDJ-700 and so on), FLAC, ALAC, AAC and similar tracks are converted to AIFF on the stick (original files are not changed). The choice is remembered per stick. For older models, one-line notes appear only when they apply: an exFAT / NTFS stick, how many tracks will be converted and roughly how much space that adds, and more than 10,000 tracks (the XDJ-RX limit); none of them block the export. The default, "Recent models", converts nothing, as before. (#283)
- Concurrent requests for the same artwork thumbnail are now coalesced into a single generation (#298)
- **Added "Relocate paths" to rewrite the leading part of track file paths in bulk**: in Settings › Library › "Relocate paths…", enter the old prefix (e.g. `D:\Music`) and the new one (e.g. `/srv/music`), preview the number of matched tracks, tracks whose file exists at the new location and sample rewrites, then apply. Matching never splits a folder name, and Windows paths are case-insensitive. Windows ↔ Linux / macOS relocations also convert separators. Tracks whose new path is already used by another track are skipped, and an organize-target folder under the old prefix is rewritten too. Files are not moved. It is recorded as one entry in the operation history and can be undone. Folders with many broken links are suggested as candidates. On a headless server the same is available via `crateforge relocate --from <old> --to <new> [--dry-run]` (candidates: `crateforge relocate suggest`) and the admin API `POST /api/admin/library/relocate`. (#88)
- **Fixed import ignoring the album artist tag, which made a later edit overwrite the value in the file**: import did not read the album artist tag (ID3 TPE2 / MP4 aART / Vorbis ALBUMARTIST) and used the track artist instead. A compilation was therefore split into one organize folder per artist, and editing just the comment of an imported track replaced the album artist in its file with the artist name. Import now reads the tag (files, folders, zip, M3U and the API alike). Tracks without the tag still use the artist, as before.
- **Fixed editing a track destroying tags you did not touch**: a field whose value in the file is already the same is now left alone, and if nothing differs, the file is not rewritten. Before, changing just a comment could drop the second and later artists / album artists / genres / composers in one file (FLAC, Ogg, MP3, M4A and others), the compilation flag, BPM decimals (`128.50`) and comments of another kind (such as iTunes' gapless-playback data, `iTunSMPB`). Track numbers like `A1` in MP3 and similar files became `0/A1`, and tag names in FLAC / Ogg files were changed to the standard ones (`TOTALTRACKS` → `TRACKTOTAL`, `KEY` → `INITIALKEY` and so on). In some ID3v2.4 files (unsynchronised ones), data embedded by Serato or Traktor was corrupted as well. A field you change yourself keeps only the new value. For the key, see "Spec changes".
- **Import now reads all genres**: a file with several genre values (`House` and `Techno`) becomes `House Techno` in the library. Before, only the first was read, so adding a genre tag in the app removed the others from the file. The separate values stay in the file until you change the genre.
- **Fixed `key:` searches failing on non-ASCII text**: a value ending in a non-ASCII character, such as `key:8A♭`, made the search fail. A value that cannot be read as a key is now searched as plain text, like any other.
- **Updated the tag library (lofty) to 0.26**: editing a track no longer drops tags the app does not manage (such as the MusicBrainz recording ID and the language of lyrics). `ALBUM ARTIST` with a space, as written by foobar2000 and others, is now read as the album artist too. "Convert and replace" keeps multiple values (such as composers) and separate kinds of comments. FLAC files with a `RATING` tag, which could not be converted to MP3, now can be (the rating tag is not copied to MP3, which uses a different scale). WAV files whose INFO tag is not UTF-8 (such as Shift_JIS) can now be imported (if the INFO tag is all there is, the file name stands in for an unreadable title).

## [v0.27.0] - 2026-12-19

### 日本語

#### 仕様変更
- **Windows 版のメインウィンドウで OS のタイトルバーをなくし、ツールバーをタイトルバーとして使うようにした**: ツールバーとサイドバー上部の余白をドラッグするとウィンドウを動かせ、ダブルクリックで最大化 / 元に戻す。右上に最小化・最大化・閉じるのボタンを置いた（閉じるは従来どおり、設定によってはトレイに残る）。Windows のスナップ（画面端へのドラッグ）・端でのリサイズ・影はそのまま。最大化ボタンにマウスを乗せたときのスナップ レイアウトは出ない。更新のバナーはツールバーの下に出る。macOS / Linux は変更なし。 (#345)

#### デスクトップ
- **macOS 26 以降で Liquid Glass のアプリアイコンを表示するようにした**: Dock などで、ライト・ダーク・ティントの表示に合わせたアイコンになる。macOS 15 以前は従来のアイコンのまま。 (#344)
- **USB 書き出しの rbx-cli を新しい版に更新したとき、古い版を自動で削除するようにした**: 取得し直したときと、起動後に初めて rbx-cli を使うときに、使っている版以外の古い版のフォルダを消す。環境変数などで別の rbx-cli を指定しているときは、そのフォルダは消さない。 (#343)

#### モバイル（フルビルド）
- **アプリのアイコンとスプラッシュ画面のロゴを、デスクトップと同じ新しいロゴ（Camelot のリング）にした**: iOS 26 以降では Liquid Glass のアイコンになる。Android はアダプティブ アイコンとテーマ アイコン（単色）にも対応。 (#344)

### English

#### Spec changes
- **On Windows, the main window no longer has the OS title bar; the toolbar now serves as the title bar**: drag empty space in the toolbar or the top of the sidebar to move the window, and double-click it to maximize / restore. Minimize, maximize and close buttons sit at the top right (close behaves as before, so with the setting on the app stays in the tray). Windows snapping (dragging to a screen edge), resizing from the edges and the window shadow still work. Hovering the maximize button does not show Snap Layouts. The update banner now appears below the toolbar. No change on macOS / Linux. (#345)

#### Desktop
- **On macOS 26 and later, the app icon is now a Liquid Glass icon**: in the Dock and elsewhere it follows the light, dark and tinted appearances. macOS 15 and earlier keep the previous icon. (#344)
- **Updating rbx-cli for USB export now deletes older rbx-cli versions automatically**: when rbx-cli is downloaded again, and the first time rbx-cli is used after startup, folders of versions other than the one in use are removed. A folder holding an rbx-cli specified by an override (such as an environment variable) is never removed. (#343)

#### Mobile (full build)
- **The app icon and splash logo now use the new logo (the Camelot ring), matching the desktop**: on iOS 26 and later it is a Liquid Glass icon. On Android it also supports adaptive icons and themed (monochrome) icons. (#344)

## [v0.26.0] - 2026-12-18

### 日本語

> **macOS / Linux で v0.25.0 以前を使っている場合は、この版へ一度だけ手動で更新してください。** アプリ内の更新が macOS / Linux で動くのはこの版からです（古い版のアップデータは Windows にしか対応していません）。

#### 仕様変更
- **曲名・アーティスト・アルバムの並び順を、かなを畳んだ読み順に近い並びにした**: 一覧・Albums・Artists・スマートプレイリストの並び・API の `sort` で、曲名・アーティスト・アルバム・アルバムアーティストは「並べ替え用の読み（下記）があればそれ、無ければ表示値」を、カタカナとひらがな・全角と半角・大文字と小文字を区別せずに比べる（数字は従来どおり数値として比べる）。かなの名前はほぼ五十音順に並び、英数字 → かな → 漢字の順になる。漢字は読みが分からないので、読みが無ければ文字コード順のまま。先頭の「The」は飛ばさない。これまでは表示値をそのまま比べており（大文字小文字だけ無視）、カタカナとひらがな、全角と半角の名前が離れて並んでいた。値の無い曲どうしの並びは track_id 順になる。 (#156)
- **ウィンドウを閉じてもトレイに残るようにした（既定オン）**: 設定「一般」に「閉じたときにトレイに残す」を追加。オンのあいだは起動時からトレイ（通知領域・macOS はメニューバー）にアイコンを出し、ウィンドウを閉じてもアプリは終了しない（WebView は破棄してメモリを返す。再生・API サーバー・キャストはそのまま）。アイコンのメニューは「ウィンドウを開く」「終了」（Windows / macOS はクリックでも開く）。アプリをもう一度起動する・macOS で Dock をクリックするとウィンドウを作り直す。最初に閉じたときだけ「トレイで動いています。終了はトレイのメニューから。」と OS の通知を出す。終了はトレイの「終了」か macOS の「終了」（`⌘Q`）。トレイアイコンを出せない環境（Linux で AppIndicator が無いなど）では、オンでも閉じたら終了する。トレイにいるあいだに届いたペアリング要求は OS の通知で知らせる。v0.25.0 までは閉じたら終了していた（オフにすると戻る）。 (#324, #88)
- **通常起動中に `crateforge --server` を起動すると、動いているアプリがサーバーに切り替わるようにした**: API サーバーを `--server` のオプション（`--port`・`--lan` / `--no-lan`）で、設定の「有効」に関係なく起動し直し、`GET /api/health` の `mode` を `server` にし、以後は閉じてもトレイに残る（設定画面も「サーバーとして起動中」の表示になる）。`--data-dir` が違うときは切り替えない（ログに残す）。これまでは何も起きず、終了コード 0 で終わっていた。 (#324, #88)
- **アプリ内の「今すぐ更新」でインストーラを起動したあと、アプリを終了するようにした**: 閉じてもトレイに残るため、インストーラが実行ファイルを置き換えられるように。 (#324)
- **USB 書き出しの書き出し先の一覧を、外付けの USB / SD カードだけにした**: rbx-cli 1.13.0 の `devices list` は、OS が外付けの USB / SD（macOS は Thunderbolt / FireWire も）と認めたボリュームだけを返す。内蔵ドライブ・ネットワーク共有（NAS・SMB/NFS）・WSL の `/mnt/c` などは一覧に出ず、取り出しもできない。「フォルダ…」で選べば今までどおり書き出せる。一覧の「内蔵」の表示はなくし、アイコンと並び順も区別しないようにした。 (#341)

#### デスクトップ
- **並べ替え用の読み（Sort Name / Sort Artist / Sort Album / Sort Album Artist）**: 曲ごとに読みを持てるようにした。情報を見る / 編集の折りたたみ「並べ替え用の読み（Sort）」で編集でき（複数曲の一括編集も可）、操作履歴から戻せる。音声ファイルのタグ（ID3 TSOT / TSOP / TSOA / TSO2・MP4 sonm / soar / soal / soaa・Vorbis TITLESORT / ARTISTSORT / ALBUMSORT / ALBUMARTISTSORT）と iTunes XML の `Sort Name` などから取り込み、編集するとタグに書き戻し、iTunes XML にも書き出す。XML の再取り込みでは、未設定の読みだけを XML の値で埋める。この版より前に取り込んだ曲はタグの読みを持っていないので、ファイルを取り込み直すか XML を取り込み直すと入る（タグにだけある読みは、ほかの項目を編集しても消さない）。API の Track に `sortName` などが増え、`PATCH /api/tracks` でも更新できる。サーバー間同期ではまだ運ばない。 (#156)
- **起動直後にもう一度起動したとき・ファイルを開いたときに、それが無視されることがある問題を修正（Linux）**: 起動処理が終わる前に届いた 2 回目の起動を捨てていた。溜めておいて、起動処理の最後に処理する（ライブラリが使用中で起動を止めたときは処理しない）。 (#324, #88)
- **アプリ内の更新で起動し直した新しいプロセスや、終了の途中に起動したアプリが消えることがある問題を修正**: 終了中の古いプロセスへ転送されて失われていた。新しいプロセスは古いプロセスが終わるのを待ってから（最大 10 秒）起動し、終了の途中に届いた起動は終了後に起動し直す。デスクトップの起動時に、終了中の前のプロセスがまだライブラリのロックを持っていれば少し（最大 3 秒）待つ（「サーバーが同じライブラリで動いています」で終わらないように）。 (#324, #88)
- **ウィンドウが無いあいだも OS のメディアコントロールとメディアキーが効くようにした**: これまでは曲情報の更新とボタンの処理が画面（WebView）経由だったため、ウィンドウを閉じてトレイにいる・開いていないあいだは、Windows のメディアオーバーレイ・macOS の「再生中」・Linux の MPRIS に曲が出ず、メディアキーも効かなかった。バックエンドが再生状態（キャスト中はキャストの状態）から直接更新し、ボタンもバックエンドの再生操作（Remote API と同じ）で処理するようにした。Windows の SMTC はメインウィンドウではなく非表示のウィンドウに結び付けるので、ウィンドウを閉じても作り直しても途切れない。あわせて、停止中に再生ボタンを押したときはキューの今の位置の曲から再生し（これまでは何も起きなかった）、シーク（MPRIS の位置指定・相対シーク、Windows の位置指定）にも応じ、MPRIS の Raise でウィンドウを開く。内部 IPC `update_smtc` とイベント `smtc-button` は廃止。 (#324, #88)
- **Key の手動上書きをサーバー間同期で運ぶようにした**: これまで Key の手動上書きは取り寄せ・再同期・母艦への書き戻しのどれでも運ばれず、母艦で直した Key は持ち出し PC に届かず、逆も同様だった。評価や曲名と同じ「編集した値」として三者マージの対象にした（取り寄せ・再同期で母艦の上書きを手元へ取り込み、手元で付けた / 解除した上書きは書き戻しで母艦へ送る。両側で違う値は書き戻しの確認画面で「Key（手動上書き）」として選ぶ。値は設定の Key 表記で表示）。上書きを解除した（解析値に戻した）ことも伝わる。解析値の受け渡し（`/api/analysis/lookup`・母艦へ送る）には混ぜない。母艦が v0.13.0 より前（上書きを送らない）なら Key の上書きは比べず、手元の上書きを消さない。更新後の最初の同期では、母艦にだけある上書きが手元へ取り込まれ、両側で別の値にしていた曲は衝突として確認画面に出る。書き戻しで手元へ取り込んだ上書きは、ほかの項目と同じく操作履歴（出所「同期」）から戻せる。 (#195)
- **M3U / M3U8 プレイリストの取り込みと書き出し**: 「取り込み ▾」→「M3U プレイリストを取り込む…」で、`.m3u` / `.m3u8` から新しいプレイリストを作る。曲はファイルのパスでライブラリと照合し（Windows / macOS は大文字小文字、macOS は NFC / NFD の違いを同一視。リンク・ハードリンクも同じ曲）、ライブラリに無い曲はファイルがあれば「ファイルを追加」と同じく取り込む。ファイルが見つからない曲と URL は取り込まず、取り込み後に一覧で知らせる。相対パス・絶対パス・`file://` URL・Windows の `\` 区切り、UTF-8（BOM 付き含む）と Shift_JIS / Windows-1252 の `.m3u` を読む。サイドバーのプレイリストの右クリックと ⋯ メニュー（表示中のプレイリスト）の「M3U8 に書き出し…」で、通常・スマートプレイリストを UTF-8 の M3U8（`#EXTINF` 付き）に書き出す。パスは相対（既定。別ドライブの曲だけ絶対）か絶対を選べる。USB 書き出しで M3U8 を一緒に出す機能は含まない。 (#290)
- **出力デバイスの既知の制限を解消**: (1) 起動時に出力デバイスが 1 台も無かったとき、あとからつないでも開かなかった。つながり次第（数秒以内に）選んだデバイス（見えなければシステム既定）を開く。(2) 同じ名前のデバイスを区別できなかった。選択をデバイスの ID と名前で保存し、ID で探す（以前の名前だけの設定は名前で探し、開けたら ID 付きで保存し直す）。設定の一覧では同名の 2 台目以降に「(2)」などを付ける。(3) 出力デバイスの一覧取得と切替を専用の作業スレッドで行い、列挙が遅い環境でも画面やほかの処理を待たせないようにした。(4) 抜けたデバイスの代わりを開くまでのあいだも位置が進み、少し先（最大 0.5 秒ほど）から再開することがあった。実際に鳴らせた位置から再開し、開き直すまで位置の表示を止める。あわせて「システム既定」選択時の追従は、OS の既定が前回確認時から変わったときだけ開き直すようにした（開いたデバイスと既定の名前が食い違う環境で数秒ごとに開き直すおそれがあった）。 (#203, #292)
- **出力が切れている間（USB DAC を抜いた直後など）にシークすると再生が止まったままになる問題を修正**: 出力ストリームが死んでいると、シークが音声側の応答を待ち続けて再生エンジンを握ったままになり、出力の開き直しも位置の表示も止まっていた。出力が失われている間のシークは位置だけ記録して表示に反映し、開き直したときにその位置から鳴らす。喪失がまだ検知されていない出力へのシークも最大 2 秒で諦め、出力が失われたとみなして開き直す。あわせて、出力の開き直しの途中に設定で出力デバイスを選び直すと、古い選択で上書きされることがあった問題を修正（最後に選んだデバイスが勝つ）。 (#203, #334)
- **検索をスマートプレイリストとして保存できるようにした**: 検索中は検索欄の右端のボタン（とコマンドパレットの「検索をスマートプレイリストとして保存…」）から、名前（初期値はクエリ）を決めて、検索と同じ曲に一致する動的なスマートプレイリストを作り、そのまま開く（対象は検索欄 + 絞り込みチップ。プレイリスト内の検索なら「そのプレイリストに含まれる」も条件に入る）。作成は操作履歴に残り、元に戻せる。変換は検索の SQL と同じパーサを通す（フリーテキスト → 新フィールド「いずれかのテキスト」、`artist:` など → 含む、`genre:` → 新演算子「がタグとして次を持つ」、`bpm:` / `year:` / `energy:` → ≥ と ≤、`rating:` → 検索と同じ星の区間（未評価 = 0 星も含めて）、`key:compat:` → OR のグループ、`analyzed:` / `missing:` → 新フィールド 1/0）。同じ意味にできない語（`tag:`、ワイルドカードになる `%` `_` を含む文字列、キーとして読めない `key:` の値）があれば保存できず、語と理由を出す（黙って落とさない）。追加したフィールド・演算子はスマートプレイリストのエディタでも選べる。逆方向（スマートプレイリスト → 検索）はまだ無い。あわせて、`key:` の後に特定の全角文字などを書いた検索が失敗する問題を修正。 (#127)
- **macOS と Linux（AppImage）でもアプリ内で更新できるようにした**: Windows と同じく、更新のバナーの「今すぐ更新」「閉じるときに更新」で新しい版をダウンロードし、その場で差し替えて起動し直す（起動したときの引数も引き継ぐ）。macOS は `.app` を丸ごと差し替える（Release に追加した `Crateforge_<版>_aarch64.app.zip` を使う。ダウンロードがこのリポジトリの Release のもので、Release に載っている SHA-256 と一致することを確かめ、展開した `.app` の実行ファイル名・バンドル ID が今のアプリと同じなら入れ替え、失敗したら元に戻す。Release に SHA-256 が無い・一致しないときは適用せず、リリースページを開く）。macOS の「App 管理」で書き換えが止められたときはその旨を表示し、「閉じるときに更新」の予約も外してリリースページを開く（「閉じるときに更新」は Windows でも、オフラインなどで適用に失敗したときは予約を外してリリースページを開くようにした）。`.app` を置いたフォルダに書き込めないとき・dmg から直接起動しているとき・「ダウンロード」から移動せずに起動しているとき（App Translocation）は、従来どおりリリースページを開く。Linux は自分の AppImage で起動しているときだけ、同じく SHA-256 を確かめて AppImage ファイルを差し替える（ほかの AppImage から引き継いだ `$APPIMAGE` は使わない。ファイル名は変えないので、ショートカットはそのまま使える。ファイル名の版番号は古いまま残る）。`.deb` で入れた場合は従来どおりリリースページから手動で更新する。 (#338)
- **macOS 版を署名するようにした**: これまでは未署名だった。CI に登録した自己署名証明書（未登録なら ad-hoc）で署名する。Apple の公証は受けていないので、初回起動時の Gatekeeper の回避は従来どおり必要（アプリ内アップデートで入れ替わった版では不要）。 (#338)
- **USB 書き出しの書き出し先の一覧に Google ドライブを出さないようにした**: Google ドライブ パソコン版の仮想ドライブ（例: `G:\`）が FAT32・内蔵ディスクとして一覧に出て、USB と並んで選べていた。removable でないボリュームのうち、ボリューム名が「Google Drive」で始まるもの（`GoogleDrive` も可）、またはドライブ直下に `.shortcut-targets-by-id` があるものを外す。removable なデバイスは外さない。「フォルダ…」で選べば今までどおり書き出せる（前回の書き出し先がそのドライブでも、パス欄にそのまま出る）。 (#340)
- **USB 書き出しの rbx-cli を 1.13.0（rbxport 1.13）にした**: 0.3.0 から番号が飛んでいるのは rbx-cli の版番号を rbxport に揃えたためで、プロトコルは 2 のまま（互換）。ダイアログ（または 設定 → USB 書き出し）から取得し直す。 (#341)
  - **更新後の最初の USB 書き出しは時間がかかる（1 回だけ）**: rbxport 1.13 で解析の出力（ビートの位相・ダウンビートの選び方、詳細波形、AAC の M4A の開始・終了位置）が変わったため、書き出す全曲を解析し直し、全曲の解析ファイル・アートワーク・`export.pdb`・`exportLibrary.db` を書き直す。USB 上の音声ファイルはコピーし直さない。2 回目からは今までどおり変わった曲だけを書き換える。
  - 解析キャッシュは、今後 rbxport が上がっても解析の出力が変わらなければそのまま使われる（これまでは rbxport の版が変わるたびに作り直していた）。
  - 4 GiB 以上の曲（変換後を含む）を FAT32 の USB に書こうとしたとき、USB のライブラリを変更せずに中止するようにした（USB を exFAT でフォーマットするか、その曲を外す）。My Tag 名・カラー名が長すぎるとき、USB 上の曲の解析ファイルが無い・読めないときも、何も書かずに中止する。中止の理由ごとに日本語のメッセージを追加した。音声として読めない元ファイルは「音声ファイルとして読めない曲がある」と表示する。
  - FLAC をそのままコピーした曲に、rekordbox と同じシーク用の索引（`.EXT` の `PVB2`）を書くようにした。
  - Windows で、パスが重なった曲が `export.pdb` に `\` と `/` の混ざったパスで書かれることがあった問題を修正。
  - `exportLibrary.db` を rekordbox 7.2 と同じ DB バージョン（`10000`）で書くようにした（以前の USB も読める）。
  - `.m4a` の ALAC をファイル形式「ALAC」として書くようにした（これまでは AAC 扱い）。

### English

> **On macOS / Linux, if you are on v0.25.0 or earlier, update to this version manually once.** In-app updates work on macOS / Linux starting with this version (the older updater only supports Windows).

#### Spec changes
- **Titles, artists and albums now sort by a kana-folded key, close to reading order**: in the list, Albums, Artists, smart playlist ordering and the API `sort`, title / artist / album / album artist compare "the sort name (below) if set, otherwise the displayed value" with katakana and hiragana, full-width and half-width, and upper and lower case treated alike (numbers still compare by value). Kana names come out close to gojūon order, in the order letters and digits → kana → kanji. Kanji have no known reading, so without a sort name they stay in character-code order. A leading "The" is not skipped. Previously the displayed value was compared as is (ignoring only case), so katakana and hiragana, or full-width and half-width names, were sorted apart. Tracks without a value are now ordered by track ID among themselves. (#156)
- **Closing the window now keeps the app running in the tray (on by default)**: added "閉じたときにトレイに残す" (keep running in the tray when closed) under Settings → General. While it is on, an icon is shown in the tray (notification area; the menu bar on macOS) from startup, and closing the window does not quit the app (the WebView is destroyed to free its memory; playback, the API server and casting keep running). The icon's menu has "Open window" and "Quit" (clicking the icon also opens the window on Windows / macOS). Starting the app again, or clicking the Dock icon on macOS, recreates the window. The first time the window is closed, an OS notification says it is still running in the tray. Quit with "Quit" in the tray menu or Quit (`⌘Q`) on macOS. Where the tray icon cannot be shown (e.g. Linux without AppIndicator), closing the window still quits. Pairing requests that arrive while the app is in the tray are announced with an OS notification. Up to v0.25.0 closing the window quit the app (turn the setting off to get that back). (#324, #88)
- **Starting `crateforge --server` while the desktop app runs normally now turns the running app into the server**: it restarts the API server with the `--server` options (`--port`, `--lan` / `--no-lan`) regardless of the "enabled" setting, reports `mode` = `server` in `GET /api/health`, and from then on stays in the tray when the window is closed (the settings show "running as a server"). It does not switch when `--data-dir` differs (this is logged). Previously nothing happened and the command exited with code 0. (#324, #88)
- **"Update now" in the app quits the app after launching the installer**, so the installer can replace the executable now that closing the window keeps the app running. (#324)
- **The USB export destination list now shows only external USB sticks and SD cards**: `devices list` in rbx-cli 1.13.0 returns only volumes the OS confirms as external USB / SD storage (also Thunderbolt / FireWire on macOS). Internal drives, network shares (NAS, SMB/NFS) and WSL mounts such as `/mnt/c` are no longer listed and cannot be ejected from the dialog. Picking them with "フォルダ…" (Folder…) still works. The "内蔵" (internal) label in the list is gone, and all listed devices share one icon and are no longer sorted by it. (#341)

#### Desktop
- **Sort names (Sort Name / Sort Artist / Sort Album / Sort Album Artist)**: each track can now carry sort names. Edit them in the collapsible "並べ替え用の読み（Sort）" (sort names) section of Get Info / Edit (also for several tracks at once); edits can be undone from the activity history. They are imported from the file tags (ID3 TSOT / TSOP / TSOA / TSO2, MP4 sonm / soar / soal / soaa, Vorbis TITLESORT / ARTISTSORT / ALBUMSORT / ALBUMARTISTSORT) and the iTunes XML `Sort Name` etc., written back to the tags when edited, and exported to the iTunes XML. Re-importing an XML fills in only sort names that are not set yet. Tracks imported by earlier versions do not have the sort names from their tags; re-import the files or the XML to get them (sort names that exist only in the tags are not removed when other fields are edited). The API Track gains `sortName` etc., which `PATCH /api/tracks` can update. Server-to-server sync does not carry them yet. (#156)
- **Fixed a second launch or an opened file being ignored right after startup (Linux)**: a launch forwarded before startup finished was dropped. It is now queued and handled at the end of startup (not when startup stopped because the library is in use). (#324, #88)
- **Fixed the process relaunched by the in-app update, or an app started while the previous one was exiting, sometimes disappearing**: it was forwarded to the exiting process and lost. The new process now waits (up to 10 seconds) for the old one to exit, and launches forwarded while exiting are started again after the exit. At startup the desktop app also waits briefly (up to 3 seconds) if an exiting previous process still holds the library lock, instead of failing with "a server is running on the same library". (#324, #88)
- **OS media controls and media keys now work without a window**: metadata updates and button handling used to go through the UI (WebView), so while the window was closed or never opened while in the tray, the Windows media overlay, macOS "Now Playing" and Linux MPRIS showed nothing and the media keys did nothing. The backend now updates them directly from the playback state (the cast state while casting) and handles the buttons with the backend playback controls (the same as the Remote API). On Windows, SMTC is bound to a hidden window instead of the main window, so it keeps working when the window is closed or recreated. Also, pressing play while stopped now plays from the current queue position (it used to do nothing), seeking is supported (MPRIS set-position / relative seek, Windows set-position), and MPRIS Raise opens the window. The internal IPC `update_smtc` and the `smtc-button` event are removed. (#324, #88)
- **Manual Key overrides are now carried by server-to-server sync**: Key overrides were not carried by fetch, re-sync or write-back, so a key fixed on the main server never reached the take-out PC, and vice versa. They are now merged three-way like ratings and titles (fetch and re-sync bring the main server's overrides to this PC; overrides set or cleared here are sent by write-back; if both sides differ, the write-back confirmation offers "Key（手動上書き）" to choose from, shown in the Key notation setting). Clearing an override (back to the analyzed key) is carried too. Overrides are never mixed into the analysis transfer (`/api/analysis/lookup`, pushing to the main server). With a main server older than v0.13.0 (which does not send overrides), overrides are not compared and local ones are kept. On the first sync after updating, overrides that exist only on the main server are pulled in, and tracks overridden to different keys on both sides show up as conflicts. Overrides pulled in by write-back can be undone from the activity history (source "sync") like other fields. (#195)
- **Import and export M3U / M3U8 playlists**: "取り込み ▾" (Import) → "M3U プレイリストを取り込む…" creates a new playlist from an `.m3u` / `.m3u8` file. Tracks are matched to the library by file path (case-insensitive on Windows / macOS, NFC / NFD-insensitive on macOS, links and hard links count as the same track); tracks not in the library are imported like "Add Files" when the file exists. Missing files and URLs are not imported and are listed after the import. Relative and absolute paths, `file://` URLs, Windows `\` separators, UTF-8 (with or without BOM) and Shift_JIS / Windows-1252 `.m3u` files are read. "M3U8 に書き出し…" (Export to M3U8) in the sidebar playlist context menu and the ⋯ menu (for the playlist on screen) writes normal and smart playlists as UTF-8 M3U8 with `#EXTINF`, using relative paths (default; tracks on another drive stay absolute) or absolute paths. Writing an M3U8 alongside the USB export is not included. (#290)
- **Fixed the known limitations of output device selection**: (1) if there was no output device at startup, connecting one later did not open it. It now opens the chosen device (or the system default if the chosen one is not there) within a few seconds of a device appearing. (2) Devices with the same name could not be told apart. The choice is now saved with the device ID as well as the name and looked up by ID (older name-only settings are looked up by name and re-saved with the ID once opened). In Settings, the second and later devices with the same name get a number such as "(2)". (3) Listing and switching output devices now run on a dedicated blocking worker thread, so slow enumeration does not hold up the UI or other work. (4) While replacing a lost device, the position kept advancing, so playback could resume up to about 0.5 s ahead. It now resumes from the position actually played, and the position display stops until the output is reopened. Also, with "System default" selected, the output is reopened only when the OS default has changed since the last check (previously an environment where the opened device's name differed from the reported default could reopen every few seconds). (#203, #292)
- **Fixed playback getting stuck after seeking while the audio output is gone (e.g. right after unplugging a USB DAC)**: with a dead output stream the seek waited forever for the audio side while holding the playback engine, so the output was never reopened and the position display froze. Seeks made while the output is lost now only record the position (shown right away) and playback resumes from it when the output is reopened. A seek on an output whose loss has not been detected yet gives up after at most 2 seconds and treats the output as lost, which reopens it. Also fixed choosing an output device in Settings while the output was being reopened sometimes being overwritten by the previous choice (the latest choice now wins). (#203, #334)
- **Save a search as a Smart Playlist**: while searching, a button at the right end of the search box (and "検索をスマートプレイリストとして保存…" / Save search as smart playlist… in the command palette) opens a name dialog (defaulting to the query) and creates a dynamic Smart Playlist that matches the same tracks as the search (search text + filter chips; a search inside a playlist also gets "is in that playlist"), then opens it. The creation is recorded in the activity history and can be undone. The conversion goes through the same parser as the search SQL (free text → the new "any text" field, `artist:` etc. → contains, `genre:` → the new tag-wise operator "has tag", `bpm:` / `year:` / `energy:` → ≥ and ≤, `rating:` → the same star intervals as search including unrated-as-0, `key:compat:` → an OR group, `analyzed:` / `missing:` → the new 1/0 fields). Terms that cannot be expressed with the same meaning (`tag:`, text containing the `%` / `_` wildcards, unreadable `key:` values) disable saving and are listed with the reason; nothing is silently dropped. The new fields and operator are also available in the Smart Playlist editor. The reverse direction (Smart Playlist → search) is not included yet. Also fixed a search with `key:` followed by certain non-ASCII text failing. (#127)
- **In-app updates on macOS and Linux (AppImage)**: as on Windows, "Update now" / "Update when closing" in the update banner download the new version, replace the app in place and restart it (keeping the launch arguments). On macOS the whole `.app` is replaced, using the new `Crateforge_<version>_aarch64.app.zip` release asset. The download must come from this repository's Releases and match the SHA-256 the release lists for the asset, and the extracted `.app` must have the same executable name and bundle ID as the running app; the swap is rolled back on failure. Without a matching SHA-256 nothing is applied and the release page opens instead. If macOS App Management blocks the replacement, the error is shown, and a scheduled "update when closing" is cancelled and opens the release page (on Windows too, a failed "update when closing", e.g. while offline, now cancels the schedule and opens the release page). When the folder containing the `.app` is not writable, the app runs from the dmg, or it runs straight from Downloads (App Translocation), the release page is opened as before. On Linux the AppImage file is replaced, after the same SHA-256 check, only when this app itself runs as an AppImage (an `$APPIMAGE` inherited from another AppImage is ignored; the file name is kept, so shortcuts keep working; the version in the file name stays the old one). `.deb` installs keep updating manually from the release page. (#338)
- **macOS builds are now code-signed**: they used to be unsigned. CI signs them with a self-signed certificate registered in the repository (ad-hoc if none is registered). They are not notarized by Apple, so bypassing Gatekeeper on first launch is still needed (but not for versions installed by the in-app updater). (#338)
- **The USB export destination list no longer offers Google Drive**: the virtual drive of Google Drive for desktop (e.g. `G:\`) showed up as a FAT32 internal disk and could be picked alongside USB sticks. Volumes that are not removable are now left out when their label starts with "Google Drive" (or "GoogleDrive") or their root contains `.shortcut-targets-by-id`. Removable devices are never left out. Picking the drive with "フォルダ…" (Folder…) still works (a remembered destination on that drive still shows in the path field). (#340)
- **USB export now uses rbx-cli 1.13.0 (rbxport 1.13)**: the jump from 0.3.0 is because rbx-cli's version now follows rbxport's; the protocol is still 2 (compatible). Download it again from the dialog (or Settings → USB export). (#341)
  - **The first USB export after updating takes longer (once)**: rbxport 1.13 changed its analysis output (beat phase and downbeat choice, the detail waveform, AAC M4A start / end timing), so every track being exported is analysed again, and every track's analysis files, the artwork, `export.pdb` and `exportLibrary.db` are rewritten. Audio already on the stick is not copied again. Later exports only rewrite what changed, as before.
  - The analysis cache now survives future rbxport updates that leave the analysis output unchanged (it used to be rebuilt whenever rbxport changed).
  - Writing a track (or its conversion) of 4 GiB or more to a FAT32 stick now stops the export without changing the stick's library (format the stick as exFAT, or leave the track out). An over-long My Tag or colour name, and missing or unreadable analysis files of a track already on the stick, also stop it before writing. Each of these reasons has its own Japanese message. A source that cannot be read as audio is reported as such.
  - FLAC tracks copied as FLAC now get the seek index rekordbox writes (`PVB2` in the `.EXT`).
  - Fixed tracks whose paths collided being written to `export.pdb` with mixed `\` / `/` paths on Windows.
  - `exportLibrary.db` is now written with the DB version rekordbox 7.2 uses (`10000`); sticks from earlier versions are still read.
  - ALAC in `.m4a` is now recorded with the ALAC file type (it used to be treated as AAC).

## [v0.25.0] - 2026-12-09

<!-- [installer-required] -->

### 日本語

#### 仕様変更
- **`/api/health` の `name` の既定がホスト名に**: サーバー名が未設定のとき、`name` は `"crateforge"` ではなくこの PC のホスト名を返す。 (#302, #92)
- **モバイルの `disconnect()` の既定は一覧からも削除**: 切断するとサーバー一覧からも消える。一覧に残すには設定の「切断（一覧に残す）」（`keepUrl`）を選ぶ。 (#302, #92)
- **TV の「切断」はサーバーを一覧に残す**: トークンも残るので、一覧から選び直せる。 (#302, #92)
- **評価（星）の条件の意味を検索とスマートプレイリストでそろえた**: 整数の値は「その星〜その星半」（`rating:3`・「評価 が 3」は 3 星と 3.5 星）、小数点付きの値はちょうどその値（`rating:3.0` は 3 星だけ、`3.5` は 3.5 星だけ）。大小比較も同じ区間で決まるので、`>3` は 4 星以上（これまでは 3.5 星も含んでいた）、`<=3` は 3.5 星まで（これまでは 3 星まで）になる。3 星だけを指すときは `3.0` を使う。既存のスマートプレイリストは、意味が変わる条件を初回起動時に 1 回だけ書き換えるので（`> 3` → `> 3.0` など）、一致する曲は変わらない。YAML ルールと iTunes の Smart Criteria から作る条件は `3.0` の形で保存する。アップグレード後に作った `is 3.0` を古いバージョンで開くと 3〜3.5 星として扱われる。 (#315)

#### モバイル・TV（フルビルド）
- **複数のサーバーに対応**: 設定 → サーバーで、サーバーの一覧・追加（今の接続はそのまま）・切替（ペアリングし直し不要、再生中のキューは消える）・名前の変更・削除ができる。起動時は前回のサーバーへ接続し、届かないときは別のサーバーへ自動で切り替える（キューがあるとき（再生中・一時停止中）は切り替えない）。1 サーバーにつながったアドレス（LAN と VPN など）を覚えて接続時に全部を同時に試す。IP が変わったら mDNS の新しいアドレスを足して追従し（TXT の serverId が一致した相手だけ）、mDNS で覚えたアドレスは最近の 5 件まで、入力したアドレス（VPN など）は自動では外さない（入力分が 5 件を超えたときだけ古いものから）。モバイルはサーバーのメニューから個別に忘れさせられる。前のアドレスに別の Crateforge がいて 401 になっても、他のアドレス・mDNS で確かめ直す（デスクトップは 401 に `X-Crateforge-Server-Id` を付ける）。ダウンロード・ピン留め・オフライン編集はサーバーごとに分かれる（保存先は `downloads/<serverId>/`）。サーバーを削除するとそのサーバーのダウンロードも消え、他のサーバーの分の容量はダウンロード管理に出て削除できる。トークンが失効した登録済みサーバーは「近くのサーバー」から選んでペアリングし直せる。旧形式の接続情報は移行される。 (#302, #92)

#### デスクトップ
- **サーバー名の設定**: 設定「モバイル・API」にサーバー名を追加（空欄はホスト名）。モバイル / TV のサーバー一覧に出る。mDNS の TXT に `id`（serverId）と `name` を載せる。 (#302, #92)
- **操作履歴と元に戻す（第 1 段）**: 曲の編集・評価・ジャンルタグ / Tags・プレイリストの変更・スマート条件の変更を、デスクトップと API の両方で操作履歴に残し、取り消せるようにした。操作の直後に「元に戻す」トーストが 8 秒出て、サイドバー下部の「履歴」で履歴を開ける（変更内容の確認・「元に戻す」）。元に戻すのは現在の状態への逆の変更で、その後に同じ項目が変わっていたら何もせず衝突一覧を出す（「衝突しない分だけ戻す」も選べる）。アートワーク・フォルダ削除・5000 件超の操作は記録のみで戻せない。「元に戻す」トーストは同時に 3 枚までで、同じ種類の操作が続いたら 1 枚を置き換える。保持は出所（デスクトップ / API / 同期）ごとに最新 1000 件・90 日。元に戻すとき整理（ファイル移動）はやり直さない。曲の削除・ファイル移動・同期は第 2 段で対応。API: `GET /api/activity` / `GET /api/activity/{id}` / `POST /api/activity/{id}/undo`（Undo はループバック専用、LAN からは `403`）。 (#306, #126)
- **操作履歴と元に戻す（第 2 段）**: 編集に伴う整理でファイルが動いた場合、移動したファイルが変わっておらず元の場所が空いていれば、元の場所そのものへ戻すようにした（メタデータを戻しても整理で動き直さない。その後に Crateforge でタグを編集しても戻せる。大文字小文字だけの改名も戻せる。同じ曲の変更が衝突したらファイルは動かさず、「衝突しない分だけ戻す」ではメタデータだけ戻す）。「ファイルの場所を指定…」も、元のファイルが残っていれば戻せる。母艦への書き戻しを 1 件として記録し（出所「同期」）、母艦から取り込んだ値は戻せる（母艦へ送った値は戻さず「母艦へ送信済み」と出す）。曲の削除・母艦への曲 / 解析の送信・退避は記録のみ（戻せない理由つき）。コマンドパレットの「元に戻す」と `Ctrl/Cmd+Z`（入力欄の外）で直前の戻せる操作を取り消せる。衝突の理由に「元の場所に別のファイルあり」「ファイルが変更済み」「母艦へ送信済み」を追加。API の `source` に `sync` が増えた。 (#308, #126)
- **コマンドパレット（`Ctrl+K` / macOS は `Cmd+K`）**: 機能を名前で検索して実行できる。入力欄にフォーカスがあっても開き、もう一度押すと閉じる（ほかのダイアログが開いている間は開かない）。日本語のラベルと英語名で fuzzy に絞り込み（例 `sim` → 似た曲を探す）、`↑` `↓` / `Enter` / マウスで実行する。ショートカットのある機能は横にキーを表示する（ショートカット一覧と同じ表記）。曲の選択が要るコマンドは選択が無いと灰色になり実行しない。「プレイリストに追加…」「プレイリストを開く…」「レーティング…」はパレット内で次の候補へ進む（空欄で `Backspace` / `Esc` で戻る）。「ライブラリから削除…」は確認ダイアログを開くだけで即座には消さない。ショートカット一覧に `Ctrl/Cmd+K` を追加し、一覧のキー表記をコマンドの定義から作るようにした（キーの処理もパレットと同じコマンドを呼ぶ）。 (#299, #130)
- **再生中の画面の負荷を減らした**: 再生位置は 250ms ごとに更新されるが、そのたびに画面全体（サイドバー・ツールバー・一覧・右ペイン・プレイヤーバー）が描き直され、設定全体を localStorage に書き直していた。再生位置を読むのはシークバー（経過時間・波形・残り時間）だけにし、各画面はストアの必要な値だけを購読するようにした。設定は永続化する値が変わったときだけ書き込む。サイドバーのセット履歴の件数は描画のたびに localStorage を読まず、保存・削除のときだけ読み直す。アルバム・アーティスト単位の Crate 追加は 1 回の更新で行う。見た目と操作は変わらない。 (#301, #293)
- **キーを Camelot の色で表示**: 一覧の Key 列、曲の編集の解析値、右レール（Crate・似た曲・再生中）のキーを、Camelot ホイールの色のチップにした。色は番号ごとの色相で A は暗め・B は明るめ、Key 表記の設定に関係なくキーで決まる（値は LP・ドキュメントと同じ）。手動上書きの `*` はそのまま。曲の再生中は、一覧の Key 列で再生中の曲と相性の良いキー（同じ・±1・A⇄B）のチップをうっすら強調する。画面全体の色は変えない。 (#323, #321)
- **アプリアイコンを Camelot の輪に**: 菱形のアイコンを、黒い角丸の下地に 12 色の輪を置いたものに変えた（小さいサイズでつぶれないよう 12 分割）。サイドバーのアイコン、LP のアイコン・ロゴ、ドキュメントの favicon（これまで 404）も同じ原本から作る。 (#323, #321)
- **USB 書き出しで使う rbx-cli を 0.3.0 に更新**: ダウンロードして使う rbx-cli を 0.2.0 から 0.3.0 に上げた。プロトコルは 2 のままで変更は追加のみのため、書き出しの動作は変わらない。0.3.0 の Windows ARM64 ビルドのチェックサムも固定した。 (#305)
- **類似曲・DJ アシスト・スマートプレイリストの評価を速くした**: 解析結果 (特徴ベクトル) を毎回 DB から読み直して JSON をパースしていたのを、プロセス内に覚えておいて使い回す。ライブラリの解析結果・曲の追加 / 削除・Key の手動上書きが変わると (どの経路の書き込みでも) 読み直すので、結果は変わらない。LAN API の `GET /api/tracks/{id}/similar` も同じキャッシュを使う (レスポンスは変更なし)。`GET /api/tracks?analyzed=` の絞り込みも同じキャッシュを使う (結果は変更なし)。 (#311)
- **Get Info で Key を上書きしたとき、全曲の解析結果を取り直さない**: 編集した曲の解析結果だけを引き直して差し替える (内部 IPC `get_analyses_for_tracks` を追加)。表示は変わらない。 (#311)
- DB に `cache_generation` テーブルと、`tracks` / `track_analysis` への書き込みで解析結果に関わる値が変わったときだけ世代を進めるトリガを追加した (キャッシュの無効化用。同じ内容の再インポートや同期では進まない)。旧版のアプリで開いてもそのまま動く。 (#311)
- 内部の Tauri IPC `get_all_analyses` は特徴ベクトル (`vector`) を送らず、代わりに `hasVector` (ベクトルが空でないか) を返す。画面は未解析の判定にしかベクトルを使っていないので表示は変わらない。LAN API の解析系レスポンスは変更なし。 (#311)
- **起動時に前回の曲を読み込めなくても、曲と再生位置を失わないようにした**: 外付けドライブが未接続、音声デバイスが無いなどで前回の曲を読み込めなかったとき、直後の自動保存で「曲なし」が書き込まれ、前回の曲と再生位置が消えていた。読み込めなかったときは保存済みの曲と位置を残す。別の曲を再生したとき、キューを空にしたとき、キューの今の項目が別の曲に変わったときだけ書き換える。シャッフルの切り替えや、前の項目の削除では書き換えない。 (#316)
- **「技術情報を再読み取り」でファイルサイズが変わった曲も読み直す**: これまではビットレートなどが未取得の曲だけが対象だった。ファイルサイズが記録と違う曲も読み直すので、アプリの外で再エンコードしたファイルも拾える。タグの書き戻しやアートワークの変更ではその場で記録のサイズをそろえるので、アプリで編集した曲は対象にならない。ファイルに届かない曲は対象にせず「N 曲のファイルを確認できませんでした」と出す。再エンコードでビット深度が無くなった曲（FLAC → MP3 など）は、ビット深度も空にする。 (#314)
- **解析を並列で走らせ、長い曲のメモリを減らした**: 解析は論理 CPU の半分（1〜4 本）で並列に走る（24 曲の一括解析で約 3 倍速）。デコード後のデータが大きくなる長い曲（20 分以上が目安）は他と重ねずに 1 曲ずつ処理する。スペクトルを 1 フレームずつ集計するようにして、60 分の曲のピークメモリが約 1.6 GB から約 0.7 GB に減った。解析結果は変わらない（再解析は不要）。アートワークの読み出しと取り込み時のタグ読み取りで、使わないデータ（音声情報・埋め込みカバー）を読まないようにした。 (#309)
- **DJ アシストで曲が変わったときの照合を速くした**: 曲が変わるたびに全曲を読んで照合用の索引を作り直していた。索引はライブラリが変わったときだけ作り直すので、2 曲目以降は 1 ms 程度で済む（4 万曲で約 360 ms → 約 1 ms）。候補の提案も、候補ごとの DB 問い合わせをまとめた。結果は変わらない。 (#312)
- **iTunes XML の書き出しとライブラリのスナップショットを軽くした**: スマートプレイリストがあると全曲を 2 回読んでいたのを 1 回にした。iTunes XML は全体を一度メモリに組み立てず（2 万曲で約 14 MB）、ファイルへ直接書く（一時ファイルから置き換えるのは今までどおり）。iTunes XML の読み込みでは、ファイルの存在確認を書き込み前にまとめて行う。出力の内容は変わらない。 (#313)

#### API
- **`GET /api/events`（Server-Sent Events）を追加**: `library-changed`・`analysis-progress`・`now-playing-changed`・`rip-progress` などのイベントを、WebView へ送るのと同じ名前・ペイロードで SSE として流す。認証はほかの GET と同じ（LAN はトークン必須）。`pairing-requested` はセッション ID とコードを含むので、この PC 自身からの接続にだけ流す。`GET /api/health` に `mode`（`desktop` / `server`）・`pid`・`capabilities`（`remotePlayback` / `analysis` / `transcode`）を追加（既存のフィールドは変えていない）。 (#307, #88)
- 内部: ヘッドレスのサーバー単体起動に向けて、API サーバー・解析ワーカー・CD 取り込み・ffmpeg の解決が `AppHandle` に直接依存しないようにした（`AppCtx` / `EventSink`）。デスクトップの挙動は変えていない。 (#307, #88)
- **管理用 API `POST /api/admin/pair/approve`・`GET /api/admin/pair/pending` を追加**: ペアリング要求の承認（`{ "code": "...", "role": "remote" | "sync" }`、`role` の既定は `remote`。結果は `{ "approved": true }`、コードが見つからないときは 404）と、承認待ちの一覧。この PC からの接続（Host / Origin もこの PC）で、かつヘッダ `X-Crateforge-Admin` が管理用シークレットと一致するときだけ受け付ける。LAN からは 403。`tailscale serve` や cloudflared のように localhost へ転送するトンネルでは外部からの接続もこの PC からに見えるので、接続元だけでは信頼しない。 (#310, #88)
- **管理用シークレット `admin-token`**: API サーバーを起動したとき（デスクトップ・サーバー常駐とも）、データフォルダに `admin-token` が無ければランダムな値で作る（macOS / Linux は本人だけが読める 0600）。管理用 API と `crateforge pair` が使う。起動中のサーバーの実ポートを `server-port` に書き、停止時に消す。 (#310, #88)
- **LAN からの 401 に `X-Crateforge-Server-Id` を付ける**: モバイル / TV が、前のアドレスで応答したのが別の Crateforge かどうかを見分けるのに使う。 (#302, #92)

#### サーバー常駐
- **`crateforge --server --headless` でサーバーだけを起動できるようにした**: ウィンドウも GUI ツールキット（GTK）も初期化しないので、モニターの無い Linux でも動く。データはデスクトップと同じ場所（`--data-dir` で変更可）を使い、ポートと LAN 公開は設定の値（`--port`・`--lan` / `--no-lan` で上書き）。設定で API サーバーを切っていても起動する。リモート再生（`/api/remote/*`）は 503、解析は投入したときだけ動く（自動では走らない）。ペアリング要求が来ると承認のコマンドを標準出力に出す。Ctrl+C / SIGTERM で止まる。同じデータで 2 つ目は起動しない。表示のある環境では `--headless` を付けたときだけヘッドレスで動く（付けなければトレイ常駐、下記）。 (#310, #322, #88)
- **`crateforge pair list` / `crateforge pair approve <CODE> [--role remote|sync]`**: 起動中のインスタンス（デスクトップでもサーバー常駐でも）のペアリング要求を、この PC のターミナルから一覧・承認する。終了コードは成功 0・そのほかのエラー 1・コードが見つからない 2・サーバーに繋がらない 3・使い方の誤り 64。`crateforge --help` / `--version` も追加。 (#310, #88)
- **Linux サーバー版（GTK 不要・x86_64 / aarch64）**: デスクトップの画面（Tauri / GTK / WebKitGTK）と再生エンジン（ALSA）を含まない、API サーバー専用のビルドを Release に添付する（`crateforge-server-<version>-linux-x86_64.tar.gz` / `-linux-aarch64.tar.gz`。バイナリ・説明・systemd unit の例入り）。GTK の入っていない Orange Pi などの aarch64 サーバーでも動く。`--server` で起動する（`--headless` 扱い）。引数なしでは起動せず終了コード 64。リモート再生・CD 取り込み・USB 書き出し・アプリ内アップデートは含まない。変換配信には `ffmpeg` が PATH に要る。ソースからは `cargo build --release --no-default-features` で作れる。 (#320, #88)

#### デスクトップ（サーバー常駐）
- **表示のある環境の `crateforge --server` はトレイに常駐するようにした**: ウィンドウを開かずにトレイ（通知領域・メニューバー）にアイコンを出し、API サーバーを設定の「有効」に関係なく起動する（ポートと LAN 公開は `--port`・`--lan` / `--no-lan` が優先。ヘッドレスと同じ決め方）。再生エンジンも動くので、リモート再生（`/api/remote/*`）・キャスト・OS のメディアキーも使える（`GET /api/health` は `mode=server`・`remotePlayback=true`）。トレイのメニューは「ウィンドウを開く」「終了」（Windows / macOS はアイコンのクリックでもウィンドウを開く）。ウィンドウを閉じてもプロセスは残り（WebView は破棄してメモリを返す）、「終了」で API サーバーを止めて終わる。起動行（`crateforge server listening on …`）はヘッドレスと同じ形式で標準出力に出す。ウィンドウが無いときのペアリング要求は OS の通知と標準出力・ログで知らせる。`--headless` を付けるか表示が無いときは従来どおりヘッドレス。 (#322, #88)
- **2 回目の起動でウィンドウを開く**: アプリが動いているときにもう一度起動すると（ショートカット・exe・「このアプリで開く」）、新しいプロセスは作らず、動いているプロセスのウィンドウを開く（トレイ常駐で閉じていれば作り直す）。開いたファイルは従来どおり再生する。`--server` 付きの 2 回目の起動は何もしない。通常起動の見た目と挙動（ウィンドウを閉じたら終了）は変えていない。メインウィンドウの生成は `tauri.conf.json` の自動生成（`create: false` にした）から起動処理に移した（属性は同じ）。 (#322, #88)
- **ログイン時にサーバーとして起動する（設定 > モバイル・API、`crateforge autostart enable|disable|status`）**: オンにすると OS のログイン時に `crateforge --server`（トレイ常駐）を起動する。既定はオフ。Windows はこのユーザーの `Run`、macOS は LaunchAgent、Linux は XDG autostart に登録する。CLI の終了コードは成功 0・失敗 1・使い方の誤り 64。Linux サーバー版では `autostart` は使えない（終了コード 64。systemd などを使う）。 (#322, #88)
- **挙動の変更: ヘッドレスのサーバーが動いているあいだは、同じライブラリのデスクトップ版を開けなくした**: デスクトップ（通常起動・トレイ常駐）も起動時にデータフォルダの `server.lock` を取る。`crateforge --server --headless` が同じデータフォルダで動いていると、「サーバー（crateforge --server）が同じライブラリで動いています。止めてから開いてください。」と出して終了する（終了コード 1）。今までは同時に起動できてしまい、同じデータベースへ 2 つのプロセスから書き込み、API サーバーのポートも取り合っていた。逆に、デスクトップが動いているあいだはヘッドレスのサーバーも起動しない（終了コード 1、従来のサーバー同士と同じ）。 (#322, #88)
- デスクトップ版も `--data-dir <PATH>` でデータの置き場所（データベース・キャッシュ・ログ・WebView のデータ・ウィンドウの位置）を変えられるようにした（`--server` と同じ）。 (#322, #88)

#### ドキュメント
- **ドキュメントと LP のデザインを Camelot ホイールに作り直した**: ページごとに Camelot キーの色を割り当て、相性の良いキーのページへのリンクを出す。LP は回せるホイールで機能を紹介する。 (#300)

### English

#### Spec changes
- **Default `name` in `/api/health` is now the host name**: when no server name is set, `name` returns this PC's host name instead of `"crateforge"`. (#302, #92)
- **Mobile `disconnect()` now removes the server from the list by default**: disconnecting also removes it from the server list. To keep it, choose "Disconnect (keep in list)" in settings (`keepUrl`). (#302, #92)
- **TV "Disconnect" keeps the server in the list**: the token is kept too, so you can pick it again from the list. (#302, #92)
- **Star-rating conditions now mean the same in search and smart playlists**: a whole number means that star value up to its half star (`rating:3` and "Rating is 3" match 3 and 3.5 stars); a value with a decimal point means exactly that value (`rating:3.0` matches only 3 stars, `3.5` only 3.5 stars). Comparisons use the same ranges, so `>3` now means 4 stars and up (it used to include 3.5) and `<=3` now includes 3.5 stars (it used to stop at 3). Use `3.0` to mean exactly 3 stars. Existing smart playlists are rewritten once at the first launch wherever the meaning would change (`> 3` → `> 3.0` and so on), so they keep matching the same tracks. Conditions created from YAML rules and iTunes Smart Criteria are now saved as `3.0`. An `is 3.0` written after upgrading is read as 3–3.5 stars by older versions. (#315)

#### Mobile / TV (full build)
- **Multiple servers**: Settings → Server lists, adds (the current connection stays), switches (no re-pairing; the playback queue is cleared), renames and removes servers. At launch the app connects to the last server and switches to another one automatically if it is unreachable (not while there is a queue, whether playing or paused). The same server is followed across IP changes (mDNS; only peers whose TXT serverId matches). Every address that reached a server (LAN and VPN, for example) is remembered and all of them are tried at once when connecting. Addresses learned through mDNS are kept up to the 5 most recent; addresses you typed in (a VPN, for example) are never dropped automatically (only the oldest typed ones beyond 5). On mobile, a single address can be forgotten from the server's menu. If an old address now answers with 401 from a different Crateforge, the other addresses and mDNS are re-checked (the desktop adds `X-Crateforge-Server-Id` to 401 responses). Downloads, pins and offline edits are kept per server (stored under `downloads/<serverId>/`). Removing a server also deletes its downloads, and the space used by other servers' downloads is shown in Downloads, where it can be deleted. A registered server whose token was revoked can be paired again from "nearby servers". The old connection format is migrated. (#302, #92)

#### Desktop
- **Server name setting**: added a server name to the "Mobile / API" settings (empty = host name). It is shown in the mobile / TV server list. The mDNS TXT record now carries `id` (serverId) and `name`. (#302, #92)
- **Activity history and undo (phase 1)**: edits to tracks, ratings, genre tags / Tags, playlist changes and smart criteria changes are now recorded in an activity history, from both the desktop and the API, and can be undone. An "Undo" toast appears for 8 seconds after an operation, and "History" at the bottom of the sidebar opens the history (see what changed, and undo). Undo applies the inverse change to the current state; if the same item has changed since, nothing is written and the conflicts are shown (you can also "undo the non-conflicting items"). Artwork, folder deletion and operations on more than 5000 items are recorded only. Up to 3 of these toasts are shown at once, and repeating the same kind of operation replaces a single toast. The history keeps the latest 1000 entries per source (desktop / API / sync) or 90 days. Undo never re-organizes (moves) files. Deleting tracks, moving files and sync are covered in phase 2 (below). API: `GET /api/activity` / `GET /api/activity/{id}` / `POST /api/activity/{id}/undo` (undo is loopback only: `403` from the LAN). (#306, #126)
- **Activity history and undo (phase 2)**: when an edit organizes (moves) a file, undo moves it back to the exact original path if the moved file is unchanged and the original path is free (restoring the metadata does not re-organize it; later tag edits in Crateforge don't block it, and case-only renames work; if any change of the track conflicts the file stays put, and "undo the non-conflicting items" reverts only the metadata). "Locate file…" can be undone while the original file still exists. A writeback to the mothership is recorded as one entry (source "sync"); values pulled from the mothership can be undone, values sent to it are not reverted and show as "sent to mothership". Deleting tracks, sending tracks / analyses to the mothership and evicting are recorded only, with the reason. **Undo** in the command palette and `Ctrl/Cmd+Z` (outside text fields) revert the latest undoable operation. New conflict reasons: another file at the original path, file modified, sent to mothership. The API `source` can now be `sync`. (#308, #126)
- **Command palette (`Ctrl+K`, `Cmd+K` on macOS)**: search for a feature by name and run it. It opens even while a text field has focus and closes when pressed again (it does not open while another dialog is open). It filters fuzzily by the Japanese label and the English name (e.g. `sim` → Find Similar) and runs with `↑` `↓` / `Enter` / the mouse. Features with a shortcut show their keys next to the name (the same notation as the shortcut list). Commands that need selected tracks are greyed out and do nothing when nothing is selected. "Add to playlist…", "Open playlist…" and "Rating…" continue with a second list inside the palette (`Backspace` on an empty field or `Esc` goes back). "Delete from library…" only opens the confirmation dialog. The shortcut list gains `Ctrl/Cmd+K` and now builds its key labels from the command definitions (the key handlers call the same commands as the palette). (#299, #130)
- **Less work while playing**: the playback position updates every 250 ms, and each update re-rendered the whole window (sidebar, toolbar, list, right rail, player bar) and rewrote all settings to localStorage. Only the seek bar (elapsed time, waveform, remaining time) now reads the position, and each view subscribes to just the store values it uses. Settings are written only when a persisted value changes. The sidebar's set-history count is no longer read from localStorage on every render; it is re-read only on save/delete. Adding an album or artist to the Crate is one store update. No visible or behavioural change. (#301, #293)
- **Keys in Camelot colours**: the Key column, the analyzed key in the track editor and the keys in the right rail (Crate, Similar, Now Playing) are now chips in Camelot-wheel colours. Each number has its own hue, A is darker and B brighter, and the colour depends only on the key, not on the notation setting (the values match the site and docs). The `*` for manual overrides stays. While a track is playing, the Key column faintly highlights the chips of keys that mix well with it (same, ±1, A⇄B). The window's accent colour does not change. (#323, #321)
- **App icon is now a Camelot ring**: the diamond icon becomes a 12-colour ring on the black rounded square (12 slots so it stays readable at small sizes). The sidebar icon, the site icon and logo, and the docs favicon (previously a 404) come from the same source. (#323, #321)
- **rbx-cli used for USB export updated to 0.3.0**: the downloaded rbx-cli is now 0.3.0 (was 0.2.0). The protocol stays at 2 and all changes are additive, so export behavior is unchanged. The checksum for the 0.3.0 Windows ARM64 build is also pinned. (#305)
- **Faster similar tracks, DJ assist and smart playlist evaluation**: the analysis results (feature vectors) were re-read from the DB and their JSON re-parsed on every call; they are now kept in memory and reused. Any change to analysis results, added / deleted tracks or manual key overrides (through any write path) triggers a re-read, so results are unchanged. The LAN API `GET /api/tracks/{id}/similar` shares the same cache (response unchanged). The `GET /api/tracks?analyzed=` filter uses the same cache (results unchanged). (#311)
- **Overriding a key in Get Info no longer reloads every track's analysis**: only the edited tracks' analysis results are re-read and patched in (new internal IPC `get_analyses_for_tracks`). Nothing visible changes. (#311)
- The DB gains a `cache_generation` table and triggers that bump a generation only when a write to `tracks` / `track_analysis` actually changes analysis-relevant values (for cache invalidation; re-importing or re-syncing unchanged data does not bump it). Older app versions still open the DB as before. (#311)
- The internal Tauri IPC `get_all_analyses` no longer sends the feature `vector`; it returns `hasVector` (whether the vector is non-empty) instead. The UI only used the vector to tell unanalyzed tracks, so nothing visible changes. LAN API analysis responses are unchanged. (#311)
- **The last track and position survive a failed restore at launch**: when the last track could not be loaded at launch (an external drive not connected, no audio device, …), the next automatic save wrote "no track", so the track and position were lost. They are now kept until you play another track, clear the queue, or the current queue item changes to a different track. Toggling shuffle or removing earlier items does not discard them. (#316)
- **"技術情報を再読み取り" (re-read technical info) also re-reads tracks whose file size changed**: it used to cover only tracks with missing bitrate etc. Tracks whose file size no longer matches the stored one are now re-read too, which catches files re-encoded outside the app. Tag writebacks and artwork changes update the stored size right away, so tracks edited in the app are not picked up. Files that cannot be reached are skipped and reported as "could not check N tracks". A re-encode that drops the bit depth (FLAC → MP3, for example) now clears it. (#314)
- **Analysis runs in parallel and uses less memory on long tracks**: analysis now runs on half the logical CPUs (1–4 workers), about 3× faster on a 24-track batch. Long tracks whose decoded audio would be large (roughly 20 minutes or more) run alone. The spectrum is aggregated frame by frame, so peak memory for a 60-minute track drops from about 1.6 GB to about 0.7 GB. Analysis results are unchanged (no re-analysis needed). Reading artwork and reading tags on import no longer load data they don't use (audio properties, the embedded cover). (#309)
- **Faster matching in DJ assist when the track changes**: every track change re-read the whole library and rebuilt the match index. The index is now rebuilt only when the library changes, so later track changes take about 1 ms (about 360 ms → about 1 ms with 40,000 tracks). Suggestions now fetch their candidates in one query instead of one per candidate. Results are unchanged. (#312)
- **Lighter iTunes XML export and library snapshot**: with smart playlists, every track was loaded twice; now once. The iTunes XML is written straight to the file instead of being built in memory first (about 14 MB for 20,000 tracks); it is still written to a temp file and renamed. On iTunes XML import, file-existence checks now run before the write transaction. The output is unchanged. (#313)

#### API
- **Added `GET /api/events` (Server-Sent Events)**: streams events such as `library-changed`, `analysis-progress`, `now-playing-changed` and `rip-progress` with the same names and payloads sent to the WebView. Authentication follows the other GET endpoints (LAN requires a token). `pairing-requested` carries the session ID and code, so it is only sent to connections from this PC. `GET /api/health` now also returns `mode` (`desktop` / `server`), `pid` and `capabilities` (`remotePlayback` / `analysis` / `transcode`); existing fields are unchanged. (#307, #88)
- Internal: the API server, analysis worker, CD ripping and ffmpeg resolution no longer depend on `AppHandle` directly (`AppCtx` / `EventSink`), in preparation for a headless server mode. Desktop behavior is unchanged. (#307, #88)
- **Added admin endpoints `POST /api/admin/pair/approve` and `GET /api/admin/pair/pending`**: approve a pairing request (`{ "code": "...", "role": "remote" | "sync" }`, `role` defaults to `remote`; returns `{ "approved": true }`, or 404 when the code is not found) and list pending requests. They are accepted only from this PC (Host / Origin must also point to this PC) and only when the `X-Crateforge-Admin` header matches the admin secret. LAN requests get 403. Tunnels that forward to localhost, such as `tailscale serve` or cloudflared, make outside connections look local, so the connection source alone is not trusted. (#310, #88)
- **Admin secret `admin-token`**: when the API server starts (desktop or server mode), an `admin-token` file with a random value is created in the data folder if missing (mode 0600 on macOS / Linux). The admin endpoints and `crateforge pair` use it. The running server's actual port is written to `server-port` and removed when it stops. (#310, #88)
- **LAN 401 responses carry `X-Crateforge-Server-Id`**: mobile / TV use it to tell whether an old address is now answered by a different Crateforge. (#302, #92)

#### Server mode
- **`crateforge --server --headless` runs only the server**: no window and no GUI toolkit (GTK) is initialized, so it runs on Linux machines without a monitor. It uses the same data location as the desktop app (override with `--data-dir`); the port and LAN exposure come from the settings (override with `--port`, `--lan` / `--no-lan`). It starts even if the API server is turned off in the settings. Remote playback (`/api/remote/*`) returns 503 and analysis runs only when requested (never automatically). Pairing requests are printed to stdout together with the command to approve them. Ctrl+C / SIGTERM stops it. A second server with the same data does not start. With a display it runs headless only with `--headless` (otherwise it stays in the tray; see below). (#310, #322, #88)
- **`crateforge pair list` / `crateforge pair approve <CODE> [--role remote|sync]`**: list and approve pairing requests of the running instance (desktop or server mode) from a terminal on this PC. Exit codes: 0 success, 1 other errors, 2 code not found, 3 cannot connect to the server, 64 usage error. Also added `crateforge --help` / `--version`. (#310, #88)
- **Linux server build (no GTK, x86_64 / aarch64)**: releases now include an API-server-only build without the desktop UI (Tauri / GTK / WebKitGTK) or the playback engine (ALSA): `crateforge-server-<version>-linux-x86_64.tar.gz` / `-linux-aarch64.tar.gz` (binary, notes and an example systemd unit). It runs on aarch64 servers without GTK such as an Orange Pi. Start it with `--server` (always headless); without arguments it exits with code 64. Remote playback, CD ripping, USB export and in-app updates are not included. Transcoding needs `ffmpeg` on PATH. Build it from source with `cargo build --release --no-default-features`. (#320, #88)

#### Desktop (server mode)
- **`crateforge --server` stays in the tray when a display is available**: no window opens; an icon appears in the tray (notification area / menu bar) and the API server starts regardless of the "enabled" setting (the port and LAN exposure follow `--port` and `--lan` / `--no-lan` first, the same rule as headless mode). The playback engine runs too, so remote playback (`/api/remote/*`), casting and the OS media keys work (`GET /api/health` reports `mode=server`, `remotePlayback=true`). The tray menu has "ウィンドウを開く" (open window) and "終了" (quit); on Windows / macOS clicking the icon also opens the window. Closing the window keeps the process (the WebView is destroyed to release its memory); "Quit" stops the API server and exits. The startup line (`crateforge server listening on …`) is printed in the same format as headless mode. Pairing requests while no window is open are announced with an OS notification and on standard output / in the log. With `--headless` or without a display it runs headless as before. (#322, #88)
- **Starting the app again opens the window**: starting it while it is running (a shortcut, the executable, "Open with") does not create a new process; it opens the window of the running process (re-creating it if it was closed in tray mode). Opened files play as before. A second start with `--server` does nothing. The normal launch looks and behaves the same (closing the window quits). The main window is now created by the startup code instead of automatically from `tauri.conf.json` (now `create: false`), with the same attributes. (#322, #88)
- **Start as a server at login (Settings > Mobile & API, `crateforge autostart enable|disable|status`)**: when on, `crateforge --server` (tray mode) starts when you log in. Off by default. Registered in the current user's `Run` key on Windows, as a LaunchAgent on macOS and as an XDG autostart entry on Linux. CLI exit codes: 0 = success, 1 = failure, 64 = usage error. Not available in the Linux server build (exit code 64; use systemd or similar). (#322, #88)
- **Behavior change: the desktop app no longer opens while a headless server runs on the same library**: the desktop app (normal launch and tray mode) now also takes `server.lock` in the data folder at startup. If `crateforge --server --headless` is running on the same data folder, it shows "a server (crateforge --server) is running on the same library; stop it before opening" and exits (exit code 1). Previously both could start, writing to the same database from two processes and fighting over the API server port. Conversely, a headless server no longer starts while the desktop app is running (exit code 1, as with two servers before). (#322, #88)
- The desktop app also accepts `--data-dir <PATH>` to move its data (database, cache, logs, WebView data and window position), like `--server`. (#322, #88)

#### Docs
- **Docs and landing page redesigned around the Camelot wheel**: each docs page has a Camelot key colour and links to pages in compatible keys; the landing page presents features on a rotatable wheel. (#300)

## [v0.24.0] - 2026-12-07

### 日本語

#### 仕様変更
- **アルバムタグの無い曲を 1 つの「不明なアルバム」にまとめない**: これまでアルバムタグの無い曲はライブラリ全体で 1 枚の「不明なアルバム」になり、数千曲のアルバムができていた。アーティストのある曲は**アーティストごと**の「不明なアルバム」（Artists 表示で展開したときと同じまとまり）、アーティストも無い曲は**ファイルの親フォルダごと**の「不明なアルバム」（サブタイトルにフォルダ名）に分ける。デスクトップのアルバム表示（ライブラリ・プレイリスト・検索・Inbox・最近再生した曲）、モバイル・TV のアルバム一覧、ダウンロード済みのアルバム一覧で同じ分け方になる。API: `GET /api/albums` は不明なアルバムをアーティストごと / フォルダごとの `album: ""` の行で返し、行に `albumKey`（フォルダごとの行は `folderPath` も）を付ける。`GET /api/tracks?albumKey=` でその行の曲だけを引ける。古いクライアントの `?album=&albumExact=true` は従来どおりアルバムの無い曲を全部返す。 (#281)

#### デスクトップ
- **変換して置き換え・取り込みの API は、ループバック以外の名前で呼ばれたら拒否する**: `POST /api/convert-replace`（状態の取得も含む）と `/api/import` 系は、`Host` が `localhost` / `127.0.0.1` / `[::1]` でないリクエストと、ループバック以外の `Origin` が付いたリクエストを `403` にする（ブラウザで開いたページからこの PC の API を呼ばせる攻撃への対策）。独自のホスト名を付けて呼んでいたスクリプトやプロキシは `localhost` か `127.0.0.1` で呼ぶ必要がある。 (#289)
- **DJ アシスト（ミニ画面）**: 別の DJ ソフトで今かけている曲をもとに、次にかけられそうな曲を出す小さなウィンドウ（常に手前・枠なし）を追加。今の曲は Traktor / Mixxx の配信機能（Icecast、`127.0.0.1:8010`、既定オフ）で受け取るか、ミニ画面で手動で選ぶ。ライブラリの曲に特定し（候補が複数なら選び直せる）、このセッションでかけた曲を除いて、Key・BPM の差・理由つきで提案する。`GET /api/now-playing` でも読める。 (#280)
- **API からファイル・フォルダを取り込めるようにした**: これまで取り込みは GUI からしかできなかった。`POST /api/import/plan`（`{paths}`）で取り込み前の確認（各ファイルのタグと、取り込み済みの曲との一致・同じパス・破損の疑い）を返し、`POST /api/import` で取り込む。`{paths}` を渡すと、同じパスが登録済みのファイル・破損の疑いがあるファイル・取り込み済みの曲と一致したファイルを取り込まず（`duplicates: "import"` / `importBroken: true` で変更できる）、取り込まなかったファイルを `planSkipped` で返す。`{items}` を渡すとファイルごとに取り込む・スキップ・置き換えを指示できる。整理先フォルダの設定は GUI の取り込みと同じ。この PC のパスを読むためループバック専用で、LAN からはトークン・ロールに関係なく `403`。GUI の取り込みは変更していない。 (#287)
- **一覧のセルをその場で編集**: List 表示で `F2` か右クリック「曲名を編集」で曲名をその場で編集できる。`Enter` で保存、`Esc` で取り消し、別の行をクリックするなどフォーカスが外れたら保存。`Tab` / `Shift+Tab` で保存して同じ行のアーティスト・アルバム・アルバムアーティスト・年・曲番号・BPM へ移る。保存は Get Info と同じ（ライブラリとファイルのタグ）。ほかのアプリに切り替えただけでは保存せず、編集中のまま残る。日本語入力の変換を確定する `Enter` では保存しない。 (#276)
- **曲名のコピー**: `Ctrl+C`（macOS は `Cmd+C`）か右クリック「曲名をコピー」で、選択中の曲の曲名を表示順・改行区切りでコピーする（1,000 曲まで）。 (#276)
- **Albums 表示のキーボード操作**: 矢印 / `Home` / `End` でカードを移動、`Enter` で展開、展開中は `↓` で曲一覧へ入って `↑` `↓`（`Shift` で範囲）で選択、`Enter` で再生、`Esc` でカードへ戻る。メニューを開いている間はメニューの操作を優先する。 (#276)
- **右クリックメニューのアクセラレータキー**: 曲の右クリックメニューの各項目をキー 1 つで選べる（項目の右端に表示）。 (#276)
- **スリープからの復帰時などに画面が固まる問題を修正**: 再生状態の取得が出力デバイスの開き直しを待って画面の処理を止めていた。画面の処理と別のスレッドで行い、前の取得が終わるまで次を送らない。 (#275)
- **ライブラリのテキストスナップショット**: ライブラリの内容（曲・アルバム・プレイリスト・解析値・タグ）を、検索しやすいチャンク分割 JSON（`index.json` + `artists/<bb>/<アーティスト>.json` + `playlists/<フォルダ>/<名前>.json`）としてフォルダへ書き出せるようにした。library.db のバックアップを置き換えるものではなく、履歴つきで検索できる「読める複製」（復元はできない）。設定 → ライブラリで有効にすると iTunes XML の自動エクスポート成功時とアプリの起動時に書き出す（前回の試行から 30 分間はスキップ）ほか、「今すぐ書き出す」で手動実行できる。内容が同じならファイルを書き換えない。ファイルパス・スマートプレイリストの場所の条件の値・再生回数・スキップ回数・最終再生日時・ファイルサイズは含めない。crateforge 以外のファイルがあるフォルダには書き出さない。同期方法に git を選ぶと、書き出し後にスナップショットのファイルだけをコミットし upstream があれば push する（GitHub の公開リポジトリには push しない。公開範囲を確認できなかったときもコミットだけして push しない）。プライベートリポジトリを clone したフォルダを指定すれば GitHub に保存できる（1 つのリポジトリには 1 台の PC から書き込む）。iTunes XML の自動エクスポートと library.db のバックアップは変更していない。 (#274)

### English

#### Spec changes
- **Tracks without an album tag are no longer lumped into one "Unknown Album"**: previously every track without an album tag ended up in a single library-wide "Unknown Album", which could hold thousands of tracks. Tracks with an artist now get an "Unknown Album" **per artist** (the same grouping as expanding that artist in the Artists view), and tracks without an artist either get one **per parent folder of the file** (with the folder name as the subtitle). The desktop album view (library, playlists, search, Inbox, recently played), the mobile / TV album lists and the downloaded-albums list all group the same way. API: `GET /api/albums` returns the unknown albums as per-artist / per-folder `album: ""` entries with an `albumKey` (and `folderPath` for folder entries), and `GET /api/tracks?albumKey=` returns just that entry's tracks. Older clients' `?album=&albumExact=true` still returns every track without an album. (#281)

#### Desktop
- **The convert-and-replace and import APIs refuse requests addressed to a non-loopback name**: `POST /api/convert-replace` (including the status endpoint) and `/api/import*` respond `403` when `Host` is not `localhost` / `127.0.0.1` / `[::1]`, or when an `Origin` that is not a loopback origin is present (a defence against a web page making the browser call this PC's API). Scripts or proxies that used a custom host name must call them as `localhost` or `127.0.0.1`. (#289)
- **DJ assist (mini window)**: a small always-on-top, frameless window that suggests what to play next based on the track playing in another DJ app. The current track comes from Traktor / Mixxx broadcasting (fake Icecast on `127.0.0.1:8010`, off by default) or is picked manually. It is matched to a library track (pick among candidates when ambiguous), and suggestions exclude tracks already played this session and show key, BPM difference and reasons. Also readable via `GET /api/now-playing`. (#280)
- **Files and folders can be imported through the API**: importing was only possible from the GUI. `POST /api/import/plan` (`{paths}`) returns a dry run (each file's tags, plus matches with already imported tracks, same-path files and suspected corruption) and `POST /api/import` imports. With `{paths}` it does not import files whose path is already registered, files suspected of corruption or files that match an already imported track (change this with `duplicates: "import"` / `importBroken: true`) and lists the files it left out in `planSkipped`. With `{items}` each file is given its own instruction: import, skip or replace. The organize-folder setting applies as it does to the GUI import. Because it reads paths on this PC it is loopback only: `403` from the LAN, whatever the token or role. The GUI import is unchanged. (#287)
- **Edit cells in place**: in the List view, `F2` or right-click "Edit title" edits the title where it is. `Enter` saves, `Esc` cancels, and moving focus away (clicking another row, for example) saves. `Tab` / `Shift+Tab` save and move to the artist, album, album artist, year, track number and BPM of the same row. Saving works as in Get Info (library and file tags). Switching to another app does not save: the edit stays open. The `Enter` that confirms an IME conversion does not save. (#276)
- **Copy titles**: `Ctrl+C` (`Cmd+C` on macOS) or right-click "Copy title" copies the titles of the selected tracks in display order, one per line (up to 1,000 tracks). (#276)
- **Keyboard control in the Albums view**: arrows / `Home` / `End` move between cards, `Enter` expands, `↓` in an expanded album enters its track list, `↑` `↓` (with `Shift` for a range) select, `Enter` plays and `Esc` returns to the card. While a menu is open the keys go to the menu. (#276)
- **Accelerator keys in the right-click menu**: each item of the track right-click menu can be picked with one key (shown at the right edge of the item). (#276)
- **Fixed a freeze when waking from sleep, among other cases**: fetching the playback state waited for the output device to reopen and blocked the UI. It now runs off the UI thread, and the next request is not sent until the previous one has finished. (#275)
- **Library text snapshot**: the library's contents (tracks, albums, playlists, analysis values, tags) can be written to a folder as search-friendly chunked JSON (`index.json` + `artists/<bb>/<artist>.json` + `playlists/<folder>/<name>.json`). It does not replace the library.db backup: it is a readable copy you can search, with history (it cannot be restored from). When enabled under Settings → Library it is written after each successful iTunes XML auto-export and when the app starts (skipped for 30 minutes after the last attempt), and "Write now" runs it manually. Files whose content has not changed are not rewritten. File paths, the values of smart playlist location conditions, play counts, skip counts, last played dates and file sizes are not included. It refuses to write into a folder that holds files not made by crateforge. With the git sync method the app commits only the snapshot files after writing and pushes when the branch has an upstream (it never pushes to a public GitHub repository; when the repository's visibility cannot be confirmed it commits and does not push), so pointing it at a clone of a private repository keeps it on GitHub (write to one repository from one PC). The iTunes XML auto-export and the library.db backup are unchanged. (#274)

## [v0.23.1] - 2026-11-23

### 日本語

#### モバイル（Android）
- **Android 版 APK を添付**: v0.23.0 ではテスト用のファイルの取得が Maven Central に拒否されて Android 版 APK のビルドが止まり、Release に添付されなかったため、この版で添付する（内容は v0.23.0 と同じ。デスクトップ版にも変更はない）。 (#270)

### English

#### Mobile (Android)
- **Android APK attached**: in v0.23.0 Maven Central refused the download of a file the tests need, so the Android APK build stopped and the APK was not attached to the Release; it is attached in this version (the contents are the same as v0.23.0, and the desktop app is unchanged). (#270)

## [v0.23.0] - 2026-11-22

### 日本語

#### デスクトップ
- **API を連続で叩かれると画面が固まる問題を修正**: 外部のスクリプトが API で曲の編集・アートワークの差し替え・全曲の取得を数百件続けて送ると、1 件ごとに画面がプレイリスト・曲一覧・件数・すべてのジャケットを取り直し、操作できなくなっていた。続けて届いた変更通知はおよそ 0.5 秒に 1 回にまとめて反映する（単発の書き込みはこれまでどおりすぐ反映する）。プレイリスト一覧が変わっていなければ差し替えず、スマートプレイリストの件数を二重に数え直さない。API の書き込みや全曲の取得は画面の処理と同じスレッドを占有しないようにし、プレイリスト・アルバム・アーティスト一覧などの読み出しも画面の処理を止めずに行う。 (#266)
- **API の書き込みがまれに `database is locked`（500）で失敗する問題を修正**: ライブラリを開くとき、ほかの書き込みが終わるのを待つ設定より先にデータベースの設定を変えていたため、書き込みが続いている間は待たずに失敗することがあった。先に待つ設定を入れるようにした。 (#266)
- **仕様変更: ツールバー右側を整理**: アイコン 15 個の横並びをやめ、左から「取り込み ▾」（ファイル / フォルダ / CD / サーバーから取り寄せ / iTunes から移行）・⋯（USB に書き出し… / iTunes XML に書き出し / 自動エクスポートの状態 / リンク切れを再チェック）・右ペインの切替にした。整理先フォルダと自動エクスポートの切替はツールバーから外し、設定 › ライブラリ だけにした（未設定・オフなどの状態はメニューの状態行に出て、クリックで設定を開く）。download / upload のアイコンを別の操作に使い回さない。狭い幅での畳み方も段階を見直した。 (#254)
- **仕様変更: Rules・設定・ショートカット一覧の入口をサイドバーへ**: プレイリスト見出しの 3 つのボタンを ＋ メニュー 1 つにまとめ（新規プレイリスト / 新規スマートプレイリスト / 新規フォルダ /「Rules でスマートプレイリストを定義…」）、空き領域の右クリックでも同じメニューを出す。サイドバー下端に「設定」と `?`（ショートカット一覧）を置いた。`Ctrl + ,`（macOS は `Cmd + ,`）で設定を開ける。 (#254)
- **仕様変更: 設定のセクションを再編**: 一般 / 再生 / ライブラリ / フォント / 変換 / USB 書き出し / モバイル・API / アップデート / 情報 に分けた。ReplayGain と出力デバイスは「再生」、整理先・自動エクスポート・バックアップなどは「ライブラリ」へ。プレイヤーバーの RG ボタンはなくした（ReplayGain は 設定 › 再生 で切り替える）。 (#254)
- ライブラリが空のときの案内を「iTunes から移行」中心にした。 (#254)
- 設定画面の説明文を ⓘ に移し、見出しを一覧しやすくした。行の下には、置き換え・ダウンロード・再起動などの注意だけを残す。 (#247)
- **仕様変更: ライブラリの自動保存（iTunes XML 自動エクスポート）のタイミングを変更**: 変更のたびに 3 秒後に書き出すのをやめ、未書き出しの変更があるときだけ「操作（変更・キー / マウス）が 1 分止まったとき」「ほかのアプリに切り替えたとき（ウィンドウのフォーカスが外れた・最小化）」「作業が続いても最初の変更から 10 分たったとき」「アプリ終了時」に書き出すようにした。失敗したときは 1 分のアイドル後に再試行する。
- **スマートプレイリストに相対日付の条件を追加**: 追加日・更新日・最終再生で「が過去…以内」「が過去…以内でない」を使えるようにした。期間は N 日 / 週 / か月で指定し、か月は暦の月で数える。日付が無い曲は「以内でない」に一致する。日付の項目に切り替えたときの初期の演算子は「が過去…以内」（30 日）になった。 (#267)
- iTunes XML の取り込みとスマートプレイリストの復元で、iTunes の相対日付の条件を変換して読み込むようにした（これまでは警告付きで除外していた）。 (#267)
- アプリに戻ったときにサイドバーの件数を数え直すようにした。 (#267)
- **iTunes XML の取り込みを堅牢にした**: エスケープされていない `&` を含んでいても取り込み全体を失敗させず、文字として読む。未知の実体参照は、値全体を空にせずその参照の部分だけを落とす。 (#269)
- Traktor の `collection.nml` の属性値を XML の規則どおりに読むようにした（属性値の中のタブ・改行は空白として扱う）。 (#269)
- 依存ライブラリをセキュリティ修正を含む版に更新した（rusqlite 0.43 / quick-xml 0.41 / zip 9 ほか）。 (#269)

#### API
- **`?notify=false` と `POST /api/library/notify` を追加**: 書き込み系のリクエストに `?notify=false` を付けると、そのリクエストでは起動中のアプリの画面に変更を知らせず、変更があったことだけを覚えておく。最後に `POST /api/library/notify` を送ると、覚えておいた分をまとめて 1 回反映する（応答 `{ notified, artworkChanged }`）。付けないときはこれまでどおりすぐ反映する（続けて届いた分は 0.5 秒あたり 1 回程度にまとめる）。 (#266)
- **`PATCH /api/tracks/batch` を追加**: 曲ごとに違う編集を 1 回のリクエストでまとめて適用する。ボディは `[{ trackId, edit, expect? }, ...]`（`edit` / `expect` は `PATCH /api/tracks/{trackId}` と同じ形）。入力に誤りが 1 件でもあれば何も書かずに `400`。応答の `results` に曲ごとの `status`（`200` / `404` / `409` / `500`）・`fileWriteFailed`・`relocateFailed`・`error` を送った順で返し、1 曲が失敗しても残りは続ける。画面への反映は最後に 1 回だけ。ループバック専用。 (#266)
- **`smartCriteria` の演算子に `inLast` / `notInLast` を追加**: 値は `"30d"` / `"2w"` / `"3m"` のように数と単位（`d` / `w` / `m`）で指定する。 (#267)

### English

#### Desktop
- **Fixed the app freezing when the API is called in rapid succession**: when an external script sent hundreds of API requests in a row (editing tracks, replacing artwork, fetching the whole library), the app reloaded its playlists, track list, counts and every cover image after each one and became unresponsive. Change notifications that arrive back to back are now applied about once every 0.5 seconds (a single write is still reflected immediately). The playlist list is not replaced when it has not changed, so smart playlist counts are no longer recounted twice. API writes and whole-library fetches no longer hog the threads the UI relies on, and listing playlists, albums, artists and the like no longer blocks the UI. (#266)
- **Fixed API writes occasionally failing with `database is locked` (500)**: when opening the library, a database setting was changed before the "wait for other writers" timeout was set, so it could fail immediately while other writes were in progress. The timeout is now set first. (#266)
- **Behavior change: the right side of the toolbar is reorganised**: instead of 15 icons in a row it now holds, from left to right, "取り込み ▾" (Import: files / folders / CD / fetch from server / migrate from iTunes), ⋯ ("USB に書き出し…" (Export to USB) / export iTunes XML / auto-export status / re-check missing files) and the right-pane toggle. The organize-folder button and the auto-export toggle are gone from the toolbar and live only in Settings › Library; their state (not set, off, …) is shown as a status row in the menus that opens Settings when clicked. The download / upload icons are no longer reused for different actions. The narrow-window collapse stages were revised as well. (#254)
- **Behavior change: Rules, Settings and the shortcut list are opened from the sidebar**: the three buttons on the playlist header are now one ＋ menu (new playlist / new smart playlist / new folder / "Rules でスマートプレイリストを定義…" (define smart playlists with Rules)), and right-clicking the empty area shows the same menu. The bottom of the sidebar now has "設定" (Settings) and `?` (shortcut list). `Ctrl + ,` (`Cmd + ,` on macOS) opens Settings. (#254)
- **Behavior change: Settings sections are reorganised**: General / Playback / Library / Fonts / Conversion / USB export / Mobile & API / Updates / About. ReplayGain and the output device moved to Playback; the organize folder, auto-export and backups moved to Library. The RG button in the player bar was removed (toggle ReplayGain in Settings › Playback). (#254)
- The empty-library screen now leads with "iTunes から移行" (migrate from iTunes). (#254)
- Settings descriptions moved into an ⓘ next to each label so the list is easier to scan; only short warnings (replaces the library, downloads, restarts, …) stay visible under a row. (#247)
- **Behavior change: new timing for the library auto-save (iTunes XML auto-export)**: instead of exporting 3 seconds after every change, it now exports only when there are unexported changes, and only when there has been no change or key / mouse input for 1 minute, when you switch to another app (the window loses focus or is minimised), at most 10 minutes after the first change even if you keep working, and on exit. A failed export is retried after the next 1-minute idle period.
- **Added relative-date conditions to smart playlists**: Date Added, Date Modified and Last Played now support "が過去…以内" (is in the last…) and "が過去…以内でない" (is not in the last…). The period is given in days, weeks or months; months are calendar months. Tracks with no date match "is not in the last…". When you switch a condition to a date field, the default operator is now "is in the last…" (30 days). (#267)
- iTunes XML import and smart playlist restore now convert iTunes relative-date conditions instead of dropping them with a warning. (#267)
- Sidebar counts are recounted when you return to the app. (#267)
- **More robust iTunes XML import**: an unescaped `&` no longer fails the whole import and is read as a literal character. An unknown entity reference now drops only that reference instead of emptying the whole value. (#269)
- Traktor `collection.nml` attribute values are now read according to the XML rules (tabs and newlines inside an attribute value are treated as spaces). (#269)
- Updated dependencies to versions that include security fixes (rusqlite 0.43 / quick-xml 0.41 / zip 9 and others). (#269)

#### API
- **Added `?notify=false` and `POST /api/library/notify`**: add `?notify=false` to a write request to skip notifying the running app's UI for that request; the app only remembers that something changed. Send `POST /api/library/notify` at the end to apply everything remembered in a single refresh (response `{ notified, artworkChanged }`). Without the option, changes are reflected immediately as before (back-to-back changes are coalesced to about once every 0.5 seconds). (#266)
- **Added `PATCH /api/tracks/batch`**: apply a different edit to each track in one request. The body is `[{ trackId, edit, expect? }, ...]` (`edit` / `expect` take the same shape as `PATCH /api/tracks/{trackId}`). If any item has invalid input, nothing is written and `400` is returned. `results` reports each track's `status` (`200` / `404` / `409` / `500`), `fileWriteFailed`, `relocateFailed` and `error` in request order; a failure on one track does not stop the rest. The UI is refreshed once at the end. Loopback only. (#266)
- **Added the `inLast` / `notInLast` operators to `smartCriteria`**: the value is a number and a unit (`d` / `w` / `m`), such as `"30d"`, `"2w"` or `"3m"`. (#267)

## [v0.22.0] - 2026-11-17

### 日本語

#### デスクトップ
- **スクロールバーの長さが変わり、一番下までスクロールできない問題を修正（仕様変更）**: 曲の一覧（ライブラリ・プレイリスト・スマートプレイリスト・検索結果）、カード表示、アルバム表示、アーティスト表示は、これまで 500 件ずつ読み込み、末尾に近づくと追加で読み込んでいた。そのため、スクロールバーを下まで引くたびに一覧が伸びてつまみが上へ戻り、数万曲のライブラリでは一番下へ行けなかった。「末尾で追加読み込み」の仕様をやめ、最初から全件ぶんの長さでスクロールできるようにした。スクロールバーのつまみの大きさは読み込みで変わらず、一番下まで引くと最後の曲（カード）に着く。データは見えている範囲だけを読み込み（全件はメモリに載せない）、まだ読み込んでいない位置は同じ高さの空の行（カード）で表示する。スクロールバーを引いているあいだは、通過した位置を読み込まない。ライブラリを編集しても、スクロール位置と展開したカードはそのまま残る（これまでアーティスト表示は展開が閉じていた）。ツールバーの曲数は、読み込み済みの行数ではなく一覧の全曲数を表示する（検索結果も最初から全件数）。 (#260)
- **全選択・範囲選択・再生は、読み込んでいない曲も含めて一覧の全曲が対象**: `Ctrl + A`、`Shift` + クリックの範囲選択、ダブルクリック / `Enter` での再生（キューに入る曲）は、これまで読み込み済みの行だけが対象だった（500 曲までしか選択・キュー追加されないことがあった）。一覧の全曲を対象にした。右クリックの操作・行のドラッグ・削除も、選択した曲が画面から離れていても同じように効く。キューに追加・次に再生・レーティングは、何曲選んでいても 1 回の処理で行う（レーティングは全曲まとめて変わり、失敗したときはどの曲も変わらない）。削除の確認ダイアログは、対象の曲を読み込まずに件数と先頭の 5 曲を表示する。 (#260)
- **仕様変更: 「情報を見る / 編集」と Crate への追加は一度に 1,000 曲まで**: 全選択が一覧の全曲になったため、曲の情報を読み込む操作（右クリックの「情報を見る / 編集」「Crate に追加」、`Ctrl + I`、`Ctrl + Shift + C`）は 1,000 曲までにした。超えているときは何もせず、トーストで知らせる。 (#260)
- **仕様変更: 選択は、並び順を変えてもライブラリを編集しても残る**: これまでは一覧を読み込み直すたび（レーティングを付けた、タグを編集した、並び順を変えた、など）に選択がすべて解除されていた。選択は、見ている一覧（検索・プレイリストなど）を変えたときだけ解除する。編集の結果、一覧から消えた曲だけが選択から外れる（別の表示から曲の一覧に戻ったときにも確かめる）。 (#260)
- **仕様変更: 曲の一覧で `PageUp` / `PageDown` / `Home` / `End` が選択を動かす**: これまで曲の一覧ではこれらのキーは何もしなかった。選択を 1 画面ぶん上下、または一覧の先頭・末尾へ動かす。`Shift` を押しながらだと範囲選択になる（`↑` / `↓` と同じ）。効く条件は `↑` / `↓` と同じ。検索ボックスなどの入力欄・セレクト・ダイアログでは、`↑` / `↓` を含めどのキーも一覧を動かさない（これまでセレクトにフォーカスがあっても `↑` / `↓` で一覧の選択が動いていた）。 (#260)
- **プレイリストの手動並べ替えをまとめて書き込む**: 行のドラッグ・`Alt` + `↑` / `↓` は、これまでどおり画面の並びをすぐ入れ替える。連続して動かしたときは、最後の操作から 0.3 秒後に 1 回で書き込む（これまでは 1 回動かすごとに全曲順を読み書きしていた。アプリを閉じるときは待たずに書き込む）。書き込みが終わるまで、スクロールしても一覧は動かしたあとの並びのまま表示する。並べ替えの途中で、別の場所からそのプレイリストの曲が足された・外されたときは、上書きせずにエラーを出して読み込み直す（確認と書き込みを 1 回の処理で行う）。 (#260)
- **一覧の一部を読み込めなかったとき、再試行できる**: ページの読み込みに失敗したら自動で 2 回まで取り直し、それでも読み込めなければ一覧の下端に「一覧の一部を取得できませんでした。クリックして再試行」を表示する。空の行のまま止まらない。 (#260)
- **深い位置のスクロールとスマートプレイリストを速くした**: 曲の一覧は、並べ替えた曲の順番（スマートプレイリストは評価結果）を、曲やプレイリストに変更があるまで覚えておき、各ページはそこから切り出す（再生位置の保存など、一覧に関係しない書き込みでは捨てない）。37,082 曲のライブラリで一番下付近の 1 ページを読むのに約 160〜200 ms かかっていたのが、一覧を開いた最初の 1 回は約 60〜70 ms、その後は約 1 ms になる。スマートプレイリストも、件数とページを読むたびにライブラリ全体を評価し直さない。同じ曲名の曲が並んだときなどに、ページの境目で曲が重複・欠落することがないよう、並びは必ず一意に決める。 (#260)
- **アルバム・アーティストのカード下のラベルの行の高さを固定した**: カードグリッドの行の高さが文字やフォントで変わらないようにした（スクロール範囲が読み込みで伸び縮みしない）。既定のフォントでは見た目はほぼ変わらない。 (#260)
- **仕様変更: プレイリスト・検索結果のアルバム表示は、その範囲の曲だけでアルバムをまとめる**: アルバムの一覧をライブラリ全体と同じ仕組み（SQLite 側の集約）で作るようにした。これまでは読み込み済みの曲だけを画面側でまとめていたため、スクロールして曲が追加で読み込まれるたびにアルバムの並びと曲数が変わっていた。カードの曲数・カバー・合計時間と、展開した曲一覧は、プレイリスト（検索結果）に入っている曲だけで数える。プレイリストに同じ曲が複数回入っていても 1 曲として数える。 (#260)
- **zip をドロップして直接取り込めるようにした**: 音楽の入った zip をウィンドウにドラッグ＆ドロップすると、手で展開しなくても中の曲を取り込む（ファイル・フォルダと混ぜてもよい）。整理先フォルダが未設定なら zip と同じ場所の `<zip の名前>` フォルダ（既にあれば `(2)`, `(3)` …）に展開してその場で取り込み、設定済みならキャッシュ内の一時フォルダに展開して整理先へコピーし、一時フォルダは取り込み後（キャンセル時も）に消す。元の zip はそのまま残す。展開するのは対応形式の音楽ファイルだけで、`__MACOSX` や `.` 始まりのファイルは除く。Windows で作られた日本語ファイル名（Shift_JIS）の zip も読める。パスワード付き・壊れた zip、展開後 8 GB を超える zip、zip の外へ書き出そうとする不正なパスを含む zip はエラーを表示して取り込まない。「ファイルを追加」ダイアログでは従来どおり zip は選べない。 (#263)
- **zip 内のジャケット画像を取り込んだ曲に埋め込むようにした**: ドロップした zip に画像（jpg / png）があれば、曲と同じフォルダ（無ければ親フォルダ）の画像から `cover` > `folder` > `front` > `album` > `artwork` の順にファイル名で選び（当てはまらなくても 1 枚だけならそれ）、最大辺 1400px に縮小して埋め込む。決めきれないときは何もしない。既にアートワークがある曲は変更せず、今回取り込んだ / 置き換えた曲だけが対象。画像は zip の隣の展開先には書き出さない。埋め込んだ曲数は結果のトーストに「アートワーク N 曲」と出る。 (#263)
- **音量スライダーをドラッグで動かせるようにした**: 右下の音量バーはクリックにしか反応せず、つまみをドラッグしても動かなかった。ドラッグ中も音量とつまみが追従する。バーの上下に当たり判定を広げ、つかみやすくした。 (#264)
- **アルバム / アーティスト表示で、展開中の一覧に次の行が重なる問題を修正した**: アルバム（アーティスト）を展開したまま、ウィンドウの幅を変える・右のパネルを開閉する・カード下の補助行が出る（消える）ソートに切り替えるなどでカードの大きさが変わると、展開した一覧の途中から次の行のカードが重なって表示され、一覧の下の方が隠れていた。 (#265)

### English

#### Desktop
- **Fixed the scrollbar changing length and never reaching the bottom (spec change)**: the track list (library, playlists, smart playlists, search results), the Tracks card view, the Albums view and the Artists view used to load 500 items at a time and load more when you got near the end. Every time you dragged the scrollbar to the bottom the list grew and the thumb jumped back up, so in a library with tens of thousands of tracks you could not reach the bottom. The "load more at the end" behavior is gone: every list is scrollable over its full length from the start. The scrollbar thumb no longer changes size as data loads, and dragging it to the bottom lands on the last track (card). Only the visible range is loaded (the whole list is never held in memory), and positions that are not loaded yet show empty rows (cards) of the same height. While you drag the scrollbar, the positions you pass are not loaded. After you edit the library, the scroll position and the expanded card are kept (the Artists view used to collapse the expanded artist). The track count in the toolbar shows the total of the list, not the number of loaded rows (search results show the full count from the start). (#260)
- **Select all, range selection and playback cover every track in the list, including the ones that are not loaded**: `Ctrl + A`, `Shift` + click range selection and double-click / `Enter` playback (the tracks put in the queue) used to cover only the loaded rows (sometimes only the first 500 tracks were selected or queued). They now cover the whole list. Context-menu actions, dragging rows and delete also work the same when the selected tracks are scrolled far out of view. Add to queue, Play next and rating are done in a single step no matter how many tracks are selected (a rating applies to all tracks at once, and changes none of them if it fails). The delete confirmation shows the count and the first 5 tracks without loading the selected tracks. (#260)
- **Spec change: Get Info / Edit and adding to the Crate take up to 1,000 tracks at a time**: because Select all now covers the whole list, the actions that load the tracks themselves (Get Info / Edit and Add to Crate in the context menu, `Ctrl + I`, `Ctrl + Shift + C`) are limited to 1,000 tracks. Above that nothing happens and a toast tells you why. (#260)
- **Spec change: the selection is kept when you change the sort order or edit the library**: the selection used to be cleared every time the list was reloaded (after rating a track, editing a tag, changing the sort order, and so on). It is now cleared only when you switch to another list (a search, another playlist, etc.). Only tracks that dropped out of the list because of an edit are removed from the selection (this is also checked when you come back to the track list from another view). (#260)
- **Spec change: `PageUp` / `PageDown` / `Home` / `End` move the selection in the track list**: these keys used to do nothing in the track list. They move the selection by one screen, or to the first / last track of the list. Holding `Shift` extends the selection (like `↑` / `↓`). They work under the same conditions as `↑` / `↓`. In text inputs such as the search box, in selects and in dialogs, no key (including `↑` / `↓`) moves the list (previously `↑` / `↓` moved the list selection even while a select had focus). (#260)
- **Manual playlist reordering is written in one go**: dragging rows and `Alt` + `↑` / `↓` still move the rows on screen immediately. When you move several times in a row, the new order is written once, 0.3 seconds after the last move (it used to read and write the whole playlist order on every move; when you close the app it is written without waiting). Until the write finishes, the list keeps showing the moved order even if you scroll. If tracks were added to or removed from that playlist elsewhere while you were reordering, nothing is overwritten: an error is shown and the list is reloaded (the check and the write happen in one step). (#260)
- **You can retry when part of a list fails to load**: a page that fails to load is retried automatically up to twice; if it still fails, "一覧の一部を取得できませんでした。クリックして再試行" (part of the list could not be loaded — click to retry) is shown at the bottom of the list instead of leaving empty rows. (#260)
- **Faster scrolling deep into a list, and faster smart playlists**: the track list remembers the sorted order of the tracks (for a smart playlist, the evaluated result) until tracks or playlists change, and each page is cut from it (writes that do not affect lists, such as saving the playback position, do not discard it). In a library of 37,082 tracks, reading one page near the bottom used to take about 160–200 ms; it now takes about 60–70 ms the first time a list is opened and about 1 ms after that. Smart playlists are no longer re-evaluated against the whole library for the count and for every page. The order is always fully determined, so tracks can no longer be duplicated or skipped at a page boundary when several tracks share the same name. (#260)
- **Fixed line height for the labels under album and artist cards**: the height of a card-grid row no longer depends on the text or the font (the scroll range does not grow or shrink as data loads). With the default font it looks almost the same. (#260)
- **Spec change: the Albums view inside a playlist or search results builds albums only from the tracks in that scope**: the album list is now built the same way as for the whole library (aggregated in SQLite). It used to be grouped on screen from the tracks loaded so far, so the album order and track counts changed every time more tracks were loaded while scrolling. The track count, cover and total time on a card, and the expanded track list, count only the tracks that are in the playlist (or match the search). A track that appears more than once in a playlist counts once. (#260)
- **Drop a zip to import it directly**: drag and drop a zip of music onto the window and its tracks are imported without unzipping by hand (mixing zips with files and folders is fine). With no organize folder set, the zip is extracted into a `<zip name>` folder next to it (or `(2)`, `(3)`, … if that exists) and imported in place; with an organize folder set, it is extracted into a temporary folder in the cache, copied into the organize folder, and the temporary folder is removed after the import (or when it is cancelled). The original zip is kept. Only supported audio files are extracted; `__MACOSX` and files starting with `.` are skipped. Zips with Japanese (Shift_JIS) file names made on Windows are read correctly. Password-protected or corrupted zips, zips over 8 GB once extracted, and zips with paths that escape the extraction folder show an error and are not imported. The "ファイルを追加" (Add Files) dialog still does not accept zips. (#263)
- **Embed cover images from a dropped zip**: if the zip contains images (jpg / png), one is picked from the track's folder (or the nearest parent folder) by file name in the order `cover` > `folder` > `front` > `album` > `artwork` (or the only image there), shrunk to at most 1400px on the long edge and embedded. If no single image can be chosen, nothing is set. Tracks that already have artwork are left alone, and only tracks imported or replaced in this run are touched. Images are never written into the extraction folder next to the zip. The result toast shows how many tracks got artwork ("アートワーク N 曲"). (#263)
- **Made the volume slider draggable**: the volume bar at the bottom right only responded to clicks, and dragging the knob did nothing. The volume and the knob now follow the pointer while you drag. The hit area extends above and below the bar so it is easier to grab. (#264)
- **Fix the next row overlapping an expanded list in the Albums / Artists views**: with an album (or artist) expanded, anything that changed the card size (resizing the window, toggling the right panel, switching to a sort that adds or removes the line under the cards) made the next row of cards draw on top of the expanded list, hiding the rest of it. (#265)

## [v0.21.0] - 2026-11-15

### 日本語

#### デスクトップ
- **仕様変更: 時間表示の書式を全画面でそろえた**: 時間はどこでも「1 時間未満は `m:ss`、1 時間以上は `1:15:03`」の形式で表示する。合計時間（アルバム、Crate、次に再生）と、1 時間を超える曲の長さ（曲の一覧、アルバムの曲行、トリアージ、プレイヤーバーの再生位置・残り時間など）はこれまで `75:03` と表示していた。秒未満はどの画面でも切り捨てる（Get Info・取り込みやリップの重複確認・CD の合計は四捨五入だったため、画面によって 1 秒ずれることがあった）。長さが分からない曲は空欄（Get Info とトリアージは `—`）にし、重複確認の `--:--` はやめた。曲の一覧の「時間」列は既定の幅を少し広げた（列幅を自分で変えていた場合は保存済みの幅のままなので、`1:15:03` が切れるときは手で広げる）。 (#257)
- **仕様変更: 曲への操作が失敗したら必ずトーストで知らせる**: 再生、キューに追加、次に再生、レーティング、プレイリストへの追加・削除、ジャンルタグの追加・削除、解析、ファイルマネージャで表示が失敗したとき、曲の一覧・カード表示・アルバム・アーティストのどの表示でも理由つきのエラートーストを出す。これまではカード表示とアルバム表示の再生、各表示のレーティング・解析、右クリックの「キューに追加」「次に再生」の失敗は画面に何も出なかった。アルバムのカバーやアーティストから再生・キュー追加・右クリックしたときに曲の取得に失敗した場合も、何も起きないのではなくトーストで知らせる（アーティスト単位の操作で複数のアルバムが失敗しても 1 回にまとめる）。展開した一覧は「Loading…」のまま止まらず、失敗の表示をクリックして再試行できる。複数の曲に星を付けている途中で失敗したときは、先に変わった曲の星が一覧に反映される。右クリックメニューは失敗しても開いたままにならない（星を付けるのに失敗したときも閉じる）。 (#257)
- **カード表示とアルバム表示で「ジャンルタグを追加」が効かない問題を修正**: 曲のカード表示・アルバム表示の右クリックから「ジャンルタグを追加」でタグ名を入れても、何も追加されずにダイアログが閉じていた（曲の一覧表示では追加できていた）。右クリックした曲（アルバムのカバーからならアルバムの全曲）にタグが付くようにした。 (#257)
- **同期で退避した曲が再生キューに残る問題を修正**: 同期の「退避」でライブラリから消えた曲が、再生キューや再生中の曲に残ったままになっていた。ライブラリから曲を削除したときと同じく、退避した曲はキューから外し、再生中なら止める。途中の曲でエラーが起きても、それまでに退避した曲は同じように外す。ファイルは消えたのにライブラリから消せなかった曲は「ファイルなし」として表示する（再生できる曲のように残さない）。 (#257)
- **仕様変更: 右クリックのジャンルタグ追加・削除も音声ファイルに書き戻す**: 曲の右クリック「Genre tags」（と Get Info で複数曲のジャンルタグを足し引きしたとき）は、これまでライブラリ（DB）だけを更新し、ファイルのタグは古いままだった。Get Info での編集や API と同じく、ファイルのジャンルタグにも書き戻す（ほかのタグ項目は触らない。ファイルが見つからない曲はライブラリだけ更新する）。ファイルに書き込めなかった曲があれば、その曲数をトーストで知らせる。既にそのタグが付いている曲・もともと付いていない曲は、ライブラリもファイルも書き換えない。 (#257)
- **仕様変更: Get Info でレーティングだけを変えても更新日時を進めない**: Get Info でレーティングを変えると曲の更新日時（`dateModified`）が進んでいたが、星をクリックして変えたときは進まず、経路で食い違っていた。レーティングは iTunes XML の取り込みで上書きされない項目で、更新日時は XML とどちらが新しいかの判定に使うため、レーティングだけの変更では進めないように統一した（ほかの項目も一緒に変えたときは進む）。 (#257)
- **仕様変更: 検索の `genre:` はジャンルタグの完全一致**: `genre:house` はこれまでジャンル文字列への部分一致で、`DeepHouse` や `TechHouse` の曲も拾っていた。ジャンルは空白区切りのタグなので、`House` タグを持つ曲だけに一致するようにした（大文字小文字・全角半角は無視）。`genre:"house techno"` のように空白で並べると、すべてのタグを持つ曲に一致する。`/` は区切らない（`Electronic/Dance` は 1 タグ）。ジャンル名の一部で探したいときは、`genre:` を付けずに `house` と入力する（従来どおり部分一致）。スマートプレイリストとプレイリストルールの条件は変わらない。 (#257)
- **仕様変更: スマートプレイリストの「評価」を検索の `rating:` と同じ数え方に統一**: 星の条件の意味がスマートプレイリストと検索で食い違っていた。検索の区間方式にそろえ、スマートプレイリストの「評価 が 3」は 3 星と 3.5 星（rating 60〜79）に、「評価 が 0」は 0〜0.5 星（0〜19）に一致する（これまでは 3 星・0 星だけ）。「が 3.5」は 3.5 星だけ。大小比較（以上・より大きい など）は半星刻みの評価ではこれまでと同じ結果になる。10 の倍数でない評価（API などで入れた 65 など）は最寄りの半星に丸めず、そのままの値で比べる。3 星だけを選びたいときは「3 以上」と「3.5 より小さい」を組み合わせる。評価の無い曲の扱いは変わらない。 (#257)
- **仕様変更: プレイリストルール（YAML）の rating は 0〜100 の値どおりに判定**: `equals: 60` / `in: [60, 100]` はちょうどその値の曲だけに一致し、`gt: 65` のような 10 の倍数でない境界もそのまま効く（「10 の倍数ではありません」の警告はなくなった）。適用済みのルールは、次に適用し直したときに新しい形で保存される（適用し直すまでは、保存済みの「評価 が 3」が上の新しい数え方で評価される）。 (#257)
- **アルバムアーティストで並べるとコンピレーションが先頭に来る問題を修正**: 曲一覧を文字列の列（アルバムアーティストなど）で並べると、値が空文字や空白だけの曲（API で消したアルバムアーティストなど）が先頭に来ていた。空欄・空白のみの値は、昇順・降順とも末尾に並ぶようにした（アルバム表示と同じ扱い）。スマートプレイリストを列ヘッダで並べ替えたときも同じ。 (#256)

#### モバイル（Android）
この版の Release に添付する Android 版 APK に含まれる。iOS 版には今後のビルドで届く。

- **仕様変更: 評価・タグの保存失敗をどこから操作してもトーストで知らせる**: プレイヤー画面の星は失敗しても星が元に戻るだけで、プレイヤー画面のタグ操作は画面内の短い一言だけだった。長押しメニューと同じ文言・理由つきのトーストに揃えた（デスクトップがタグに未対応のときも同じ）。未対応のデスクトップで「あとで聴く」を付けたときは、プレイヤー画面からでも端末に保留する（次の同期で送り直し、そのときも未対応なら破棄される）。未接続のとき「あとで聴く」は、タグメニューから選んでも保留一覧に「あとで」として記録する（同期される内容は同じ）。 (#257)
- **評価・タグが別の曲に付く問題を修正**: 曲メニューと再生画面の評価（★）・タグ・「あとで聴く」が、曲の `trackId` ではなくデスクトップの内部の行 id を送っていたため、別の曲に書き込まれることがあった（オフライン中にためた編集も同じ）。`trackId` を送るようにした。デスクトップを更新すると、更新前のモバイルからの操作も正しい曲に付く。 (#258)

#### TV
TV 向けの配信はこのリリースに含まれない。以下の変更は、次回の TV 向け配信で TV 端末に届く。

- **仕様変更: アルバム / アーティストの並び順をモバイルと同じにした**: アルバム一覧はこれまで「アルバムアーティスト → アルバム名」順、アーティスト一覧はデスクトップが返した順のままだった。どちらもモバイルと同じ名前順（数字は数として比べ、大文字小文字を区別しない。「Vol. 2」は「Vol. 10」より前）にし、「不明なアルバム」「不明なアーティスト」は末尾に置く。 (#257)
- **仕様変更: デスクトップに一時的に届かなくなっても接続画面に戻さない**: これまでは通信に失敗すると（起動時にデスクトップが落ちているときも）すぐペアリング画面へ戻っていた。モバイルと同じ接続監視を使い、接続中はおよそ 25 秒ごとに疎通を確認し、届かない間は画面をそのままにして上部の帯で知らせ（表示できる一覧が無いときは「デスクトップへの接続を待っています…」と出す）、およそ 15 秒ごとに再接続を試して自動で復帰する。帯の「接続し直す」からペアリング画面を開ける。トークンが無効になったときはこれまでどおりペアリング画面へ戻る。 (#257)

#### API
- **仕様変更: `GET /api/tracks` の `genre` と `q` の `genre:` はジャンルタグの完全一致**: 部分一致ではなく、そのタグを持つ曲だけを返す（`genre=House` は `DeepHouse` だけの曲を返さない）。値に空白を含めると全タグ必須。大文字小文字・全角半角は無視する。空（または空白のみ）の `genre=` は「指定なし」として扱い、絞り込まない（これまでは、ジャンルが入っている曲だけを返していた）。`GET /api/genres` が返すタグと同じ単位になる。 (#257)
- **仕様変更: `POST /api/tracks/genre-tags/{add,remove}` の `updated` は実際に変わった曲数**: これまでは、既にそのタグが付いている曲・もともと付いていない曲・存在しない `trackId` も `updated` に数え、そのたびに DB の更新日時とファイルのタグを書き直していた（タグの無い曲から外すと、ファイルのジャンルを空で上書きしていた）。ジャンルが変わる曲だけを更新して数える。 (#257)
- **仕様変更: `POST /api/remote/prev`（リモコンの「前の曲」）もデスクトップと同じ 3 秒ルール**: これまでリモート操作の「前の曲」は常にキューの前の曲へ戻っていた。デスクトップの ⏮ と同じく、今の曲を 3 秒を超えて再生しているときは前の曲へ戻らず、その曲を頭から再生し直す（3 秒以内なら前の曲へ）。デスクトップが試聴（Preview）中のときは、⏮ と同じく試聴のまま再生する。モバイル / TV のリモコンと Web プレイヤーからの操作が対象。 (#257)
- **仕様変更: `PATCH /api/tracks*` の `rating` は 0〜100 のみ（範囲外は `400`）**: これまでは範囲外の値（`250` や `-1`）もそのまま保存されていた。`400`（`rating must be between 0 and 100: <値>`）を返し、そのリクエストでは何も更新しない。`POST /api/tracks/{trackId}/rating` はこれまでどおり範囲外を 0〜100 に丸める。 (#257)
- **仕様変更: `PATCH /api/tracks*` で `rating` だけを変えても `dateModified` を進めない**: デスクトップの星クリック・`POST /api/tracks/{trackId}/rating` と同じ規則にした。 (#257)
- **仕様変更: `PATCH /api/tracks/{trackId}`・`PATCH /api/tracks` の不正な `keyCamelotUser` は `400`**: Camelot として解釈できない値を送ると、これまでは `500` が返っていた。入力の誤りなので `400`（`invalid Camelot key: <値>`）を返す。そのリクエストでは何も更新されない（一括で `trackIds` が空でも `400`、曲が存在しない場合も `404` より先に `400`）。Key の上書きとほかの項目の更新は 1 つのトランザクションで確定する。 (#257)
- **仕様変更: `POST /api/playlists/{playlistId}/tracks` は負の `trackId` を追加しない**: ライブラリ外の一時再生曲（負の `trackId`）を送ると、これまでは曲一覧に出ない行としてプレイリストに入り、`trackCount` とレスポンスの `added` だけが増えていた。デスクトップと同じく追加せず、`added` は実際に追加した件数を返す。 (#257)
- **仕様変更: 曲 JSON の `id` を `trackId` の別名にした**: API・デスクトップ内部とも、曲 JSON の `id` には以前は内部の行 id（`tracks.id`）を出していたが、`trackId` と同じ値を出すようにした（`id` は非推奨の別名として残す）。API の曲の指定はすべて `trackId` なのに、両者は同じ数値の範囲にあるため、`id` を trackId と取り違えたクライアントが 200 のまま無関係な曲を上書きする事故が起きていた。`id` を送っていた既存のクライアントも、この版からは正しい曲を指す。新しく書くクライアントは `trackId` を使うこと。 (#258)
- **書き込みの取り違え防止（任意）**: `PATCH /api/tracks/{trackId}` がヘッダー `If-Match: <persistentId>` とボディの `expect: { persistentId?, name?, artist?, album? }` を受け付ける。対象曲と食い違うと何も書かずに `409` を返し、実際に指していた曲（`trackId` / `persistentId` / `name` / `artist` / `album`）を本文の `track` で返す。`PUT` / `DELETE /api/tracks/{trackId}/artwork` も `If-Match` を受け付ける。 (#258)
- **一括更新を persistentId で指定できるように**: `PATCH /api/tracks` が `trackIds` の代わりに `persistentIds` を受け付ける（どちらか一方だけ。両方・どちらも無しは `400`）。見つからない persistentId は `notFound` に文字列で返す。 (#258)

### English

#### Desktop
- **Behavior change: time formats are now consistent across screens**: times are shown everywhere as `m:ss` under an hour and `1:15:03` from one hour up. Totals (albums, the Crate, Up Next) and the length of tracks longer than an hour (track list, album track rows, Triage, the player bar's position and remaining time, and so on) used to read `75:03`. Fractions of a second are always rounded down (Get Info, the duplicate check for imports and rips, and the CD total used to round to nearest, so the same track could differ by a second between screens). Tracks with unknown length show an empty cell (`—` in Get Info and Triage); the duplicate check no longer shows `--:--`. The default width of the track list's time column is slightly wider (if you had resized that column, your saved width is kept, so widen it by hand if `1:15:03` gets cut off). (#257)
- **Behavior change: failed track actions always show a toast**: when play, add to queue, play next, rating, adding to or removing from a playlist, adding or removing a genre tag, analysis, or showing in the file manager fails, an error toast with the reason is shown in every view (track list, card view, albums, artists). Until now nothing appeared on screen when playing from the card or album views failed, when a rating or analysis failed in any view, or when the right-click "キューに追加" (add to queue) / "次に再生" (play next) failed. When playing, queueing or right-clicking from an album cover or an artist and the tracks cannot be loaded, a toast is shown instead of nothing happening (one toast even when several albums of an artist fail). The expanded list no longer stays on "Loading…"; it shows the failure and retries when clicked. If setting stars on several tracks fails partway, the list now shows the stars of the tracks that did change. The right-click menu no longer stays open after a failure (it also closes when setting stars fails). (#257)
- **Fixed "ジャンルタグを追加" (add genre tag) doing nothing in the card and album views**: entering a tag from the right-click menu in the track card view or the album view closed the dialog without adding anything (it worked in the track list). The tag is now added to the right-clicked track (or to every track of the album when opened from an album cover). (#257)
- **Fixed tracks evicted by sync staying in the play queue**: tracks removed from the library by sync eviction used to remain in the play queue or keep playing. As with deleting tracks from the library, evicted tracks are now removed from the queue and playback stops if one of them is playing. If an error occurs partway through, the tracks evicted up to that point are still removed. A track whose file was deleted but which could not be removed from the library is now shown as missing its file instead of looking playable. (#257)
- **Behavior change: adding/removing genre tags from the right-click menu now writes back to the audio file**: the track context menu's "Genre tags" (and adding/removing genre tags for multiple tracks in Get Info) used to update only the library (DB), leaving the file's tags stale. Like editing in Get Info or through the API, the genre is now written back to the file's tags as well (other tag fields are left alone; tracks whose file cannot be found are updated in the library only). If some files could not be written, a toast tells you how many. Tracks that already have the tag (or never had it) are left untouched in both the library and the file. (#257)
- **Behavior change: changing only the rating in Get Info no longer advances the modified date**: changing the rating in Get Info used to advance the track's modified date (`dateModified`), while clicking the stars did not. The rating is not overwritten by iTunes XML imports, and the modified date decides whether the XML or the library is newer, so a rating-only change no longer advances it on any path (it still advances when other fields change too). (#257)
- **Behavior change: `genre:` in search is an exact match on a genre tag**: `genre:house` used to be a partial match on the genre string, so it also returned tracks tagged `DeepHouse` or `TechHouse`. Since genres are space-separated tags, it now matches only tracks that have the `House` tag (case and full-/half-width differences are ignored). Several tags separated by spaces, as in `genre:"house techno"`, match tracks that have all of them. `/` does not split (`Electronic/Dance` is one tag). To search by part of a genre name, type `house` without `genre:` (a partial match, as before). Smart playlist and playlist-rule conditions are unchanged. (#257)
- **Behavior change: smart playlist "rating" conditions now count stars the same way as `rating:` in search**: star conditions meant different things in smart playlists and in search. They now follow the search syntax's intervals: in a smart playlist "rating is 3" matches 3 and 3.5 stars (rating 60–79) and "rating is 0" matches 0 to 0.5 stars (0–19) — previously only exactly 3 / 0 stars. "is 3.5" matches only 3.5 stars. Comparisons (at least, greater than, …) give the same results as before for ratings in half-star steps. Ratings that are not multiples of 10 (such as 65 set through the API) are no longer rounded to the nearest half star; they are compared as they are. To select exactly 3 stars, combine "is at least 3" with "is less than 3.5". Tracks without a rating are handled as before. (#257)
- **Behavior change: `rating` in playlist rules (YAML) is evaluated exactly on the 0–100 scale**: `equals: 60` / `in: [60, 100]` match only tracks with exactly that value, and boundaries that are not multiples of 10, such as `gt: 65`, work as written (the "not a multiple of 10" warning is gone). Rules that are already applied are saved in the new form the next time you apply them (until then, a saved "rating is 3" is evaluated with the new counting above). (#257)
- **Fixed compilations sorting first when sorting by album artist**: when the track list was sorted by a text column (album artist and others), tracks whose value was an empty or whitespace-only string (such as an album artist cleared through the API) came first. Empty and whitespace-only values now sort last in both ascending and descending order (the same as the album view). This also applies when sorting a smart playlist by a column header. (#256)

#### Mobile (Android)
Included in the Android APK attached to this Release; the iOS app gets these changes in a later build.

- **Behavior change: a toast reports failed rating / tag changes wherever you make them**: on the player screen a failed rating only reverted the stars, and tag actions showed just a short in-screen note. They now show the same toast, with the reason, as the long-press menu (also when the desktop does not support tags). Adding "あとで聴く" (listen later) against a desktop without tag support is now kept on the device as pending from the player screen too (it is sent again at the next sync and discarded if the desktop still does not support tags). While offline, "listen later" is recorded in the pending list as "あとで" even when chosen from the tag menu (what gets synced is unchanged). (#257)
- **Fixed ratings and tags landing on a different track**: ratings (stars), tags and "あとで聴く" (listen later) from the track menu and the player screen sent the desktop's internal row id instead of the track's `trackId`, so they could be written to a different track (edits queued while offline too). They now send `trackId`. Once the desktop is updated, actions from not-yet-updated mobile builds also land on the right track. (#258)

#### TV
TV distribution is not part of this release; the changes below reach TV devices with the next TV distribution.

- **Behavior change: albums and artists are ordered the same way as on mobile**: the album list used to be ordered by album artist and then album name, and the artist list was shown in whatever order the desktop returned. Both now use the same name order as mobile (numbers compare as numbers and case is ignored, so "Vol. 2" comes before "Vol. 10"), with "不明なアルバム" (unknown album) and "不明なアーティスト" (unknown artist) at the end. (#257)
- **Behavior change: a temporarily unreachable desktop no longer sends you back to the connect screen**: any failed request (including starting the TV while the desktop was off) used to return you to the pairing screen at once. The TV now uses the same connection monitor as mobile: while connected it checks the desktop about every 25 seconds; while it is unreachable the current screen stays, a bar at the top tells you (a list with nothing to show says "デスクトップへの接続を待っています…", waiting for the desktop), and it retries about every 15 seconds and recovers on its own. "接続し直す" (reconnect) on the bar opens the pairing screen. An invalid token still returns you to the pairing screen as before. (#257)

#### API
- **Behavior change: `genre` in `GET /api/tracks` and `genre:` in `q` are exact matches on a genre tag**: instead of a partial match, only tracks that have that tag are returned (`genre=House` no longer returns tracks tagged only `DeepHouse`). A value containing spaces requires all of the tags. Case and full-/half-width differences are ignored. An empty (or whitespace-only) `genre=` is treated as not specified and does not filter (it used to return only the tracks that have a genre). This is the same unit as the tags returned by `GET /api/genres`. (#257)
- **Behavior change: `updated` in `POST /api/tracks/genre-tags/{add,remove}` is the number of tracks that actually changed**: tracks that already had the tag, tracks that never had it, and nonexistent `trackId`s used to be counted in `updated`, and each of them had its modified date and file tags rewritten (removing a tag from a track without a genre overwrote the file's genre with an empty value). Only tracks whose genre changes are now updated and counted. (#257)
- **Behavior change: `POST /api/remote/prev` (the remote's "previous") follows the desktop's 3-second rule**: "previous" from the remote used to always go back to the previous track in the queue. Like the desktop's ⏮, when the current track has played for more than 3 seconds it now restarts that track from the beginning instead (within 3 seconds it goes to the previous track). While the desktop is in Preview, it keeps playing in Preview, as ⏮ does. This applies to the mobile / TV remote and the web player. (#257)
- **Behavior change: `rating` in `PATCH /api/tracks*` must be 0–100 (out of range is `400`)**: out-of-range values (`250`, `-1`) used to be stored as they were. They now return `400` (`rating must be between 0 and 100: <value>`) and nothing is updated by that request. `POST /api/tracks/{trackId}/rating` still clamps to 0–100 as before. (#257)
- **Behavior change: `PATCH /api/tracks*` no longer advances `dateModified` when only `rating` changes**: the same rule as clicking the stars in the desktop app and `POST /api/tracks/{trackId}/rating`. (#257)
- **Behavior change: an invalid `keyCamelotUser` in `PATCH /api/tracks/{trackId}` / `PATCH /api/tracks` is now `400`**: sending a value that cannot be read as a Camelot key used to return `500`. Since it is an input error it now returns `400` (`invalid Camelot key: <value>`), and nothing is updated by that request (also `400` for a bulk request with an empty `trackIds`, and `400` takes precedence over `404` when the track does not exist). The key override and the other fields are now committed in a single transaction. (#257)
- **Behavior change: `POST /api/playlists/{playlistId}/tracks` no longer adds negative `trackId`s**: sending a temporary track that is not in the library (a negative `trackId`) used to insert a row that never shows up in the track list, while `trackCount` and the response's `added` still went up. As in the desktop app it is no longer added, and `added` is the number of tracks actually added. (#257)
- **Behavior change: `id` in track JSON is now an alias of `trackId`**: the `id` field of track JSON (in the API and inside the desktop app) used to carry the internal row id (`tracks.id`); it now carries the same value as `trackId` (`id` is kept as a deprecated alias). Every API addresses tracks by `trackId`, but the two values share the same numeric range, so a client that mistook `id` for the trackId got a 200 and silently overwrote an unrelated track. Existing clients that send `id` now hit the right track. New clients should use `trackId`. (#258)
- **Optional guards against writing to the wrong track**: `PATCH /api/tracks/{trackId}` accepts an `If-Match: <persistentId>` header and an `expect: { persistentId?, name?, artist?, album? }` body field. If they do not match the target track, nothing is written and `409` is returned with the track actually addressed (`trackId` / `persistentId` / `name` / `artist` / `album`) in `track`. `PUT` / `DELETE /api/tracks/{trackId}/artwork` also honor `If-Match`. (#258)
- **Bulk updates can address tracks by persistentId**: `PATCH /api/tracks` accepts `persistentIds` instead of `trackIds` (exactly one of them; both or neither → `400`). Unknown persistentIds are returned in `notFound` as strings. (#258)

## [v0.20.0] - 2026-11-14

### 日本語

#### デスクトップ
- **USB 書き出しを rbx-cli 0.2.0 に更新し、古い CDJ で読めない問題を修正**: 書き出しに使う rbx-cli を 0.2.0（rbxport 1.10.0）に上げた。これまでの書き出しでは `export.pdb` の各行にページ内の位置が書かれておらず、CDJ-350 / CDJ-900NXS など古い世代のプレーヤーで USB を読めないことがあった。ほかにも rekordbox と同じ形で書くための修正（曲のライブラリ ID、追加日の書き位置など）が入っている。初回の書き出し時に、ダイアログの案内に従って rbx-cli 0.2.0 を取得し直す必要がある（実機での確認はまだ）。 (#252)
- **仕様変更: ファイルが見つからない曲・書き出せない曲があっても書き出しを止めない**: 以前この USB に書き出した曲のファイルが見つからないときは、書き出しを中止せず、USB 上の既存の曲・解析・キューをそのまま残してほかの曲を書き出す。読めない・変換できない曲は飛ばして続け、完了画面に「書き出せなかった曲」として理由とともに表示する。計画と完了画面には「USB 上の既存のファイルを残す曲」も表示する。 (#252)
- **仕様変更: CDJ で変更したキュー/グリッドの扱いを変更**: 「CDJ で変更したキュー/グリッドを優先する」がオフ（既定）のとき、これまでは書き出しを中止していたが、Traktor のキュー/グリッドで上書きして書き出すようにした。オンのときはこれまでどおり CDJ で変更した曲だけ USB 上のキュー/グリッドを残す。これに伴い「CDJ の変更を優先して再試行」ボタンはなくなった。 (#252)

### English

#### Desktop
- **USB export updated to rbx-cli 0.2.0, fixing sticks older CDJs could not read**: the rbx-cli used for USB export is now 0.2.0 (rbxport 1.10.0). Previous exports did not write each row's position within its page into `export.pdb`, so older players such as the CDJ-350 / CDJ-900NXS could fail to read the stick. It also includes other fixes that write the stick the way rekordbox does (each track's library ids, where the date added is written, and more). On the first export you need to download rbx-cli 0.2.0 again as the dialog guides you (not yet verified on real hardware). (#252)
- **Behavior change: missing or unexportable tracks no longer stop the export**: when the file of a track previously exported to this stick cannot be found, the export no longer aborts; the track's existing file, analysis and cues on the stick are kept and the other tracks are exported. Tracks whose audio cannot be read or converted are skipped, and the result screen lists them as "書き出せなかった曲" (tracks that could not be exported) with the reason. The plan and result screens also show the tracks whose existing files on the stick were kept. (#252)
- **Behavior change: cues/grids edited on a CDJ are handled differently**: with "CDJ で変更したキュー/グリッドを優先する" (prefer cues/grids changed on the CDJ) off (the default), the export used to abort; it now overwrites them with Traktor's cues/grids and goes ahead. With it on, as before, only the tracks changed on the CDJ keep their cues/grids on the stick. The "CDJ の変更を優先して再試行" (retry preferring CDJ changes) button has been removed accordingly. (#252)

## [v0.19.1] - 2026-11-13

### 日本語

#### デスクトップ
- **ジャンルを空白区切りのタグに戻した**: v0.18.0 からジャンルを `;` `,` `/` でしか分けなくなっていたため、空白区切りでジャンルを付けている曲（例: 「Anime Remix Eurobeat」）が 1 つのタグとして表示・編集されていた。仕様どおり空白で区切るように戻した（「DeepHouse」のように複数語のジャンルは空白なしで書く）。v0.18〜v0.19 で `; ` 区切りで保存されたジャンルもそのまま分けて表示し、タグを追加・削除すると空白区切りに直して保存する。`/` は区切らない（「R&B/Soul」は 1 タグ）。タグ入力欄は空白・`,`・`;` でタグを確定する。 (#249)

#### モバイル（Android）
- **Android 版 APK を添付**: v0.19.0 ではリリースビルドのテストが失敗して Android 版 APK が Release に添付されなかったため、この版で添付する（Android Auto 対応の内容は v0.19.0 と同じ）。 (#249)

### English

#### Desktop
- **Genres are space-separated tags again**: since v0.18.0 genres were split only on `;` `,` `/`, so tracks whose genres are separated by spaces (e.g. "Anime Remix Eurobeat") were shown and edited as a single tag. Genres are now split on spaces again, as intended (write multi-word genres without spaces, like "DeepHouse"). Genres saved with `; ` separators in v0.18–v0.19 are still shown split, and adding or removing a tag rewrites them space-separated. `/` does not split (e.g. "R&B/Soul" is one tag). The tag input commits a tag on space, `,` or `;`. (#249)

#### Mobile (Android)
- **Android APK attached**: in v0.19.0 the release-build tests failed, so the Android APK was not attached to the Release; it is attached in this version (the Android Auto support is the same as in v0.19.0). (#249)

## [v0.19.0] - 2026-11-13

### 日本語

#### デスクトップ
- **変換して置き換え**: 曲の右クリック「変換して置き換え…」（変換ダイアログの方式「置き換え」）で、元ファイルの隣に別フォーマットで書き出し、同じ曲のまま（レート・再生回数・プレイリスト・編集したタグはそのまま）新しいファイルへ差し替えられるようにした。タグと埋め込みカバーアートを引き継ぎ、差し替える前に新しいファイルを最後までデコードして長さを確かめる（失敗した曲は元ファイルに手を付けない）。元ファイルはゴミ箱へ（既定）か `_replaced` フォルダに残すかを選べ、最後の選択を覚える。他の曲も参照している元ファイルは移動しない。同じ形式で同じか低いビットレートへの変換はスキップし、非可逆 → 非可逆になる曲は件数を ⚠ で示す。 (#248)
- **CD 検出から取り込むときにドライブを選び直さなくてよいように**: 「CD を検出しました」で「取り込む」を押すと、検出したドライブで読み取り済みのディスク情報からそのまま候補の照会を始める（「ディスクを検出」を押し直す必要がなくなった）。ドライブの切り替えは引き続きできる。 (#248)

#### モバイル（Android・フルビルド）
- **Android Auto に対応**: 車の Android Auto のランチャーに Crateforge が表示され、車載画面からダウンロード済みの曲・プレイリスト・アーティスト・アルバムを閲覧・検索・再生できるようにした。スマホでアプリを開いていなくても再生でき、スマホの再生画面と車載画面は同じキューを操作する（音が二重に出ない）。LAN に届くときはデスクトップのライブラリもストリーミング再生できる。Google アプリ経由の Assistant / Gemini での音声操作に対応（実機では未検証）。起動時・接続時に勝手に再生しない。 (#231)
- **Android 版を GitHub Releases の APK で配布**: Android 版は Google Play ではなく、この Release に添付する署名済み APK（`crateforge-android-<version>.apk` と SHA-256）で配布する。Android Auto で使うには、Android Auto の開発者向け設定で「提供元不明のアプリ（Unknown sources）」を有効にする必要がある。導入手順は `clients/apps/mobile/README.md` を参照。アップデート後は、車から LAN のライブラリを再生する前にアプリを一度開く必要がある（ダウンロード済みの曲はそのまま再生できる）。 (#231)

#### API
- **変換して置き換えのジョブ API**: `POST /api/convert-replace`（`{trackIds, format?, bitrateKbps?, original?}`）でバックグラウンドのジョブを開始し、`GET /api/convert-replace/{jobId}` で進捗と曲ごとの結果（成功 / スキップ / 失敗と理由、警告、元のコーデック、新しい場所）を取得できる。ファイルを移動・削除するためループバック専用（LAN からは常に `403`）。 (#248)

### English

#### Desktop
- **Convert and replace**: right-click a track → "変換して置き換え…" (or pick "置き換え" as the method in the convert dialog) to write the track in another format next to the original and swap the same track (rating, play count, playlists and edited tags stay) to the new file. Tags and embedded cover art are carried over, and the new file is decoded to the end and its length checked before swapping (a failed track keeps its original file). The original goes to the trash (default) or stays in the `_replaced` folder, and the last choice is remembered. An original file that another track references is never moved. Converting to the same format at the same or a lower bitrate is skipped, and tracks that would go lossy to lossy are flagged with ⚠ and a count. (#248)
- **No need to pick the drive again when ripping from CD detection**: pressing "取り込む" (Import) on the "CD detected" dialog now starts the release lookup right away from the disc that was already read on the detected drive (no more pressing "Detect disc" again). Switching drives is still possible. (#248)

#### Mobile (Android, full build)
- **Android Auto support**: Crateforge now appears in the Android Auto launcher in the car, and you can browse, search and play downloaded tracks, playlists, artists and albums from the car display. Playback works even when the app is not open on the phone, and the phone player and the car display control the same queue (no doubled audio). When the desktop library is reachable over the LAN, it can be streamed too. Voice control through Assistant / Gemini via the Google app is supported (not yet verified on a real device). Nothing starts playing by itself on launch or on connection. (#231)
- **Android build distributed as an APK on GitHub Releases**: the Android build is distributed not through Google Play but as a signed APK attached to this Release (`crateforge-android-<version>.apk` and its SHA-256). To use it with Android Auto, you need to enable "Unknown sources" in Android Auto's developer settings. See `clients/apps/mobile/README.md` for setup. After updating, open the app once before playing the LAN library from the car (downloaded tracks play as they are). (#231)

#### API
- **Convert-and-replace job API**: `POST /api/convert-replace` (`{trackIds, format?, bitrateKbps?, original?}`) starts a background job, and `GET /api/convert-replace/{jobId}` returns progress and per-track results (done / skipped / failed with reasons, warnings, source codec, new location). Because it moves and deletes files it is loopback only (always `403` from the LAN). (#248)

## [v0.18.1] - 2026-11-13

### 日本語

#### デスクトップ
- **Linux 版（AppImage / deb）が Release に添付されるように**: v0.18.0 では Linux 版が Release に添付されていなかった。リリースビルドの最後にある「AppImage に libdiscid が同梱されているか」の確認処理が誤って失敗していたためで（同梱自体は正しく行われていた）、確認方法を直して Linux 版を配布できるようにした。 (#245)
- **アルバム表示の曲一覧で星レーティングを付けられるように**: アルバムを展開した曲一覧の各行で、半星単位のレーティングを付けられるようにした（同じ値をもう一度クリックすると解除。未評価の行はマウスを重ねたときだけ星を表示）。右クリックメニューから付けたレーティングも展開中の一覧にすぐ反映される。あわせて、アルバム表示に切り替えた直後にタイルが倍の幅で表示される問題と、アルバムを展開すると次の行が曲一覧に重なる問題を修正した。 (#246)
- **CD 取り込みで前回の結果が表示される問題を修正**: 取り込み結果を閉じないまま次の CD を入れて取り込むと、前回の結果ログが表示されていた。 (#246)

### English

#### Desktop
- **Linux builds (AppImage / deb) are attached to the Release again**: The v0.18.0 Release was missing the Linux builds. The final release-build check that verifies libdiscid is bundled in the AppImage failed by mistake (the bundling itself was correct), so we fixed the check and Linux builds can now be distributed. (#245)
- **Rate tracks in the Albums view**: each row of an expanded album's track list now has star ratings in half-star steps (click the same value again to clear; unrated rows show the stars only on hover). Ratings set from the context menu also show up in the expanded list right away. Also fixed album tiles appearing at double width right after switching to the Albums view, and the next row overlapping an expanded album's track list. (#246)
- **Fixed CD ripping showing the previous result**: ripping the next CD without closing the previous result showed the previous result log. (#246)

## [v0.18.0] - 2026-11-12

### 日本語

#### デスクトップ
- **macOS 版が起動直後に終了する問題を修正**: v0.17.0 の macOS 版は、Homebrew で libdiscid を入れていない Mac では起動直後に終了していた。libdiscid をアプリに同梱し、Homebrew が無くても起動するようにした。同梱する libdiscid は版を固定したソースからビルドし、アプリ内のライセンス一覧に LGPL-2.1 の表記（同梱場所・差し替え方法・ソースの入手先）を追加した（ソースは Release に添付）。Linux の deb / rpm は libdiscid を依存パッケージとして宣言するようにした。 (#243)
- **タグの無い曲のアーティスト・アルバムをフォルダ名から推定しないように（動作の変更）**: 取り込み・CD のリッピング・重複の照合で、タグにアーティスト / アルバムが無い曲にフォルダ名を当てはめるのをやめた（曲名はこれまでどおりファイル名で補う）。そうした曲は「不明なアーティスト」「不明なアルバム」として 1 つにまとめ、一覧の末尾に表示する。XML 書き出しでは空の項目を出力しない。取り込み済みの曲は書き換えないため、以前にフォルダ名から付いた名前はそのまま残る。 (#244)
- **ジャンルは `;` `,` `/` でのみ区切るように（動作の変更）**: ジャンルのタグ表示・編集で空白では区切らなくなり、「Deep House」は 1 つのジャンルになった（新しく足したジャンルは `; ` 区切りで保存する）。既存のデータは変換しないため、以前に空白区切りで保存した複数のジャンル（例: 「House Techno」）は 1 つのジャンルとして表示される。必要なら編集し直してほしい。 (#244)
- **曲名・アーティスト・アルバムを自然順で並べ替え（動作の変更）**: 一覧とスマートプレイリストの並び替えで、数字を数値として比べるようにした（「Track 2」が「Track 10」より前に来る）。 (#244)
- **BPM はタグ優先、無ければ解析値で統一**: BPM 列はタグの BPM を表示し、タグが無い曲は解析値を薄い色で表示する。ソート・`bpm:` 検索・スマートプレイリスト・Rules も同じ「タグ優先、無ければ解析値」で判定する。曲の情報には解析値をヒントとして表示する。 (#244)
- **フォルダの削除で中身を残せるように**: プレイリストフォルダを削除するとき、「フォルダだけ削除し、中身は残す」（既定。中のプレイリストは 1 つ上の階層へ移動）と「中身ごと削除」を選べるようにした。曲そのものはどちらでもライブラリに残る。 (#244)
- **同じファイルの二重登録を防止し、取り込みの確認ダイアログを改善**: シンボリックリンクやハードリンク経由でパスやファイル名が違っても、同じ実体のファイルは二重に登録しない。確認ダイアログに「すべて取り込む」などの一括指定と形式・長さ・パス（ファイル名を省略しない）の表示を加え、取り込むファイル自体に破損の疑いがあれば既定でスキップする。Esc ではキャンセルの確認を出す。ダイアログの件数と実際に取り込まれる件数を一致させ、置き換えで退避した `_replaced` フォルダは取り込み対象から外した。 (#244)
- **狭いウィンドウでも操作に届くように**: ツールバーは実際にはみ出したかどうかで段階的に畳み、並び順・列・表示切替も「⋯」メニューから開けるようにした（ツールバーは横スクロールしない）。既定サイズの窓で設定や取り込みの入口が隠れていた問題を解消した。既定の列幅を詰め、曲名列には最小幅を設けた。Artist 列を既定で表示し、幅 1200px 未満では右ペインを自動で畳む。音量スライダーは狭い幅でも表示する。 (#244)
- **表示を日本語に統一**: ツールバー・メニュー・一覧の列名・サイドバー・右ペイン（「再生中」「次に再生」「似た曲」）・曲の情報・スマートプレイリストの編集・エラーメッセージなどを日本語にした。設定の「AI 連携 / API」タブは「モバイル / API」になり、トークンをコピーできる。一部（Rules の書式エラー、セット履歴など）は英語のまま。 (#244)
- **その他の改善と修正**: 空のライブラリに取り込みボタンを、検索 0 件のときは「一致する曲がありません」とクリアボタンを表示。日本語・中国語・韓国語は 1 文字から検索できる。Delete キーで選択した曲を削除（確認あり）。アーティストビューにも検索・ジャンルの絞り込みが効く。右クリックの「プレイリストに追加」を上の方へ移し、サブメニューが切れないようにした。同じ曲を 2 回含むプレイリストで一覧に古い行が残る問題、サイドバーのスマートプレイリストの件数、サーバーからの取り寄せ後に一覧と解析値が更新されない問題を修正。Rules の Apply 前に確認を出し、解析完了を通知する。 (#244)

#### API
- **曲の `bpm` は実効 BPM に（動作の変更）**: 曲を返す API（`/api/tracks` 系・`/api/tracks/by-ids`・`/api/tracks/lookup`・`/similar`・`/api/playlists/{playlistId}/tracks`・`PATCH /api/tracks/{trackId}` の応答）の `bpm` は、タグの BPM、無ければ解析 BPM を返す。タグの値そのものが要るときは `?effectiveBpm=false` を付ける（sync ロールのトークンは常にタグの値）。デスクトップ間の同期は `effectiveBpm=false` で要求する。v0.17.0 以前の同期クライアントを remote ロールで承認している場合は解析値が `bpm` として返るため、同期する端末も v0.18.0 に更新してほしい。 (#244)
- **不明なアーティスト / アルバムと「Various Artists」（動作の変更）**: `GET /api/artists`・`GET /api/albums` は、タグにアーティスト / アルバムが無い曲を空文字（`artist: ""` / `album: ""`）の 1 件にまとめて末尾に返す。その曲は `GET /api/tracks?artist=` / `GET /api/tracks?album=&albumExact=true` で取得できる。`GET /api/albums` の代表アーティストは、アルバム内に複数のアーティストがいれば（アーティスト無しの曲も 1 人として数える）`Various Artists` になる。 (#244)
- **ポートが使用中なら別のポートで起動（動作の変更）**: `SO_REUSEPORT` をやめ、別の Crateforge などが同じポートで待ち受けているときは空いている別のポートで起動する。実際のポートは設定の接続 URL に表示し、「8787 は使用中のため 9797 で起動しました」のように切り替えたことも知らせる（ポート欄には希望のポートが残る）。 (#244)
- **リモート操作とクエリの追加**: `POST /api/remote/play-at`（`{index}`）でキューの任意の位置から再生でき、`POST /api/remote/set-queue` に `play: true` を付けるとキューを置き換えてすぐ再生する。停止後の `resume` はキューの現在位置の曲から再生し直す。`GET /api/tracks` に `?albumExact=true`（`album` を完全一致で絞る）を追加。クエリの真偽値は `true` / `false` に加えて `1` / `0` も受け付ける（モバイルからのストリーム再生・原本のダウンロードが 400 になっていた問題の原因）。`Accept-Encoding: gzip` を送ると、大きな JSON 応答を gzip 圧縮して返す。`POST /api/tracks/by-ids` は読み取り専用なので LAN からもトークン付きで使えるようにした。スマートプレイリストの `trackCount` は条件をその時点で評価した件数になる。 (#244)

#### モバイル・TV（OTA 配信）
- **LAN 接続で再生・ダウンロード・リモート操作ができない問題を修正**: ストリーム再生と原本のダウンロードが毎回失敗していた問題と、リモート画面に曲名とキューが出ない問題を修正した（リモート画面の修正にはデスクトップ v0.18.0 が必要）。Android でメニューの選択肢が 3 個までしか出ず、評価が ★3 までしか付けられなかった問題は、独自のアクションシートに置き換えて解消した。 (#244)
- **リモート操作を強化**: キューの行をタップしてその曲から再生でき、停止後も再生を再開できる。音量・シャッフル・リピートの操作とシークバーのドラッグに対応した。曲やプレイリストを「デスクトップで再生」でき、キューを置き換える前に確認を出す。 (#244)
- **接続状態とエラーをわかりやすく**: オフライン・トークン不一致・接続エラーを区別して表示し、接続中は定期的に、アプリやタブに戻ったときにも接続を確認して一覧を取り直す。エラーは日本語で表示し、再生エラーはアプリ内のトーストにまとめた（iOS でダイアログが積み重なる問題を修正）。トークンを入力し直す導線を加え、`?token=` 付きの URL を貼ると分けて入力する。接続に失敗したときや切断したときも入力した接続先を残す。 (#244)
- **アルバム・アーティストの表示を修正**: アルバムの詳細と保存をアルバム名の完全一致にし、コンピレーションで曲が欠ける問題を修正した（コンピは「Various Artists」と表示）。タグの無い曲は「不明なアーティスト」「不明なアルバム」にまとめる（TV も同様）。曲のメニューに「アルバムを見る」を追加し、アートワークが無いときは頭文字を表示する。 (#244)
- **その他の改善**: 戻るボタン、プレイリスト・アルバムの再生 / シャッフル、半星単位の評価、プルして更新、日本語のタブ名を追加し、タップ領域を 44pt 以上にした。アーティスト・アルバムの検索は全角半角・かなの違いや大文字小文字を区別しない。同じ曲を 2 回含むプレイリストの表示の不具合を修正した（TV も同様）。 (#244)

### English

#### Desktop
- **Fixed the macOS app quitting right after launch**: the v0.17.0 macOS build quit immediately on Macs without Homebrew's libdiscid. libdiscid is now bundled with the app, so it launches without Homebrew. The bundled libdiscid is built from a pinned source release, and the in-app license list now includes its LGPL-2.1 notice (where it is bundled, how to replace it, and where to get the source; the source is attached to the Release). The Linux deb / rpm packages now declare libdiscid as a dependency. (#243)
- **Artist and album are no longer guessed from folder names (behavior change)**: import, CD ripping, and duplicate matching no longer fill in a missing artist / album tag from the folder name (the title is still filled in from the file name). Such tracks are grouped as "不明なアーティスト" (Unknown Artist) / "不明なアルバム" (Unknown Album) and listed last. XML export omits the empty fields. Tracks already in the library are not rewritten, so names previously taken from folder names stay as they are. (#244)
- **Genres are split only on `;` `,` `/` (behavior change)**: genre tags are no longer split on spaces when shown or edited, so "Deep House" is a single genre (newly added genres are saved separated by `; `). Existing data is not converted, so several genres previously saved separated by spaces (e.g. "House Techno") now show as one genre; edit them if needed. (#244)
- **Natural sort order for titles, artists, and albums (behavior change)**: sorting in lists and smart playlists now compares numbers by value ("Track 2" comes before "Track 10"). (#244)
- **BPM consistently uses the tag, falling back to the analyzed value**: the BPM column shows the tag BPM, and the analyzed value in a lighter color for tracks without one. Sorting, `bpm:` search, smart playlists, and Rules all use the same "tag first, else analyzed" rule. Track Info shows the analyzed value as a hint. (#244)
- **Keep a folder's contents when deleting it**: deleting a playlist folder now offers "delete only the folder and keep its contents" (the default; the playlists inside move up one level) or "delete with contents". Tracks stay in the library either way. (#244)
- **No duplicate entries for the same file, and a better import confirmation dialog**: the same underlying file is never registered twice, even when reached by a different path or file name through symbolic or hard links. The confirmation dialog adds bulk choices such as "import all", shows format, length, and path (without truncating the file name), and skips files that are themselves possibly corrupted by default. Esc asks before cancelling. The dialog's counts now match what is actually imported, and the `_replaced` folder used for replaced files is excluded from imports. (#244)
- **Everything reachable in narrow windows**: the toolbar folds step by step based on whether it actually overflows, and sort, columns, and view mode can also be opened from the "⋯" menu (the toolbar no longer scrolls horizontally). This fixes the settings and import buttons being hidden at the default window size. Default column widths are tighter, and the title column has a minimum width. The Artist column is shown by default, the right pane collapses automatically below 1200px, and the volume slider stays visible in narrow windows. (#244)
- **UI unified in Japanese**: the toolbar, menus, list column names, sidebar, right pane ("再生中" / "次に再生" / "似た曲"), Track Info, smart playlist editor, error messages, and more are now in Japanese. The "AI 連携 / API" settings tab is now "モバイル / API" and lets you copy the token. A few places (such as Rules format errors and Set History) are still in English. (#244)
- **Other improvements and fixes**: an empty library shows import buttons, and a search with no results shows "一致する曲がありません" (no matching tracks) with a clear button. Japanese, Chinese, and Korean text can be searched from a single character. The Delete key removes the selected tracks (with confirmation). Search and genre filters now apply to the Artists view. "Add to Playlist" moves higher in the context menu, and its submenu is no longer clipped. Fixed stale rows remaining in playlists that contain the same track twice, smart playlist counts in the sidebar, and the list and analysis values not refreshing after fetching from a server. Rules asks for confirmation before Apply, and analysis completion is notified. (#244)

#### API
- **Track `bpm` is now the effective BPM (behavior change)**: APIs that return tracks (the `/api/tracks` endpoints, `/api/tracks/by-ids`, `/api/tracks/lookup`, `/similar`, `/api/playlists/{playlistId}/tracks`, and the `PATCH /api/tracks/{trackId}` response) return the tag BPM in `bpm`, or the analyzed BPM if there is no tag value. Add `?effectiveBpm=false` when you need the tag value itself (tokens with the sync role always get the tag value). Desktop-to-desktop sync requests `effectiveBpm=false`. A sync client from v0.17.0 or earlier that was approved with the remote role gets the analyzed value as `bpm`, so update synced machines to v0.18.0 too. (#244)
- **Unknown artists / albums and "Various Artists" (behavior change)**: `GET /api/artists` and `GET /api/albums` group tracks with no artist / album tag into a single entry with an empty string (`artist: ""` / `album: ""`), returned last. Those tracks can be fetched with `GET /api/tracks?artist=` / `GET /api/tracks?album=&albumExact=true`. The representative artist in `GET /api/albums` is `Various Artists` when an album has more than one artist (tracks without an artist count as one). (#244)
- **Falls back to another port when the port is busy (behavior change)**: `SO_REUSEPORT` is no longer used; if another Crateforge or other program is already listening on the port, the server starts on a free port instead. The actual port is shown in the connection URL in Settings, with a notice such as "8787 は使用中のため 9797 で起動しました" (8787 was busy, started on 9797); the port field keeps your preferred port. (#244)
- **New remote actions and query options**: `POST /api/remote/play-at` (`{index}`) plays from any position in the queue, and `play: true` on `POST /api/remote/set-queue` replaces the queue and starts playing right away. `resume` after stopping now plays again from the current queue position. `GET /api/tracks` gains `?albumExact=true` (exact match on `album`). Boolean query values accept `1` / `0` as well as `true` / `false` (the cause of stream playback and original downloads from mobile failing with 400). Large JSON responses are gzip-compressed when the client sends `Accept-Encoding: gzip`. `POST /api/tracks/by-ids` is read-only and can now be used from the LAN with a token. A smart playlist's `trackCount` is now the count of its conditions evaluated right now. (#244)

#### Mobile / TV (OTA)
- **Fixed playback, downloads, and remote control over the LAN**: stream playback and original downloads failed every time, and the Remote screen showed no track titles or queue (the Remote fix needs desktop v0.18.0). On Android, menus showed only three choices, so ratings stopped at ★3; menus are now a custom action sheet. (#244)
- **Better remote control**: tap a queue row to play from that track, and resume after stopping. Volume, shuffle, and repeat controls and a draggable seek bar are added. Tracks and playlists can be played on the desktop with "デスクトップで再生" (Play on desktop), which asks before replacing the queue. (#244)
- **Clearer connection status and errors**: offline, token mismatch, and connection errors are shown separately; the connection is checked periodically and when returning to the app or a tab, and lists are refreshed. Errors are shown in Japanese, and playback errors are collected into an in-app toast (fixing dialogs piling up on iOS). There is a way to re-enter the token, and pasting a URL with `?token=` splits it into the fields. The entered server is kept after a failed connection or a disconnect. (#244)
- **Fixed album and artist views**: album details and saving match the album name exactly, fixing tracks missing from compilations (compilations show as "Various Artists"). Tracks without tags are grouped as "不明なアーティスト" / "不明なアルバム" (also on TV). The track menu gains "アルバムを見る" (Go to album), and missing artwork shows an initial instead. (#244)
- **Other improvements**: back buttons, play / shuffle for playlists and albums, half-star ratings, pull to refresh, and Japanese tab names; tap targets are at least 44pt. Artist and album search ignores width, kana, and case differences. Fixed display glitches in playlists that contain the same track twice (also on TV). (#244)

## [v0.17.0] - 2026-11-10

### 日本語

#### デスクトップ
- **取り込み済みの曲を検出して、スキップ・置き換えを選べるように**: CD のリッピングとファイル / フォルダの取り込み（メニュー・ドラッグ&ドロップ）の前に、同じ曲がライブラリにあるかを曲名・アーティスト・アルバム・長さで照合するようにした（全角半角・かなの違いや記号は無視し、長さは 3 秒までの差を同じとみなす）。見つかった曲には「取り込み済み」「取り込み済み・ファイルなし」「取り込み済み・破損の疑い」のバッジを付け（マウスを重ねると一致した曲のアーティスト・アルバム・場所を表示）、曲ごとに「取り込む / スキップ / 置き換え」を選べる。既定は、ファイルのある曲はスキップ、ファイルが無い・壊れている曲は置き換え、長さで確かめられない曲は取り込む。リッピングでは開始前に「N 曲はすでにライブラリにあります」と内訳を確認し、スキップした曲は読み取らない。「破損の疑い」は、OneDrive の同期失敗などで途中から末尾までがゼロで埋まった圧縮形式のファイル（MP3 / AAC・ALAC / FLAC / Ogg / Opus）を検出する（WAV / AIFF は無音が正当にゼロになるため対象外）。取り込みの結果は「取り込み N / スキップ N / 置き換え N / 失敗 N」で知らせる。 (#241)
- **既存の曲のファイルを置き換え**: 「置き換え」を選ぶと、新しくリッピング / 取り込みしたファイル（例: FLAC）を通常どおり整理先に置き、既存の曲をそのファイルに付け替える。曲の ID・プレイリスト・レート・再生回数・追加日・編集したタグはそのまま残し、ファイルのタグは既存の曲の情報で書き、アートワークは古いファイルから引き継ぐ。長さと技術情報（ビットレートなど）は新しいファイルから読み直し、解析結果は消して再解析させる。古いファイルは削除せず、ライブラリフォルダの `_replaced/<日付>/` へ元の階層のまま移す（他の曲も同じファイルを使っている場合は動かさない）。途中で失敗した場合は既存の曲と古いファイルには手を付けない。 (#241)
- **整理ありで取り込んだフォルダを再度取り込んでも重複しないように**: 整理先へコピーして取り込んだフォルダをもう一度取り込むと、パスが違うため同じ曲が二重に登録されていた。取り込み済みとして検出し、既定でスキップする。メニューの「ファイルを取り込む」でも、ライブラリに登録済みのパスは取り込まないようにした。 (#241)
- **音声ファイルを「このアプリで開く」で再生できるように**: Windows（MSI / NSIS）・macOS・Linux（deb / rpm / AppImage）で MP3 / FLAC / WAV / AIFF / M4A / AAC / Ogg Vorbis のファイル関連付けを登録し、エクスプローラー / Finder / ファイルマネージャーの「プログラムから開く」で Crateforge を選べるようにした（既定のプレーヤーにも設定できる）。起動中にもう一度開いた場合は既存のウィンドウで再生する（多重起動しない）。複数のファイルをまとめて開くと、再生キューをそれらで置き換えて先頭から再生する。ライブラリにある曲は通常の曲として再生し、ライブラリに無いファイルは追加せずに一時再生する（再生回数・最近再生・解析・キューの復元の対象外で、キャストはできない）。一時再生中はプレイヤーバーの「ライブラリに追加」で、再生を止めずに取り込める。 (#240)

### English

#### Desktop
- **Detect tracks already in the library, and choose to skip or replace them**: before ripping a CD or importing files / folders (menu or drag & drop), tracks are matched against the library by title, artist, album, and length (ignoring width / kana differences and punctuation, with up to 3 seconds of length difference). Matches get an "already imported", "already imported, file missing", or "already imported, possibly corrupted" badge (hover to see the matched track's artist, album, and location), and each track can be set to import / skip / replace. By default, tracks whose file is present are skipped, tracks whose file is missing or corrupted are replaced, and matches that cannot be confirmed by length are imported. Ripping shows an "N tracks are already in your library" summary before it starts, and skipped tracks are not read. "Possibly corrupted" detects compressed files (MP3 / AAC・ALAC / FLAC / Ogg / Opus) that were zero-filled from some point to the end, as happens with failed OneDrive syncs (WAV / AIFF are excluded because silence is legitimately zero). Import results are reported as "imported N / skipped N / replaced N / failed N". (#241)
- **Replace the file of an existing track**: "Replace" puts the newly ripped / imported file (e.g. FLAC) in the organized location as usual and points the existing track at it. The track's ID, playlists, rating, play count, date added, and edited tags are kept; the file is tagged from the existing track, and artwork is carried over from the old file. Length and technical info (bitrate etc.) are read from the new file, and analysis results are cleared so the track is analyzed again. The old file is not deleted but moved to `_replaced/<date>/` in the library folder, keeping its folder structure (it is left in place if another track uses the same file). If anything fails, the existing track and the old file are left untouched. (#241)
- **Re-importing an organized folder no longer creates duplicates**: importing a folder again after it was copied into the organized library used to add the same tracks twice because the paths differ. These are now detected as already imported and skipped by default. The "Import Files" menu also no longer imports paths that are already in the library. (#241)
- **Play audio files with "Open with"**: Crateforge now registers file associations for MP3 / FLAC / WAV / AIFF / M4A / AAC / Ogg Vorbis on Windows (MSI / NSIS), macOS, and Linux (deb / rpm / AppImage), so it can be chosen from "Open with" in Explorer / Finder / your file manager (and set as the default player). Opening a file while Crateforge is running plays it in the existing window instead of starting a second instance. Opening several files at once replaces the playback queue with them and starts from the first. Files already in the library play as those library tracks; other files are played without being added (they are not counted in play counts, Recently Played, or analysis, are not restored in the queue, and can't be cast). While such a file is playing, "ライブラリに追加" (Add to library) in the player bar imports it without stopping playback. (#240)

## [v0.16.0] - 2026-11-02

### 日本語

#### デスクトップ
- **スマートプレイリストで他のプレイリストを条件にできるように**: 条件のフィールドに「Playlist」を追加し、指定したプレイリストに含まれる（is in）/ 含まれない（is not in）曲を選べるようにした。参照先がスマートプレイリストならその条件で、フォルダなら中のプレイリストすべてで、通常のプレイリストならその中身で判定する（例: 「Favorite SONGS に含まれる AND ジャンルが J-POP」）。条件はグループで入れ子にでき（AND / OR、編集画面では 3 階層まで）、「starts with」「ends with」の演算子と「Grouping」フィールドも追加した。Grouping は iTunes XML の Grouping とファイルのタグ（ID3 GRP1 / content group）から取り込む。値が空の曲は「is not」「doesn't contain」に一致する（iTunes と同じ）。参照が循環した場合、その参照は空として扱う。件数制限はスマートプレイリストの並び順の設定で曲を選び、一覧での並べ替えは表示順だけを変える（iTunes と同じ）。(#233)
- **スマートプレイリストの曲目がどこでも最新に**: XML 書き出し・ローカル API・同期で、スマートプレイリストは保存されていた曲目ではなく、その時点の条件で評価した曲目を使うようにした。スマートプレイリストの曲を手で追加・削除・並べ替えしようとすると、曲目は条件で決まる旨のエラーを出して止める。(#233)
- **iTunes のスマートプレイリストを条件ごと取り込めるように**: iTunes XML の取り込みで、スマートプレイリストの条件（入れ子・プレイリスト参照・件数制限を含む）も読み込むようにした。これまでは取り込んだ時点の曲目を固めた通常のプレイリストになっていた。取り込み済みのライブラリには、ツールバーの「iTunes XML からスマートプレイリストを復元…」で条件だけを設定し直せる（曲やプレイリストは取り込み直さず、既にある条件は既定では上書きしない）。XML は複数選べるので、古い XML のせいでずれたプレイリスト参照も名前で解決できる。相対日付・ラブ・メディア種別（ポッドキャストなど）の条件には対応しておらず、警告を表示する。(#233)
- **Rules（YAML）がスマートプレイリストを定義するように**: Rules パネルの Apply が、その場で評価した曲目を固定したプレイリストではなく、スマートプレイリストを作成・更新するようにした。たとえば「Favorite SONGS = rating 60 以上」と「Favorite J-POP = Favorite SONGS に含まれる AND genre が J-POP」を書いておけば（`inPlaylist` の `source: generated`）、あとは曲のレートを変えるだけで両方の中身が変わり、Apply し直す必要はない。再 Apply では namespace 配下をパスごとに更新し、プレイリストの ID を保つので、namespace の外にあるスマートプレイリストからの参照も切れない。Preview は Apply と同じ処理で件数を出し（ライブラリは変えない）、作成 / 更新 / 削除の件数と、スマート条件で再現できない指定の警告を表示する。(#234)
- **Rules の結果が変わる点**: 旧 Rules と比べて、次の点で一致する曲や並びが変わることがある。`grouping` を実際の値で判定する（以前は常に空扱い）。空文字は「値なし」として扱う。`sort` を書かない場合の並びが、トラック ID 順から曲名順になる。rating は半星単位で比べるため、10 の倍数でない境界値の付近で結果が変わりうる。`source: existing` で namespace 内のプレイリストを指すとエラーになる（`source: generated` を使う）。生成されたプレイリストをアプリで編集しても、次の Apply で上書きされる。(#234)
- **スマートプレイリストの条件に使えるフィールドを追加**: Track ID・Disc #・Date Modified・Location・Kind・Compilation・Disabled を条件と並び替えに追加した。Rules の複数キーの並び替えは第 2 キー以降も保たれ、スマートプレイリストの編集画面に読み取り専用で表示する。(#234)
- **動作の軽量化**: 再生中に波形シークバー全体を描き直し続けていたのをやめ、一度描いた波形の上で再生位置だけを動かすようにした（再生済みの部分がバー単位ではなく連続して塗られる）。アートワークは表示サイズに合わせた縮小版をディスクにキャッシュして使い、一覧でのカバー表示を軽くした（キャッシュは最大 256 MiB で、古いものから自動で消す）。Up Next は 1 秒ごとの再取得をやめ、キューが変わったときだけ更新する。表示は先頭 100 曲までで、残りは「+N more」と出す（見出しの件数はキュー全体）。曲のレーティングやタグを API などで変えただけではアートワークを読み直さず、画像がちらつかないようにした。解析の進捗表示の更新も間引いた。(#232, #215)

#### API
- **スマートプレイリストの曲目編集は 409 に**: `POST /api/playlists/{playlistId}/tracks`・`PUT /api/playlists/{playlistId}/tracks`・`DELETE /api/playlists/{playlistId}/tracks/{trackId}` をスマートプレイリストに対して呼ぶと、`409 Conflict` を返して何も変えない。(#233)
- **スマートプレイリストの曲はライブ評価**: `GET /api/playlists/{playlistId}/tracks` は、スマートプレイリストについて条件をその時点で評価した曲目を返す（保存されていた曲目ではない）。`GET /api/playlists/{playlistId}` の `smartCriteria` は、iTunes XML から条件を取り込めたスマートプレイリストでも返るようになり、入れ子の `groups`、`playlist` フィールドのルール、`startsWith` / `endsWith`、第 2 キー以降の並び替え `thenBy` を含むことがある。(#233, #234)

### English

#### Desktop
- **Smart playlists can use other playlists as a condition**: the new "Playlist" field lets a rule pick tracks that are in ("is in") or not in ("is not in") a given playlist. A smart playlist is resolved by its own conditions, a folder by all the playlists inside it, and a regular playlist by its contents (for example, "in Favorite SONGS AND genre is J-POP"). Conditions can now be nested in groups (AND / OR, up to three levels in the editor), and there are new "starts with" / "ends with" operators and a "Grouping" field. Grouping is read from iTunes XML's Grouping and from file tags (ID3 GRP1 / content group). Tracks with an empty value match "is not" and "doesn't contain" (as in iTunes). If references form a loop, that reference is treated as empty. A limit picks tracks by the smart playlist's own sort setting; re-sorting the track list only changes the display order (as in iTunes). (#233)
- **Smart playlist contents are always current**: XML export, the local API, and sync now use the tracks a smart playlist's conditions match right now, instead of a stored track list. Trying to add, remove, or reorder tracks in a smart playlist by hand is stopped with an error explaining that its contents come from its conditions. (#233)
- **Import iTunes smart playlists with their conditions**: importing an iTunes XML now also reads smart playlist conditions (including nesting, playlist references, and limits). Previously these became regular playlists frozen at the tracks they had at import time. For a library that is already imported, the new "iTunes XML からスマートプレイリストを復元…" (restore smart playlists from iTunes XML) toolbar action sets just the conditions again (tracks and playlists are not re-imported, and existing conditions are not overwritten by default). You can pick several XML files, so playlist references that drifted in an older XML can be resolved by name. Conditions on relative dates, Loved, and media kind (such as podcasts) are not supported and are reported as warnings. (#233)
- **Rules (YAML) now define smart playlists**: Apply in the Rules panel now creates and updates smart playlists instead of writing playlists frozen at the tracks evaluated at that moment. For example, with "Favorite SONGS = rating 60 or higher" and "Favorite J-POP = in Favorite SONGS AND genre is J-POP" (via `inPlaylist` with `source: generated`), changing a track's rating updates both playlists without applying again. Re-applying updates the namespace by path and keeps playlist IDs, so smart playlists outside the namespace that reference them keep working. Preview runs the same code as Apply to report counts (without changing the library), and shows how many playlists will be created / updated / removed plus warnings for anything smart conditions cannot reproduce. (#234)
- **Where Rules results change**: compared with the old Rules, the matched tracks or their order can change in these cases. `grouping` is matched against the real value (it used to always be treated as empty). An empty string counts as "no value". Without `sort`, the order is now by title instead of by track ID. Ratings are compared in half-star steps, so results near a boundary that is not a multiple of 10 can differ. Pointing `source: existing` at a playlist inside the namespace is now an error (use `source: generated`). Editing a generated playlist in the app is overwritten by the next Apply. (#234)
- **More fields for smart playlist conditions**: Track ID, Disc #, Date Modified, Location, Kind, Compilation, and Disabled are now available for conditions and sorting. The second and later keys of a multi-key Rules `sort` are kept, and shown read-only in the smart playlist editor. (#234)
- **Performance improvements**: the waveform seek bar is no longer redrawn continuously during playback; the waveform is drawn once and only the playback position moves (the played part now fills smoothly instead of bar by bar). Artwork is served from a disk cache of thumbnails sized for where it is shown, making covers in lists lighter (the cache is capped at 256 MiB and old entries are removed automatically). Up Next no longer re-fetches every second and updates only when the queue changes; it shows the first 100 tracks followed by "+N more" (the header count is still the whole queue). Changing a track's rating or tags through the API and similar paths no longer reloads artwork, so images don't flicker. Analysis progress updates are throttled too. (#232, #215)

#### API
- **Editing a smart playlist's tracks returns 409**: `POST /api/playlists/{playlistId}/tracks`, `PUT /api/playlists/{playlistId}/tracks`, and `DELETE /api/playlists/{playlistId}/tracks/{trackId}` return `409 Conflict` for a smart playlist and change nothing. (#233)
- **Smart playlist tracks are evaluated live**: `GET /api/playlists/{playlistId}/tracks` returns, for a smart playlist, the tracks its conditions match right now (not a stored list). `smartCriteria` in `GET /api/playlists/{playlistId}` is now also returned for smart playlists whose conditions were imported from iTunes XML, and can include nested `groups`, rules on the `playlist` field, `startsWith` / `endsWith`, and secondary sort keys in `thenBy`. (#233, #234)

## [v0.15.0] - 2026-10-17

### 日本語

#### デスクトップ
- **Google Cast 端末で再生できるように**: プレイヤーバーの「再生先」ボタンから、同じ LAN の Chromecast / Google TV / Cast 対応スピーカーを選べるようにした。選ぶと、再生中の曲を途中の位置から引き継いでキャスト先で再生する。再生・一時停止・シーク・前後の曲・音量・キュー・シャッフル/リピート・自動送りは、ローカル再生のときと同じように使える。TV のリモコンで行った操作もデスクトップの表示に反映される。対応形式は MP3 と AAC（M4A/MP4）で、それ以外の曲は理由を表示して再生先を切り替えない。キャスト先との接続が切れても PC のスピーカーから勝手に鳴らすことはなく、「切断してローカルへ戻す」で最後の位置から戻せる。キャスト中は Preview（試聴）は使えない。キャストには内蔵 API サーバーの LAN 公開が必要で、無効のときは確認してから有効にする。アプリの起動時は、前回キャストしていても常に「このコンピューター」で再生する。(#230)
- **macOS で AirPlay スピーカーを使うガイドを追加**: OS のサウンド出力で AirPlay スピーカーを選べば鳴らせる見込みの手順を、ガイドに追加した（実機での動作確認は未完了で、環境によって異なる）。(#230)

#### API
- **キャスト用メディア URL と再生先の状態**: `GET /api/cast/media/{ticket}` を追加した。Cast 端末専用で、曲ごとの短命チケットで認証し、HEAD / Range に対応する。通常の LAN トークンは端末へ渡さない。`GET /api/remote/state` には `playbackTarget` と `connectionState` を追加した（既存のフィールドはそのまま）。キャスト中は、`/api/remote/*` の再生操作がキャスト先に作用する。(#230)

### English

#### Desktop
- **Play on Google Cast devices**: the new "再生先" (playback target) button in the player bar lets you pick a Chromecast, Google TV, or Cast-enabled speaker on the same LAN. Once selected, the currently playing track continues on the cast device from where it was. Play / pause, seek, previous / next, volume, the queue, shuffle / repeat, and auto-advance work just as they do for local playback. Actions taken with the TV remote are reflected in the desktop display as well. Supported formats are MP3 and AAC (M4A/MP4); for any other track, the reason is shown and the target is not switched. If the connection to the cast device drops, audio is never played from the PC's speakers on its own; "切断してローカルへ戻す" (disconnect and return to local) brings playback back from the last position. Preview (audition) is not available while casting. Casting requires the built-in API server to be exposed on the LAN; if it is off, you are asked to confirm before it is turned on. The app always starts with playback on "このコンピューター" (this computer), even if you were casting last time. (#230)
- **Guide for using AirPlay speakers on macOS**: added instructions for choosing an AirPlay speaker as the OS sound output, which is expected to work (it has not been verified on real hardware yet and may vary by environment). (#230)

#### API
- **Media URL for casting and playback target state**: added `GET /api/cast/media/{ticket}`. It is for Cast devices only, authenticated with a short-lived per-track ticket, and supports HEAD and Range requests. The regular LAN token is never handed to the device. `GET /api/remote/state` now includes `playbackTarget` and `connectionState` (existing fields are unchanged). While casting, the playback actions under `/api/remote/*` act on the cast device. (#230)

## [v0.14.2] - 2026-10-11

### 日本語

#### デスクトップ
- **複数選択した曲をまとめてプレイリストから外せるように**: 曲を複数選んで右クリック →「Remove from this playlist」を押しても、右クリックした 1 曲しか外れなかったのを修正。選択中の曲をまとめて外す。Albums 表示で曲を右クリックしたときの「Add to Crate」「Get Info」がアルバム全曲を対象にしていたのも、その曲だけを対象にするよう修正。スマートプレイリストやフォルダでは効かない「外す」項目を出さないようにした。(#225)

#### API
- **ローカル API から解析を実行できるように**: `POST /api/tracks/analyze` で指定した曲の BPM / キー / エナジー / 類似度の解析をキューに積めるようにした。`GET /api/analysis/status` で解析済み件数と残りの件数を確認できる。dj-curator プラグイン（v0.4.3）は、選曲中に未解析の曲が多いとこれを使って解析してから選ぶ。既存の `POST /api/analysis`（他の端末で計算した解析結果のアップロード）とは別物。(#226)

### English

#### Desktop
- **Remove multiple selected tracks from a playlist at once**: selecting several tracks, right-clicking, and choosing "Remove from this playlist" removed only the track you right-clicked. It now removes the whole selection. In the Albums view, "Add to Crate" and "Get Info" from a single track's context menu acted on the whole album; they now act on that track only. The "remove" item is no longer shown for smart playlists and folders, where it did nothing. (#225)

#### API
- **Run analysis from the local API**: `POST /api/tracks/analyze` queues BPM / key / energy / similarity analysis for the given tracks, and `GET /api/analysis/status` reports how many tracks are analyzed and how many are still pending. The dj-curator plugin (v0.4.3) uses this to analyze unanalyzed tracks before picking. This is separate from the existing `POST /api/analysis`, which uploads analysis results computed on another device. (#226)

## [v0.14.1] - 2026-10-11

### 日本語

#### デスクトップ
- **リンク切れの曲を探して直せるように**: ツールバーの「リンク切れを再チェック」で全曲のファイルが今もあるかを確認し直せるようにした（外付けドライブを付け直した後など）。消えた曲・戻ってきた曲の両方を反映する。検索に `missing:yes` / `missing:no` を追加し、リンク切れの曲だけを一覧できる。曲の右クリック「ファイルの場所を指定…」で、移動したファイルを選んで付け直せる。(#224)
- **狭いウィンドウでのツールバー崩れを修正**: ウィンドウを狭くすると、プレイリスト表示中の「このプレイリスト / ライブラリ全体」の切り替えが 1 文字ずつ縦に折り返して崩れていたのを修正。入りきらない分は横スクロールで表示する。(#223)

### English

#### Desktop
- **Find and fix missing files**: the new "リンク切れを再チェック" (re-check missing files) toolbar action re-checks whether every track's file still exists (for example after reconnecting an external drive), marking both newly missing and restored tracks. The search now supports `missing:yes` / `missing:no` to list only missing tracks, and the track context menu has "ファイルの場所を指定…" (locate file) to point a track at its moved file. (#224)
- **Fixed the toolbar breaking in narrow windows**: in a narrow window, the "このプレイリスト / ライブラリ全体" (this playlist / whole library) search scope switch wrapped one character per line and broke the toolbar layout. Items that don't fit now scroll horizontally. (#223)

## [v0.14.0] - 2026-10-10

### 日本語

#### デスクトップ
- **USB 書き出し（CDJ / rekordbox 互換、実験的）**: プレイリストやフォルダを、CDJ / XDJ で読める rekordbox 互換の USB に書き出せるようにした（Device Library と OneLibrary、解析・波形・キー、アートワーク）。2 回目以降は同期として、変わった曲だけを書き換える。Traktor の `collection.nml` があれば、ホットキュー・メモリーキュー・ループ・ビートグリッドも一緒に書き出す。書き出しは外部ツール rbx-cli（GPL、初回にダウンロード、別プロセスで実行）が行う。CDJ / XDJ の実機ではまだ検証できていないので、現場で使う前に手持ちのプレーヤーで確認してほしい。(#221)

### English

#### Desktop
- **USB export for CDJ (rekordbox-compatible, experimental)**: playlists and folders can now be exported to a rekordbox-compatible USB drive that CDJ / XDJ players can read (Device Library and OneLibrary, with analysis, waveforms, key, and artwork). Later exports work as a sync and rewrite only the tracks that changed. If you have a Traktor `collection.nml`, hot cues, memory cues, loops, and beat grids are exported too. The export is done by the external tool rbx-cli (GPL, downloaded on first use, run as a separate process). It has not been verified on real CDJ / XDJ hardware yet, so please test it on your own players before using it at a gig. (#221)

## [v0.13.4] - 2026-10-06

### 日本語

#### デスクトップ
- **CD 検出時の表示崩れを修正**: CD を入れたときの「CD を検出しました」の通知が、画面の端に崩れた状態で表示されていたのを修正。画面中央のダイアログで出るようにし、トラック数・総再生時間・ドライブも表示するようにした。Esc か背景クリックで閉じられる。(#219)

### English

#### Desktop
- **Fixed the broken CD detection notice**: the "CD を検出しました" (CD detected) notice shown when inserting a disc rendered in a broken state at the edge of the window. It now appears as a centered dialog that also shows the track count, total length, and drive, and can be closed with Esc or by clicking the backdrop. (#219)

## [v0.13.3] - 2026-10-05

### 日本語

#### デスクトップ
- **動作の軽量化**: 一時停止中に画面全体が 1 秒に 4 回描き直されていたのを止め、OS のメディア表示の更新も必要なときだけに。ライブラリ操作のたびに走っていたデータベースの確認処理を起動時の 1 回だけにし、一覧・検索・Similar・スマートプレイリスト・エクスポート・バックアップなどの重い処理を画面の描画と別のスレッドで動かすようにして、操作中に画面が固まりにくくした。(#214)

### English

#### Desktop
- **Performance improvements**: stopped the whole UI from re-rendering four times per second while paused, and the OS media display is now updated only when needed. The database check that ran on every library operation now runs once at startup, and heavy work such as listing, search, Similar, smart playlists, export, and backup now runs off the UI thread so the window is less likely to freeze. (#214)

## [v0.13.2] - 2026-10-05

### 日本語

#### デスクトップ
- **CD ドライブの自動検出と前回ドライブの記憶**: CD を入れても自動で検出されなかった問題を修正（Windows ではドライブが `D:` 固定で監視されていた）。接続されている CD ドライブを自動で見つけ、取り込み画面のドライブ欄も選択式に。前回使ったドライブを覚えるようになった。検出バナーの「取り込む」からは、そのドライブのまま取り込み画面が開く。(#212)
- **CD 監視を軽量化**: ディスクの有無だけを軽く確認し、目次を読むのは入れたときの 1 回だけに。ディスクを入れっぱなしでもドライブが回り続けない。画面を最小化しているときや取り込み中は監視を止め、CD の読み取りで画面が固まらないようにした。(#212)

### English

#### Desktop
- **Automatic CD drive detection and remembering the last drive**: fixed inserted CDs not being detected automatically (on Windows the watcher was hard-wired to `D:`). Connected CD drives are now found automatically, the drive field in the import dialog is a selector, and the last used drive is remembered. "Import" on the detection banner opens the import dialog with that drive. (#212)
- **Lighter CD monitoring**: the watcher now only checks whether a disc is present and reads the table of contents once when a disc is inserted, so the drive no longer keeps spinning while a disc stays in. Monitoring pauses while the window is minimized or an import is running, and reading the CD no longer freezes the UI. (#212)

## [v0.13.1] - 2026-10-05

### 日本語

#### デスクトップ
- **CD 取り込み完了後も「リッピング中」の表示が消えない問題を修正**: 取り込みが終わっても進捗カードが「リッピング中 12/12」のまま残り、ログの各トラックの出力先が `undefined` と表示されていた問題を修正。完了時の表示・完了音・トーストが正しく出るように。(#210)

### English

#### Desktop
- **Fixed the CD import status staying at "Ripping" after completion**: after an import finished, the progress card stayed at "Ripping 12/12" and the log showed `undefined` as each track's output path. The completion state, sound, and toast now appear correctly. (#210)

## [v0.13.0] - 2026-10-05

### 日本語

#### デスクトップ
- **技術メタ情報の列**: ビットレート / サンプルレート / ビット深度 / チャンネル数 / ファイルサイズ / コーデック（m4a は ALAC / AAC を判別）を取り込み時に記録し、トラック一覧の列・ソート・Smart Playlist の条件に使えるように。Gig Readiness で低ビットレート（非可逆 256kbps 未満）を警告。既存の曲は設定のバックアップ欄から空欄だけをまとめて読み取れる。iTunes XML エクスポートにも出力。(#194)
- **Key の表記切替と手動上書き**: 設定 → 一般で Key の表記を Camelot / Open Key / Classic から選べるように。Track Info で Key を手動で上書きでき（再解析しても消えない）、検索・Smart Playlist・Similar・Set Lint・ファイルタグの書き戻しに反映される。検索の `key:` / `key:compat:` は `1m` や `F#m` のような Open Key / Classic 表記でも指定できる。(#194, #198)
- **半星レーティング**: ★ を 0.5 刻みで付けられるように（星の左半分クリック、Triage や右クリックメニューでは `Shift+1–5`）。検索 `rating:3.5` や `rating:>=3.5` にも対応。Smart Playlist の rating 条件は半星で比較するようになり、「rating is 3」は 3.5★ に一致しなくなった。(#200)
- **再生キューと再生位置を記憶**: 終了時の再生キュー・曲・再生位置・シャッフル / リピート / 音量を保存し、次回起動時に一時停止状態で復元するように。(#200)
- **出力デバイスの選択**: 設定 → 一般で再生に使うオーディオデバイスを選べるように。再生中に切り替えても曲と位置はそのまま。デバイスが外れたときはシステム既定に切り替えて通知し、「システム既定」選択時は OS の既定デバイスの変更に追従する。(#202)
- **CD 取り込みの進捗表示と完了音**: 取り込み中は画面右下に進捗カード（全体の進捗バー・何曲目か・曲名・読み取り中 / エンコード中）を表示し、右ペインを閉じていても見えるように。完了・失敗時に通知音を鳴らす（設定 → 一般でオフにできる）。(#206)
- **API で編集した曲も整理先へ移動するように**: LAN API（`PATCH /api/tracks`）でメタデータを編集したとき、アプリでの編集と同じく整理先フォルダへの移動とリネームを行うように。CD 取り込みで曲名が無かった曲を API から直すと `Unknown Artist/Unknown Album` に残ったままになる問題を修正。(#204)
- **整理先フォルダの自動検出を修正**: ライブラリに Podcasts などの曲が少しあるだけで、整理先が `iTunes Media\Music` ではなく一つ上の `iTunes Media` と推定され、編集・取り込みした曲がそこへ置かれてしまう問題を修正。(#205)
- **その他の修正**: 曲を削除したときにタグの紐付けも消えるように。`tag:` 検索で大文字・小文字を区別しないように。(#194)

### English

#### Desktop
- **Technical metadata columns**: bitrate / sample rate / bit depth / channels / file size / codec (m4a is identified as ALAC or AAC) are recorded on import and can be used as track list columns, for sorting, and in Smart Playlist conditions. Gig Readiness warns about low bitrate (lossy below 256 kbps). For existing tracks, a button in the Settings backup section reads only the blank fields in bulk. Also written to the iTunes XML export. (#194)
- **Key notation switch and manual override**: choose Camelot / Open Key / Classic for Key notation in Settings → General. Key can be overridden manually in Track Info (and survives re-analysis), and the override is reflected in search, Smart Playlists, Similar, Set Lint, and file tag write-back. Search `key:` / `key:compat:` also accept Open Key / Classic notation such as `1m` or `F#m`. (#194, #198)
- **Half-star ratings**: ratings can be set in 0.5 steps (click the left half of a star; `Shift+1–5` in Triage and the context menu). Search supports `rating:3.5` and `rating:>=3.5`. Smart Playlist rating conditions now compare in half stars, so "rating is 3" no longer matches 3.5★. (#200)
- **Remember the play queue and position**: the play queue, current track, playback position, and shuffle / repeat / volume are saved on exit and restored in a paused state on the next launch. (#200)
- **Output device selection**: choose the audio device used for playback in Settings → General. Switching during playback keeps the current track and position. If a device is unplugged, playback falls back to the system default with a notification, and with "System default" selected it follows changes to the OS default device. (#202)
- **CD import progress and completion sound**: while importing, a progress card at the bottom right (overall progress bar, track number, title, reading / encoding) stays visible even when the right pane is closed. A sound plays on completion or failure (can be turned off in Settings → General). (#206)
- **Tracks edited via the API are moved to the organize folder too**: when metadata is edited through the LAN API (`PATCH /api/tracks`), tracks are now moved and renamed into the organize folder just like edits in the app. Fixes tracks imported from CD without titles staying in `Unknown Artist/Unknown Album` after being fixed via the API. (#204)
- **Fixed automatic detection of the organize folder**: a library with only a few tracks such as Podcasts caused the organize folder to be guessed as the parent `iTunes Media` instead of `iTunes Media\Music`, so edited and imported tracks were placed there. (#205)
- **Other fixes**: deleting a track now also removes its tag associations. `tag:` search is now case-insensitive. (#194)


## [v0.12.0] - 2026-10-01

<!-- [installer-required] -->

### 日本語

#### デスクトップ
- **右ペインを選曲ワークベンチに**: 右ペインの幅をドラッグで変更・記憶できるように（ウィンドウ幅に応じて自動で収まる）。Similar と Crate を上下に並べる Split 表示、Similar から Crate への D&D、Crate 行からの Similar / 次に再生 / 再生 / 削除、キーボード操作（`Ctrl+]` / `Ctrl+1–4` など）に対応。曲を Crate に入れたり基準曲を変えたりしても勝手にタブが切り替わらなくなり、代わりに Crate タブの件数バッジと Similar タブの基準設定ドットで状態が分かる。(#133, #176, #179)
- **Similar Digging**: Similar の基準曲を Back / Forward で行き来できる履歴とパンくず、候補ごとに「なぜ似ているか」を示す理由チップ（Key / BPM / Energy / Harmonic / 距離）、掘り用フィルタ（BPM 許容幅・Energy 近似・Crate 済み除外・同一アーティスト除外・★★★ 以上）を追加。フィルタ設定は再起動後も残る。(#135, #179)
- **Audition Mode とプレビュー再生**: `A` で波形を強調し 25/50/75% マーカーへキーボードでジャンプできる試聴モードを追加。Similar / Crate からのプレビュー再生は再生回数・最終再生日・Recently Played に記録されず、`Esc` で元の曲・再生位置へ戻る。プレーヤーバーの AUDITION / PREVIEW 表示をクリックしても解除でき、ツールバーの `?` ボタンからショートカット一覧を開ける。(#134, #179)
- **Inbox / Triage Mode**: サイドバーに「Inbox」を追加し、最近追加・未評価・あとで の曲をまとめて処理できるように。Triage Mode では 1 曲ずつ、レーティング（`1–5`）/ Crate（`C`）/ 完了（`D`）/ あとで（`S`）をキーボードだけで振り分けられる。取り込み完了時のトーストから Inbox へ移動できる。(#136)
- **Set Workspace**: Crate をセット作りの作業場として拡張。セット名・目標尺・メモ、Anchor（固定 / オープニング / ピーク / クロージング）と Section 区切り、BPM / Energy の流れ（Arc）の可視化、無視もできる注意点チェック（Set Lint）、Anchor と Section を崩さずに曲順を整える smooth に対応。(#137)
- **Gig Readiness とスナップショット**: セットやプレイリストが本番に出せる状態か（ファイル欠落・未解析・重複・尺・エクスポート）を 1 画面で確認し、解析 / 欠落表示 / 同期準備などの修復操作へそのまま進めるように。本番前の状態を Gig Snapshot として保存・一覧・削除できる。(#139)
- **Set History**: 実際にかけたセットの履歴を保存・閲覧できるように。M3U / CSV から取り込んでライブラリの曲と自動照合し、見つからない曲は手動で紐付け可能。Crate への読み込みや、Gig Snapshot と比べた「予定と実際」の差分表示にも対応。(#140)
- **ジャンルと独立したタグ**: `mood:dreamy` のような名前空間つきタグや自由タグを、ジャンルとは別に曲へ付けられるように。Track Info のチップ UI で編集でき、複数曲の一括編集では共通タグの表示と追加に対応。検索では `tag:mood:dreamy` で絞り込める。LAN API からも利用可能。(#141)
- **検索構文の拡張とプレイリスト内検索**: `artist:` `album:` `albumartist:` `genre:` `comment:` `year:`（範囲指定可）`rating:` `analyzed:yes|no` と、Camelot で相性の良いキーに絞る `key:compat:8A` を追加（引用符で空白を含む値も指定可能）。プレイリスト表示中は、そのプレイリストの中だけを検索するかライブラリ全体を検索するかを切り替えられる。(#188)
- **プレイリストの並べ替えと D&D 追加**: 通常プレイリストは「Playlist Order」順で表示され、行のドラッグ（複数選択可）や `Alt+↑/↓` で曲順を並べ替えられるように。曲をサイドバーのプレイリストや Crate へドラッグして追加することもできる。(#184)
- **フォルダの再帰取り込み**: ツールバーの「Add Folder」やフォルダの D&D で、サブフォルダを含めた音源をまとめて取り込めるように。取り込み済みの曲はスキップし、進捗と結果（追加 / スキップ / 失敗）を表示する。(#186)
- **ライブラリからの削除と Finder / エクスプローラで表示**: 右クリックメニューに「Finder / エクスプローラで表示」と「ライブラリから削除…」を追加。削除はプレイリストや解析結果などの関連データもまとめて消し、再生キューからも外す。ファイル自体の削除は、整理先フォルダ配下の曲に限って選べる。(#185)
- **ライブラリのバックアップと復元**: 設定に「ライブラリのバックアップ」を追加し、今すぐバックアップ / バックアップから復元 / 整合性チェック / 最適化を実行できるように。XML 自動エクスポートのタイミングで自動バックアップも行う（既定 ON、最新 5 件を保持）。(#187)
- **タグの書き戻しを常時実行し、BPM / Key も書き出すように**: 曲情報の編集内容は、整理先フォルダを設定していなくても音源ファイルのタグへ書き戻されるように。あわせて BPM と Key（InitialKey、`Am` / `F#m` 形式）もファイルタグへ書き出し、他の DJ ソフトから参照できるようにした。(#183)
- **ウィンドウと表示状態を記憶**: ウィンドウの位置・サイズに加え、表示モード・選択中のプレイリスト・タグフィルタ・Set ツールの開閉を再起動後も復元。ソートは Library / Inbox / Recent / Albums / Artists / 各プレイリストごとに個別に記憶されるように。(#189)
- **Artists / Albums 表示の改善**: Artists 表示をサーバ側集約と仮想スクロールに作り直し、大規模ライブラリでも軽快に。アーティスト → アルバム → 曲と辿れ、曲数・アルバム数でのソートにも対応。Albums 表示は検索結果やプレイリストでも指定のソートどおりに並ぶよう修正し、ソート中の値（年 / 追加日 / レーティング / 再生回数）をカードに表示。(#180, #190)
- **シャッフル / リピートの表示ずれを修正**: 切替が再生エンジンに反映されてから表示を更新するようにし、Up Next の順序と食い違わないように。リモコン操作など外部からの変更（シャッフル / リピート / 音量）も画面に反映される。(#182)
- **狭いウィンドウでのレイアウト改善**: ツールバーは幅が足りないとき操作を `⋯` メニューにまとめ、検索欄の幅を確保。プレーヤーバー右側が切れる問題、ダイアログが長いと操作ボタンがスクロールしないと押せない問題を修正し、完了メッセージは数秒で自動的に消えるように。最小ウィンドウ幅は 1024px に変更。(#176, #177, #178, #179)
- **LAN Web Player のキーボード操作**: ブラウザ版プレーヤーに、Space で再生 / 一時停止・`J`/`K` で前後・`S`/`R` でシャッフル / リピート・`/` で検索などのショートカット（`?` で一覧）を追加。「この端末」で再生するときもシャッフル / リピート / 音量を操作・記憶できるようになり、OS のメディアキーやロック画面にも対応。PC 再生時のシーク位置のずれも修正。(#144)

#### モバイル（OTA 配信）
- **オフラインでも整理できるように**: 曲の長押しや Now Playing から、レーティング・タグ・「あとで聴く」を数タップで付けられるように。圏外でも変更は保存され、再接続時に母艦へ反映される。母艦側でも同じ曲のレーティングが変わっていた場合は黙って上書きせず、設定画面で未同期の件数と衝突を確認し、どちらを採るか選べる。(#142)
- **シャッフルの挙動をデスクトップと統一**: シャッフルをオンにしても再生済みの曲順は保たれ、前の曲へ戻る操作もシャッフル後の順で辿れるように。全曲リピート時は一巡ごとに並びを変え、Up Next の表示と並べ替えも実際の再生順と一致。シャッフル / リピートの設定はアプリ再起動後も記憶される。(#181)

#### TV（OTA 配信）
- **シャッフルの挙動をデスクトップと統一**: モバイルと同じく、シャッフルの曲順がデスクトップと同じ規則になり、シャッフル / リピートの設定がアプリ再起動後も記憶されるように。(#181)

#### ドキュメント
- **使い方ガイドを v0.12.0 の機能に合わせて更新**: 検索構文、プレイリストの並べ替え、フォルダ取り込み、ライブラリからの削除、バックアップ、Audition / Set Workspace / Gig Readiness / Inbox / Similar Digging などを日本語・英語・繁體中文で追記。(#191)

### English

#### Desktop
- **Right pane becomes a track-selection workbench**: the right pane can be resized by dragging and remembers its width (automatically fitting the window). Adds a Split view with Similar above Crate, drag & drop from Similar into the Crate, Similar / Play Next / Play / Remove actions on Crate rows, and keyboard control (`Ctrl+]`, `Ctrl+1–4`, etc.). Adding to the Crate or changing the similarity base no longer switches tabs on you; instead the Crate tab shows a count badge and the Similar tab shows a dot when a base is set. (#133, #176, #179)
- **Similar Digging**: Back / Forward history with breadcrumbs for the Similar base track, reason chips on each candidate explaining why it matches (Key / BPM / Energy / Harmonic / distance), and digging filters (BPM tolerance, close energy, exclude Crate tracks, exclude same artist, ★★★ and up). Filter settings persist across restarts. (#135, #179)
- **Audition Mode and preview playback**: press `A` for an audition mode that emphasizes the waveform and lets you jump to 25/50/75% markers from the keyboard. Previews started from Similar / Crate don't count toward play count, last played, or Recently Played, and `Esc` returns to the original track and position. Clicking the AUDITION / PREVIEW badge in the player bar also exits, and a `?` toolbar button opens the shortcut list. (#134, #179)
- **Inbox / Triage Mode**: a new sidebar "Inbox" gathers recently added, unrated, and later tracks to work through. Triage Mode focuses one track at a time so you can rate (`1–5`), send to Crate (`C`), mark done (`D`), or defer (`S`) entirely from the keyboard. The import-complete toast links straight to the Inbox. (#136)
- **Set Workspace**: the Crate now doubles as a set-building workspace, with set title, target length and notes; Anchors (lock / opening / peak / closing) and Section boundaries; a BPM / Energy arc visualization; non-blocking set lint hints; and a smooth ordering that respects Anchors and Sections. (#137)
- **Gig Readiness and snapshots**: check on one screen whether a set or playlist is ready to play out (missing files, unanalyzed tracks, duplicates, length, export), with direct fix-up actions such as analyze, show missing, or prepare sync. Save, list, and delete Gig Snapshots of the pre-gig state. (#139)
- **Set History**: save and browse the sets you actually played. Import from M3U / CSV with automatic matching against your library, bind unmatched tracks manually, load a set into the Crate, and compare planned vs. played against a Gig Snapshot. (#140)
- **Tags independent of genre**: attach namespaced tags such as `mood:dreamy`, or free-form tags, to tracks separately from genre. Edit them as chips in Track Info, including multi-track editing that shows shared tags and merges additions; filter with `tag:mood:dreamy` in search. Also available through the LAN API. (#141)
- **Richer search syntax and in-playlist search**: adds `artist:` `album:` `albumartist:` `genre:` `comment:` `year:` (ranges supported) `rating:` `analyzed:yes|no`, plus `key:compat:8A` to narrow to harmonically compatible Camelot keys; quoted values may contain spaces. While viewing a playlist you can switch between searching within that playlist and searching the whole library. (#188)
- **Playlist reordering and drag-to-add**: regular playlists now display in "Playlist Order", and you can reorder tracks by dragging rows (multi-selection supported) or with `Alt+↑/↓`. Tracks can also be dragged onto a playlist in the sidebar or into the Crate to add them. (#184)
- **Recursive folder import**: "Add Folder" in the toolbar, or dropping a folder onto the window, imports audio from the folder and all its subfolders. Already-imported tracks are skipped, with progress and a summary of imported / skipped / failed. (#186)
- **Remove from library and reveal in Finder / Explorer**: the context menu gains "Show in Finder / Explorer" and "Remove from Library…". Removal also clears related data such as playlist entries and analysis results and drops the tracks from the play queue; deleting the files themselves is offered only for tracks inside your organize folder. (#185)
- **Library backup and restore**: a new "Library backup" section in Settings offers back up now, restore from backup, integrity check, and optimize. An automatic backup runs alongside the XML auto-export (on by default, keeping the latest 5). (#187)
- **Tag writeback always on, now including BPM / Key**: track edits are written back to the audio file's tags even when no organize folder is configured. BPM and Key (InitialKey, in `Am` / `F#m` form) are now written to file tags too, so other DJ software can read them. (#183)
- **Window and view state remembered**: window position and size, plus the view mode, selected playlist, tag filter, and Set tools panel state, are restored after a restart. Sorting is now remembered separately for Library / Inbox / Recent / Albums / Artists and each playlist. (#189)
- **Better Artists / Albums views**: the Artists view is rebuilt on server-side aggregation with virtual scrolling, staying responsive on large libraries; drill down artist → album → track, and sort by track or album count. The Albums view now honors the chosen sort in search results and playlists too, and shows the sort value (year / date added / rating / play count) on each card. (#180, #190)
- **Fixed shuffle / repeat getting out of sync**: toggles now update the UI only after the playback engine applies them, so Up Next order always matches. Changes made elsewhere, such as from a remote (shuffle / repeat / volume), are reflected on screen. (#182)
- **Layout fixes for narrow windows**: the toolbar folds its actions into a `⋯` menu when space runs out, keeping the search box usable. Fixed the right side of the player bar being clipped and dialog buttons scrolling out of reach on long dialogs; completion messages now clear themselves after a few seconds. The minimum window width is now 1024px. (#176, #177, #178, #179)
- **Keyboard control for the LAN Web Player**: the browser player gains shortcuts — Space to play / pause, `J`/`K` for previous / next, `S`/`R` for shuffle / repeat, `/` to search, and more (`?` lists them). Shuffle / repeat / volume can now be controlled and are remembered when playing on "this device", and OS media keys and the lock screen are supported. Also fixes seeking landing in the wrong place when playing on the PC. (#144)

#### Mobile (OTA)
- **Triage on the go, even offline**: set ratings, tags, and "listen later" in a few taps from a track's long-press menu or Now Playing. Changes are kept while offline and sent to the mothership on reconnect. If the same track's rating also changed on the mothership, it isn't silently overwritten — Settings shows pending changes and conflicts and lets you pick which value to keep. (#142)
- **Shuffle now behaves like the desktop**: turning shuffle on keeps the already-played order, and going back follows the shuffled order. With repeat-all, the order is reshuffled on each pass, and Up Next (including reordering) matches the actual playback order. Shuffle / repeat settings are remembered across app restarts. (#181)

#### TV (OTA)
- **Shuffle now behaves like the desktop**: as on mobile, shuffle order follows the same rules as the desktop, and shuffle / repeat settings are remembered across app restarts. (#181)

#### Docs
- **User guide updated for v0.12.0**: covers the search syntax, playlist reordering, folder import, removing from the library, backups, and Audition / Set Workspace / Gig Readiness / Inbox / Similar Digging, in Japanese, English, and Traditional Chinese. (#191)

## [v0.11.1] - 2026-08-10

### 日本語

#### デスクトップ
- **起動直後にアプリが無応答になる不具合を修正**: v0.11.0 で導入した persistent_id マイグレーションが、インデックスを張る前に全曲を総当たりで突き合わせていたため、起動時のメインスレッドがライブラリの規模に応じて長時間ブロックされていた (36,612 曲の実ライブラリで 5 分 51 秒)。待ちきれず終了するとマイグレーションが確定しないため、次回起動でも同じ待ちが最初から再発する状態だった。検出処理を集約クエリに置き換え、補助インデックスを先に作るようにして、同じライブラリで 0.22 秒に短縮。マイグレーション完了後の起動は、インデックスの有無を確認するだけでスキップする。あわせて persistent_id 生成の再試行に上限を設け、マイグレーションの開始・完了を crateforge.log に記録するようにした。 (#143)

### English

#### Desktop
- **Fixed the app hanging right after startup**: The persistent_id migration introduced in v0.11.0 cross-checked every track before creating any index, blocking the startup main thread for minutes on larger libraries (5m51s on a real 36,612-track library). Quitting before it finished left the migration uncommitted, so the next launch started the same wait all over again. Detection is now an aggregate query with a helper index created up front, cutting the same library to 0.22s, and startups after the migration completes skip it entirely by checking for the indexes. Also added a retry cap to persistent_id generation, and migration start/finish is now recorded in crateforge.log. (#143)

## [v0.11.0] - 2026-08-08

### 日本語

#### デスクトップ
- **フェデレーション同期（母艦＋持ち出し）を導入**: 母艦の crateforge からプレイリスト単位でライブラリのサブセットを取り寄せ、持ち出し PC 単体で完結するライブラリを作れる「サーバーから取り寄せ」を追加。ペアリング承認・サイズ見積り・進捗表示つきで、音源はオリジナルをダウンロード（中断時レジューム対応）、BPM/Key などの解析結果は再計算せずそのまま転送。(#104, #116)
- **母艦への書き戻し**: 持ち出し先で編集したレーティング・メタデータ・プレイリストを 3-way マージで母艦へ反映。衝突はフィールド単位でどちらの値を採るか選べる確認画面つき。デバイスごとに書き戻し許可（sync 権限）を承認時に選択可能。(#107, #116)
- **同期の継続運用（再同期・エビクション・容量管理）**: 同期の管理ビューを追加。プレイリストの母艦追従（follow）再同期、選択解除時の安全なファイル削除（エビクション。編集済み・他プレイリスト参照中の曲は保護）、同期セットごとの容量表示に対応。(#112, #116)
- **逆方向 push（母艦へ送る）**: 持ち出し先で入手した曲を音源ごと母艦へアップロードし、母艦に無い解析結果も一括供給できる「母艦へ送る」を追加。送った曲は以後通常の同期対象になる。(#113, #116)
- **XML インポートを保護付きマージへ刷新**: persistent_id を曲・プレイリストの同一性キーとして確立し、従来の全削除方式を廃止。レーティング・再生回数などアプリ管理の情報がインポートで消えなくなり、XML に無いローカル専用の曲・プレイリストにも干渉しない。(#103)

#### モバイル（OTA 配信）
- **オフライン・ピン留めプレイリスト**: プレイリストをピン留めしてまとめてダウンロードし、圏外でも再生できるように。再接続時はサーバーと差分同期（追加曲を自動ダウンロード・外れた曲は他のピンと共有していなければ削除）。ダウンロード画面にプレイリストごとの容量表示を追加。(#114, #116)

### English

#### Desktop
- **Federation sync (mothership + roaming) introduced**: "Fetch from server" pulls a per-playlist subset of the mothership's library onto a roaming PC as a fully self-contained library. Includes pairing approval, size estimates, and progress UI; audio is downloaded as original files (with resume on interruption), and analysis results (BPM/key etc.) are transferred as-is without re-computation. (#104, #116)
- **Writeback to the mothership**: ratings, metadata, and playlist edits made on the roaming PC are merged back into the mothership via 3-way merge, with a review screen that lets you resolve conflicts field by field. Each device can be granted writeback (sync) permission at approval time. (#107, #116)
- **Ongoing sync operations (resync / eviction / capacity)**: a new sync management view supports follow-mode resync of playlists, safe file eviction when deselecting (edited tracks and tracks referenced by other playlists are protected), and per-selection capacity display. (#112, #116)
- **Reverse push ("Send to mothership")**: upload tracks acquired on the road — audio files included — to the mothership, and supply analysis results the mothership lacks. Pushed tracks become part of normal sync afterwards. (#113, #116)
- **XML import rebuilt as a protected merge**: persistent_id is now the identity key for tracks and playlists, replacing the wipe-and-reimport approach. App-owned data (ratings, play counts, etc.) survives imports, and local-only tracks/playlists absent from the XML are left untouched. (#103)

#### Mobile (OTA)
- **Offline pinned playlists**: pin a playlist to download it in bulk and play it without a connection. On reconnect, pinned playlists diff-sync against the server (new tracks auto-download; removed tracks are deleted unless shared with another pin). The downloads screen now shows per-playlist storage usage. (#114, #116)

## [v0.10.0] - 2026-06-29

### 日本語

#### デスクトップ
- **アルバム表示をサーバ集約に刷新**: コンピレーションを束ねて表示、アルバム粒度のソート、および1曲1カードの Tracks ビュー（アート壁）を追加。(#94)
- **アートワーク設定・削除と WebP 対応**: Track Info からアートワークを貼付・ファイル選択・削除でき、WebP 画像もそのまま取り込み可能に。差し替えが効かなかった m4a 等の不具合も修正。(#85)
- **右クリックメニューを刷新**: アプリ全域でブラウザのデフォルトメニューを抑止し、サイドバー空白エリアへの右クリックで新規プレイリスト/フォルダ/スマートプレイリストを作成できるカスタムメニューを追加。(#90)
- **CD リッピングの大幅強化**: ALAC を既定フォーマットに変更、バックグラウンドで取り込み進捗を表示、CD 挿入を自動検出、organize 連携時は取り込み先を自動配置・記憶。(#87)
- **VA コンピを Compilations フォルダへ自動整理**: organize 時にオムニバスアルバムが正しく `Compilations/` へ振り分けられるように修正。取り込み中断時の一時ファイルも確実に削除。(#91)
- **ライブラリ保存の堅牢化**: XML 自動保存を atomic write（書き込み中断でも既存ファイルを破損しない）に変更し、保存間隔を 3 秒デバウンスに短縮。(#87)
- **mDNS 広告名をホスト名に変更**: LAN 上の他デバイスから母艦の識別名がより明確に。(#86)

#### モバイル（フルビルド）
- **接続フローの改善**: 発見デバイス一覧からホストを選んだ際に、承認フロー（ペアリング）へ自動遷移するように。(#86)
- **adaptive icon の余白調整**。(#86)

#### TV（OTA 配信）
- **ライブラリ各画面を刷新**: albums / artists / songs / playlists / search の行 UI を作り直し、各曲・アルバム・アーティストから直接再生できる導線を追加。(#86)
- **プレイヤーを強化**: Now Playing を全画面表示に作り直し、他の画面でも再生中が分かる持続的 now-playing バーを追加。フォントサイズも調整。(#86)

### English

#### Desktop
- **Album view overhaul**: compilations are now grouped under a single album card; sorting is album-granular; a new Tracks view ("art wall") shows one card per track for BPM/key/energy browsing. (#94)
- **Artwork set / delete + WebP input**: in Track Info, paste, load from file, or delete artwork; WebP images are accepted and converted to JPEG automatically. Also fixes replace/delete failures on m4a and similar formats. (#85)
- **Context menu overhaul**: suppresses the browser's default context menu across the whole app; right-clicking blank space in the sidebar now shows a custom menu to create a new playlist, folder, or smart playlist. (#90)
- **Major CD ripping improvements**: ALAC is now the default format; ripping runs in the background with a persistent progress bar; inserted CDs are auto-detected; when organize is enabled the destination is chosen and remembered automatically. (#87)
- **VA compilations now sorted to Compilations folder**: "Various Artists" albums are correctly routed to `Compilations/` during organize; temporary files are always cleaned up on abort. (#91)
- **Hardened library auto-save**: XML writes are now atomic (no corruption on interrupt) and debounced to 3 seconds. (#87)
- **mDNS advertisement now uses hostname**: the desktop's LAN display name is now the machine hostname for easier identification. (#86)

#### Mobile (full build)
- **Improved connection flow**: selecting a discovered host now automatically enters the pairing approval flow. (#86)
- **Adaptive icon padding adjustment**. (#86)

#### TV (OTA)
- **Library screens rebuilt**: albums / artists / songs / playlists / search row UIs are redesigned with direct play actions on each item. (#86)
- **Player enhancements**: Now Playing is redesigned as a full-screen view; a persistent now-playing bar appears on all other screens; font size tweaked. (#86)

## [v0.9.0] - 2026-06-26

### 日本語

#### デスクトップ
- **LAN クライアントのプッシュ承認**：TV/スマホが接続を要求するとデスクトップにポップアップが出て、確認コードを目視確認してワンクリックで承認できる（手入力不要）。
- **ペアリング済みデバイスの管理**：設定に接続済み端末の一覧と個別解除を追加。承認のたびに端末ごとの個別トークンを発行（従来の共有トークンとも互換）。
- **mDNS で LAN に自動公開**：LAN 公開時にデスクトップを `_crateforge._tcp` で広告し、クライアントから自動発見できるように。

#### モバイル（OTA 配信）
- **似た曲でラジオ再生**：曲の長押し、またはプレイヤーの類似曲セクションから、その曲＋似た曲をまとめて即プレイリスト再生。
- **曲の長押しメニューを拡充**：似た曲でラジオ / 次に再生 / アーティストを見る / アルバムを保存（全画面で統一）。
- **「アルバムなし」の曲をまとめて表示**：アーティスト画面で、アルバム情報のない曲を「アルバムなし」グループ（末尾）として表示・再生できるように。

#### モバイル・TV（フルビルド）
- **mDNS で母艦を自動発見**：LAN 上の crateforge デスクトップを自動検出して一覧から選べるように（手入力IP / QR はフォールバックとして継続）。
- **接続時のプッシュ承認**：接続要求時に端末名をデスクトップへ送り、ワンクリック承認に対応。

#### TV（フルビルド）
- **左サイドナビUIに刷新**：songs / albums / artists / playlists / search のサイドナビ構成に。
- **再生ウィジェット連動**：ロック画面 / 通知から再生コントロール（メディアセッション）。
- **アプリ一覧にアイコン表示**：Android TV の leanback ランチャーにアイコン（バナー）を表示。
- **IP入力の全角IME対策**：Android TV の全角IMEで IP:port が壊れる問題を修正。

### English

#### Desktop
- **Push approval for LAN clients**: when a TV/phone requests a connection, a popup appears on the desktop — confirm the matching code and approve with one click (no manual entry).
- **Paired device management**: Settings now lists connected devices with per-device revoke; each approval issues a per-device token (backward compatible with the shared token).
- **mDNS advertisement**: the desktop advertises itself as `_crateforge._tcp` on the LAN when exposed, so clients can auto-discover it.

#### Mobile (OTA)
- **Similar-track radio**: instantly play a track plus its similar tracks as a queue — from the track long-press menu or the player's "similar tracks" section.
- **Richer track long-press menu**: radio / play next / view artist / save album (consistent across screens).
- **"No album" grouping**: tracks without album info are grouped as "アルバムなし" (at the end) on the artist screen, browsable and playable.

#### Mobile / TV (full build)
- **mDNS auto-discovery**: discover crateforge desktops on the LAN and pick from a list (manual IP / QR remain as fallback).
- **Push approval on connect**: send the device name to the desktop on connect for one-click approval.

#### TV (full build)
- **New left side-nav UI**, media session integration (lock screen / notification controls), and an app-list icon on the Android TV leanback launcher.
- **Fixed full-width IME issue** that broke IP:port entry on Android TV.

## [v0.8.10] - 2026-06-24

### 日本語

#### デスクトップ
- **レイアウト崩れの修正**：設定や曲情報などのモーダルが内容に引っ張られて横に広がり、はみ出し・横スクロールしていた問題を修正。長いパスやジャンルタグでの崩れも防止。
- **アートワークの切替を Columns に統合**：重複していたツールバーの「Artwork」ボタンを廃止（表示は「Columns」内で切替）。
- **並び順の改善**：アルバムアーティスト / アルバム / アーティストで並べたとき、同じアルバム内をトラック番号順（ディスク→トラック→曲名）で表示。
- **ジャンルの一括編集を修正**：複数曲をまとめて編集したとき、追加のつもりが全曲上書きになっていた問題を修正（複数選択時は追加/削除のみ反映）。ジャンルタグをドラッグで並べ替え可能に。

#### モバイル
- **レーティングの設定**：プレイヤー画面で ★ をタップしてレートを付けられるように。
- **クラッシュ修正**：「アルバムなし」の曲のまとまりを開くとクラッシュする問題を修正。
- **ミニプレイヤーを常時表示**：アーティスト/アルバムなどの画面でも下部に再生中バーが出るように。
- **下部の余白調整**：設定などで再生中に項目がミニプレイヤーに隠れないように。

### English

#### Desktop
- **Layout fixes**: modals (settings, track info, etc.) no longer stretch to their content and overflow with a horizontal scrollbar; also hardened against long paths / genre tags.
- **Artwork toggle merged into Columns**: removed the duplicate toolbar "Artwork" button (toggle lives in the Columns popover).
- **Better sorting**: when sorting by album artist / album / artist, tracks within an album are ordered by disc → track number → name.
- **Fixed bulk genre edit**: editing multiple tracks at once overwrote every track's genre instead of adding; multi-select now applies adds/removes only. Genre tags can be reordered by drag.

#### Mobile
- **Set ratings**: tap the ★ on the player screen to rate a track.
- **Crash fix**: opening the "no album" group of tracks no longer crashes.
- **Persistent mini-player**: the now-playing bar now shows on artist/album and other screens.
- **Bottom padding**: items are no longer hidden behind the mini-player during playback (settings, etc.).

## [v0.8.9] - 2026-06-23

### 日本語

#### デスクトップ
- **曲一覧の列ずれを修正**：列ヘッダーにだけ件数表示が入っていたため、ヘッダーと本体行で列（ALBUM 以降）の位置がずれていた問題を修正。選択件数はツールバーに移設（`Search · N · M selected`）。

### English

#### Desktop
- **Fixed misaligned track-list columns**: the column header included a count label that the body rows didn't, shifting the header and body columns (ALBUM onward) out of alignment. The selection count moved to the toolbar (`Search · N · M selected`).

## [v0.8.8] - 2026-06-23

### 日本語

#### デスクトップ
- **一部の `.m4a` が再生できずクラッシュする不具合を修正**：ドラッグ&ドロップで追加した曲などで「`decoder crashed`」となり再生できなかった問題を解消（`rodio` を 0.22 に更新し、ギャップレス初期化中の seek 失敗による内部 panic を回避）。

### English

#### Desktop
- **Fixed a crash where some `.m4a` files failed to play**: resolved "`decoder crashed`" on certain tracks (e.g. drag-and-dropped files) by upgrading `rodio` to 0.22 and avoiding the internal panic caused by a failed seek during gapless initialization.

## [v0.8.7] - 2026-06-23

### 日本語

#### デスクトップ
- **圧縮ダウンロード/配信の逐次ストリーミング化**：AAC 変換配信を全件バッファから逐次ストリーミングへ変更。長尺曲でモバイルのオフライン保存が失敗（read timeout）していた問題を解消。
- **空コンソール窓の抑止**：`ffmpeg` / `flac` / `lame` / `cdparanoia` の起動時に Windows で空のターミナルが出ていたのを抑止。
- **`/api/artists` 追加**：アーティスト一覧をサーバ側で集計して返すエンドポイントと、曲一覧の artist / albumArtist 絞り込みを追加。
- **API サーバのポート起動を堅牢化**：既定ポートが Windows の予約範囲や使用中で bind できない場合に代替ポートへ自動フォールバック。状態・QR は実際に待ち受けているポートを表示。

#### モバイル
- **再生エラーの自動回避**：端末が再生できない形式での "Source error" 時に AAC へ自動フォールバックして再生。
- **圧縮ダウンロードの保存形式を修正**：保存後に再生できなかった不具合を修正（`.aac` で保存）。
- **アーティスト表示の高速化**：サーバ集計＋キャッシュ即時表示（裏で再取得）で待ち時間を短縮。

### English

#### Desktop
- **Streamed compressed download/serving**: AAC transcoding is now streamed instead of fully buffered, fixing offline-save failures (read timeout) on longer tracks from mobile.
- **No more empty console window**: suppressed the empty terminal window on Windows when launching `ffmpeg` / `flac` / `lame` / `cdparanoia`.
- **`/api/artists` endpoint**: server-side aggregated artist list, plus artist / albumArtist filters for the tracks list.
- **Robust API server port binding**: automatically falls back to an alternate port when the default port is reserved by Windows or already in use; status and QR now reflect the actually bound port.

#### Mobile
- **Automatic playback fallback**: on a "Source error" for formats the device can't decode, playback now falls back to AAC automatically.
- **Fixed compressed download format**: fixes downloads that could not be played back after saving (now saved as `.aac`).
- **Faster artist browsing**: server-side aggregation plus instant cache display (revalidating in the background) shortens wait time.

## [v0.8.6] - 2026-06-23

### 日本語

#### デスクトップ
- **ドラッグ&ドロップ取り込み**：エクスプローラーから曲ファイルをウィンドウにドロップしてライブラリへ追加（#70）。
- **アルバム / カバービューのアコーディオン化**：同時に開くのは 1 つだけにして見通しを改善（#68）。
- **検索の高速化**：fold 済みの `search_text` 列を使って検索を高速化。

#### モバイル
- **アーティスト起点の導線**：アーティストからアルバムを辿る導線と、アルバムの並び順を追加（#69）。
- **再生失敗の可視化**：再生失敗を通知して自動スキップし、stream 失敗をログに記録（#67）。

#### ドキュメント
- **使い方ドキュメントの是正・多言語化**：実装と突き合わせて事実誤りを修正し、英語・繁體中文を全ページ翻訳。実装との乖離を機械検出するドリフトチェック（`check-docs`）を CI に追加（#72）。

### English

#### Desktop
- **Drag & drop import**: drop audio files from the file explorer onto the window to add them to the library (#70).
- **Accordion album / cover view**: only one album expands at a time for a cleaner view (#68).
- **Faster search**: search now uses a pre-folded `search_text` column.

#### Mobile
- **Artist-centric navigation**: navigate from an artist to their albums, with album ordering (#69).
- **Playback failure visibility**: failed playback is surfaced via a notification and auto-skip, and stream failures are logged (#67).

#### Docs
- **Docs fact-check & localization**: corrected factual errors against the implementation and fully translated the English / Traditional Chinese pages; added a drift check (`check-docs`) to CI that mechanically detects docs/implementation mismatches (#72).

## [v0.8.5] - 2026-06-22

### 日本語

#### ドキュメント
- **使い方ドキュメントサイトを新設**：Astro + Starlight 製のドキュメント（日本語＋英語＋繁體中文）を
  GitHub Pages の `/docs/` に追加（インストール／ライブラリ取り込み／再生・キュー・Crate／
  スマートプレイリスト／表示カスタマイズ・ショートカット／DJ 解析／API サーバー・ペアリング／
  モバイル／変換）。LP のナビから「ドキュメント」で辿れます。※英語・繁體中文は順次翻訳。
- UX「気が利く化」バックログ（`docs/ux-polish-backlog.md`）を、出荷バージョン対応付きの実施記録へ整理。

### English

#### Docs
- **New usage documentation site**: an Astro + Starlight docs site (Japanese + English + Traditional
  Chinese) is now published under `/docs/` on GitHub Pages (install / library import / playback, queue
  & crate / smart playlists / customization & shortcuts / DJ analysis / API server & pairing / mobile /
  convert), reachable from the landing page's "Docs" nav. English/zh-TW translations to follow.
- Reorganized the UX-polish backlog (`docs/ux-polish-backlog.md`) into a shipped-status record.

## [v0.8.4] - 2026-06-22

### 日本語

#### 修正
- **アルバムを開いた時の曲順を正す**：ディスク番号→トラック番号順で並べるように（従来は名前順になっていた）。デスクトップのアルバム表示とモバイルのオンライン取得の両方を修正。(#65)
- **左上のアイコンを正規アプリアイコンに**：サイドバー上部のロゴが汎用アイコンだったのを、アプリの正規アイコンに差し替え。(#59)

#### 追加
- **iPad 等のリモコン Web UI を強化**：内蔵 API サーバーが配信するリモコン（`http://PC-IP:PORT/`）に音量スライダー・シャッフル・リピートのトグルを追加。`/api/remote/state` が音量/シャッフル/リピートも返すように。(#13)
- **曲メタデータ書き込み API の拡張**：`PATCH /api/tracks/{id}` の composer/comments を実ファイルのタグにも反映（従来は DB だけ）。`disabled`/`playCount`/`skipCount`（DB のみ）を追加。複数曲一括の `PATCH /api/tracks`（`{trackIds, edit}`）を新設。(#41)

#### 改善
- **再生失敗の可視化**：曲の再生に失敗したらトーストで通知し、失敗内容（ファイル不在・デコード失敗・デコーダのクラッシュ）をログ（crateforge.log）に記録するように。どの曲がなぜ再生できないか把握しやすく。(#67) ※非対応形式（WMA/.m4p 等）の ffmpeg フォールバックは別途対応予定。

#### モバイル（OTA 配信）
- アルバムを開いた時の曲順をディスク番号→トラック番号順に修正（オンライン時）。(#65)

### English

#### Fixed
- **Correct album track order**: tracks now sort by disc number → track number (previously alphabetical). Fixed on both desktop album view and mobile online fetch. (#65)
- **Real app icon in the top-left**: the sidebar logo now uses the app's real icon instead of a generic one. (#59)

#### Added
- **Richer remote web UI (for iPad etc.)**: the built-in server's remote (`http://PC-IP:PORT/`) gains a volume slider and shuffle/repeat toggles; `/api/remote/state` now also reports volume/shuffle/repeat. (#13)
- **Expanded track-metadata write API**: `PATCH /api/tracks/{id}` now writes composer/comments to the actual file tags (was DB-only); added `disabled`/`playCount`/`skipCount` (DB-only); added bulk `PATCH /api/tracks` (`{trackIds, edit}`). (#41)

#### Improved
- **Playback-failure visibility**: a failed track now shows a toast and logs the reason (missing file / decode failure / decoder crash) to crateforge.log, making it clear which track failed and why. (#67) An ffmpeg fallback for unsupported formats (WMA/.m4p) is planned separately.

#### Mobile (OTA)
- Fixed album track order to disc → track number when online. (#65)

## [v0.8.3] - 2026-06-22

### 日本語

#### 改善
- **内蔵 API サーバーの再起動を堅牢化**：サーバーの停止が確実に完了してから再起動するようにし（停止処理を同期化＋最大3秒で強制終了）、bind 時に `SO_REUSEADDR`/`SO_REUSEPORT` を設定。「前のサーバーが落ち切らずに起動できない（address in use）」を解消。
- **アートワークのサーバー側リサイズ＋webp/jpeg 配信**：`GET /api/tracks/{id}/artwork` が `?size=&format=webp|jpeg` に対応（純 Rust の webp エンコード、C ライブラリ不要）。モバイルのオフライン用に軽量なサムネを返せるように（巨大サイズ指定は安全上限でクランプ）。指定が無ければ従来どおり原本を返す（後方互換）。

#### モバイル（OTA 配信）
- **オフラインでもアートワークが出る**：曲のダウンロード時にアルバムアートを webp でローカル保存（アルバム単位で重複排除）し、未接続でもジャケットを表示。
- **オフラインのコレクションが分かりやすく**：アルバム行にアートワークとアルバムアーティスト（複数混在は "Various Artists"）を表示。アーティスト単位のセクションを新設。
- **アーティストページをアルバム表示に**：アーティストを開くとアルバムが並び、アルバムアーティスト順でソート。オフラインでもダウンロード済みから表示。
- **再生中画面からの導線**：再生中のアーティスト（とアルバム）をタップでそのページへ遷移。アーティストの束ね方は設定（アルバムアーティスト/アーティスト）に追従。

### English

#### Improved
- **More robust embedded API server restarts**: the server now fully stops before restarting (synchronous stop with a 3s force-abort fallback) and binds with `SO_REUSEADDR`/`SO_REUSEPORT`, fixing "address in use" when the previous server hadn't fully shut down.
- **Server-side artwork resize + webp/jpeg**: `GET /api/tracks/{id}/artwork` now accepts `?size=&format=webp|jpeg` (pure-Rust webp encoding, no C library), so mobile can fetch lightweight offline thumbnails (oversized requests are clamped). Without params it returns the original (backward compatible).

#### Mobile (OTA)
- **Artwork now shows offline**: album art is saved locally as webp on download (deduplicated per album), so covers appear even when disconnected.
- **Clearer offline collection**: album rows show artwork and album artist ("Various Artists" when mixed); added an Artists section.
- **Artist page shows albums**: opening an artist lists their albums, sorted by album artist; works offline from downloaded tracks.
- **Now-playing navigation**: tap the artist (and album) on the now-playing screen to jump to that page; artist grouping follows the setting (album artist / artist).

## [v0.8.2] - 2026-06-22

### 日本語

#### 追加
- **グローバルトースト通知**：成功/失敗/情報の一時通知基盤を導入し、各種操作のフィードバックを一本化（右下にスタック表示・自動消滅）。
- **キーボードショートカット一覧**：`?` キーでショートカット一覧オーバーレイを表示（発見性の向上）。
- **再生操作のショートカット拡充**：`Shift+←/→` で 5 秒シーク、`Enter` でフォーカス/選択行を再生。
- **曲名(Track)列のリサイズ**：ヘッダ右端のドラッグで曲名列の幅を変更可能に（永続化）。
- **プレーヤーの操作性**：シークバーをドラッグでシーク可能に、時間表示クリックで「経過⇄残り」切替、音量バーにつまみと % 表示。
- **右ペインの可視化**：Up Next に件数・合計時間・シャッフルバッジを追加、Now Playing に Key/Energy を表示、Similar の「Add all」を全追加済みなら無効化（"All added"）。
- **スマートプレイリスト/タグ入力**：日付条件をネイティブの日付入力に。ジャンルタグ入力は Tab でも確定でき、候補リストをスクロール可能に。

#### 改善
- **ネイティブ `alert()` / `window.prompt()` を全廃**：トースト・インライン入力・カスタムメニューに置き換え（サイドバー右クリック、設定のエラー、クレートの「プレイリストとして保存」、変換失敗など）。暗所で目立つ白い OS ダイアログが出なくなりました。
- **サイドバーのコンテキストメニュー化**：プレイリスト/フォルダの操作を、キーボード操作対応（↑↓/Enter/Esc）のカスタムメニューに刷新（名前変更・複製・ルール編集・削除）。新規作成と名前変更はインライン入力に。
- **破壊的操作の確認**：クレート全消去・ペアリングトークン再生成・トラック編集の未保存破棄に確認を追加。
- **モーダルのキーボード対応**：トラック編集／スマートプレイリスト／変換の各ダイアログを Esc で閉じられるように。初期フォーカスと Enter 確定にも対応。
- **トラック編集**：保存中の表示と「保存しました」トーストを追加。未保存があれば破棄前に確認。
- **一覧の作り込み**：省略表示セル（曲名/アルバム/アルバムアーティスト）にホバーで全文表示（title）、選択件数の表示、読み込み中表示の改善、アプリケーションキーのメニュー位置をフォーカス行基準に。
- **検索ツールバー**：検索ボックスを制御入力化＋クリア(×)ボタン、ソート方向（↑/↓）の常時表示、ボタンの tooltip にショートカットを追記。
- **アップデート通知**：日本語化＋リリースノートの折りたたみ表示を追加。
- **設定**：ReplayGain の変更に失敗したときに通知し、設定を元に戻すように。

### English

#### Added
- **Global toast notifications**: a unified success/error/info transient-notification system (stacked bottom-right, auto-dismiss).
- **Keyboard shortcut overlay**: press `?` to show the list of shortcuts (improved discoverability).
- **More playback shortcuts**: `Shift+←/→` to seek ±5s, `Enter` to play the focused/selected row.
- **Resizable Track (name) column**: drag the right edge of the header to resize the name column (persisted).
- **Player improvements**: drag the seek bar to scrub, click the time to toggle elapsed/remaining, volume bar now has a thumb and a % tooltip.
- **More visible state in the right rail**: Up Next now shows count, total time, and a shuffle badge; Now Playing shows Key/Energy; Similar's "Add all" is disabled ("All added") when everything is already in the crate.
- **Smart playlists / tag input**: native date inputs for date conditions; the genre tag input now also commits on Tab and its suggestion list scrolls.

#### Improved
- **Removed all native `alert()` / `window.prompt()`**: replaced with toasts, inline inputs, and custom menus (sidebar right-click, Settings errors, crate "Save as Playlist", convert failures, etc.). No more jarring white OS dialogs.
- **Sidebar context menu**: playlist/folder actions are now a keyboard-friendly custom menu (↑↓/Enter/Esc) — Rename, Duplicate, Edit rules, Delete. Create and rename use inline inputs.
- **Confirmations for destructive actions**: clearing the crate, regenerating the pairing token, and discarding unsaved track edits now ask first.
- **Keyboard support in modals**: Track editor, Smart playlist editor, and Convert dialogs close on Esc, with initial focus and Enter-to-confirm.
- **Track editor**: saving shows progress and a "Saved" toast; unsaved changes are confirmed before discarding.
- **List polish**: truncated cells (name/album/album artist) show the full text on hover (title); selection count is shown; loading state improved; the Application-key context menu now anchors to the focused row.
- **Search toolbar**: the search box is now a controlled input with a clear (×) button, sort direction (↑/↓) is always shown, and button tooltips list their shortcuts.
- **Update banner**: localized to Japanese and added a collapsible release-notes view.
- **Settings**: a failed ReplayGain change now notifies and rolls back.

## [v0.8.1] - 2026-06-22

### 日本語

#### 追加
- **トラックテーブルの列をカスタマイズしやすく**：ヘッダ右端のドラッグで列幅をリサイズ（Genre/タグ列も全部見える幅に広げられる）。列の並べ替えをヘッダ直接ドラッグ＋カスタマイズメニューのポインタ操作で確実に行えるよう刷新。トラック番号列の発見性を改善（"#" → "Track #"）し、表示順の連番列「No.」を追加。右ペインを隠せるトグルを追加。設定は永続化（既存設定は非破壊で移行）。

#### 改善
- **設定画面を開く速度を改善**：OS フォントの全列挙を、フォント設定セクションを開いたときだけ行う遅延ロードに変更（設定オープン時の引っかかりを解消）。

#### モバイル（OTA 配信）
- サーバー未接続でもダウンロード済みの曲・プレイリスト・アルバムを閲覧／再生できるように。アーティストの束ね方をアルバムアーティストに切り替える設定を追加。(#56)

### English

#### Added
- **Easier track-table column customization**: drag the right edge of a header to resize columns (widen the Genre/tags column so everything shows). Reworked column reordering to work reliably via direct header drag and pointer-based reordering in the customize menu. Improved discoverability of the track-number column ("#" → "Track #") and added a sequential "No." column for the current view order. Added a toggle to hide the right rail. All persisted (existing settings migrated non-destructively).

#### Improved
- **Faster Settings open**: enumerate OS fonts lazily, only when the Fonts section is opened (removes the hitch when opening Settings).

#### Mobile (OTA)
- Browse and play downloaded tracks, playlists, and albums even when the server is unreachable. Added a setting to group artists by Album Artist. (#56)

## [v0.8.0] - 2026-06-21

### 日本語

#### 追加
- **モバイル / Android TV クライアント向けに内蔵 HTTP API を拡張**（クライアント本体は EAS で別途配布）。(#56, #57)
  - `GET /api/albums`（アルバム一覧）。`GET /api/tracks` に `?album` / `?artist` 部分一致フィルタを追加。
  - `GET /api/tracks/{id}/stream` にクライアント向けパラメータ：`?native=1`（端末が再生できる形式は無変換で配信＝ALAC/FLAC 等をロスレスのまま）・`?original=1`（常に原本）・`?fmt=aac&br=N`（AAC-LC へ再エンコード。オフライン保存の容量節約用）。
  - **デバイスペアリング**：`POST /api/pair/start`・`GET /api/pair/poll`（いずれも token 不要）＋設定に「端末を承認」UI。カメラの無い端末（Android TV 等）が長いトークンを手入力せずに接続できます。

### English

#### Added
- **Extended the built-in HTTP API for the mobile / Android TV clients** (the client apps ship separately via EAS). (#56, #57)
  - `GET /api/albums` (album list); `?album` / `?artist` substring filters on `GET /api/tracks`.
  - Client-aware streaming on `GET /api/tracks/{id}/stream`: `?native=1` (serve original bytes for device-playable formats — ALAC/FLAC stay lossless), `?original=1` (always original), `?fmt=aac&br=N` (transcode to AAC-LC for compact offline downloads).
  - **Device pairing**: `POST /api/pair/start` + `GET /api/pair/poll` (no token) plus an "approve device" UI in Settings, so cameraless devices (Android TV, etc.) can connect without typing a long token.

## [v0.7.1] - 2026-06-20

### 日本語

#### 変更
- **リポジトリ名を `crateforge` に変更**。アプリ内アップデートのエンドポイント・各種 GitHub リンク・dj-curator プラグインのメタデータを新リポジトリ名へ更新しました。GitHub の自動リダイレクトにより旧 URL も当面動作します。(#60)

### English

#### Changed
- **Renamed the repository to `crateforge`.** Updated the in-app updater endpoint, GitHub links, and dj-curator plugin metadata to the new name. Old URLs keep working for now via GitHub's automatic redirects. (#60)

## [v0.7.0] - 2026-06-20

### 日本語

#### 追加
- **LAN ストリーミング + Web プレイヤー + デスクトップ遠隔操作**：「LAN 公開」を有効にすると、同じ Wi-Fi のスマホ/TV/PC のブラウザからライブラリを再生できます（接続URL＋**QR コード**を設定に表示）。曲一覧・検索・プレイリスト・ジャンル/年代絞り込み・**アートワーク**・**Up Next**・**似た曲**に対応し、「この端末で再生」と「PCで再生（リモコン）」を切替できます。**iOS は「ホーム画面に追加」で全画面アプリ化（PWA）**。読み取り専用＋トークン必須で、書き込みはローカルのみ。(#53)
- **表示フォントの選択 + CJK フォント統一**：OS のインストール済みフォントから表示フォントを選べます。さらに **Noto Sans CJK** をダウンロードすると、簡体字・繁体字・日本語が1フォントに統一されます（外部ダウンロード方式で本体は軽量なまま）。(#51)
- **整理先フォルダの自動検出**：設定の「自動検出」で、既存の曲のパスから整理先（ライブラリルート）を推定して設定できます。

#### 修正
- iOS のホーム画面 PWA で認証トークンが失われる問題、Noto CJK フォントで簡体字が太く表示される問題を修正。

### English

#### Added
- **LAN streaming + web player + desktop remote control**: enable "LAN 公開" to play your library from a phone/TV/PC browser on the same Wi-Fi (connection URL + **QR code** shown in Settings). Browse tracks/playlists/genres, search, filter by decade, see **artwork** / **Up Next** / **similar tracks**, and switch between "play on this device" and "play on the PC (remote)". **iOS supports Add-to-Home-Screen (PWA)**. Read-only + token-required; writes stay local. (#53)
- **Choose the UI font + unify CJK rendering**: pick from installed OS fonts; download **Noto Sans CJK** to render Simplified/Traditional Chinese and Japanese in one consistent font (fetched on demand to keep the app lean). (#51)
- **Auto-detect the organize root**: a "Detect" button infers the library root folder from your existing tracks' paths.

#### Fixed
- iOS home-screen PWA losing the auth token; Simplified Chinese rendering too bold with the Noto CJK font.

## [v0.6.4] - 2026-06-19

### 日本語

#### 修正
- **一覧の曲をダブルクリックした際にアプリがまれにクラッシュする問題を修正**。音声デコーダ（一部の壊れた / 特殊なファイル）で起きうる内部エラーを捕捉し、該当曲の再生だけを失敗扱いにしてアプリ全体が落ちないようにしました。(#49)

### English

#### Fixed
- **Fixed a rare crash when double-clicking a track in the list.** Internal errors from the audio decoder (on certain corrupt / edge-case files) are now caught so that only that track fails to play, instead of crashing the whole app. (#49)

## [v0.6.3] - 2026-06-19

### 日本語

#### 変更
- **アップデートをインストーラ無しで適用**：Windows のインストール版でも、更新時に exe をその場で差し替えて再起動するだけになりました（これまではインストーラの起動が必要でした）。ポータブル版と同じシームレスな更新体験です。SmartScreen の警告も出ません。※この挙動は本バージョン以降が行う更新チェックから有効です。(#47)

### English

#### Changed
- **Updates apply without the installer**: on Windows, the installed build now updates by swapping the exe in place and relaunching instead of launching the installer — the same seamless experience as the portable build (and no SmartScreen prompt). Effective for update checks performed by this version onward. (#47)

## [v0.6.2] - 2026-06-19

### 日本語

#### 追加
- **プレイリスト単体取得 API `GET /api/playlists/{playlistId}` を追加**：プレイリストのメタ情報に加えて、スマートプレイリストの条件 `smartCriteria` を返します。これにより dj-curator スキルが既存プレイリスト（過去のセット）を“お手本”として読み、選曲傾向（ジャンルの混ぜ方・並びの締まり具合・かっちり/アドリブ など）を分析に活かせるようになりました。(#43)
- **クラッシュ調査用のログ基盤を追加**：パニック発生時にメッセージと発生箇所（ファイル名・行番号）を `crateforge.log`（アプリデータフォルダ）に記録します。GUI 起動では標準エラー出力が残らないため、これまで原因を追えなかったクラッシュの発生箇所を特定できるようになります。(#45)

### English

#### Added
- **Single-playlist endpoint `GET /api/playlists/{playlistId}`**: returns the playlist's metadata plus its smart-playlist `smartCriteria`. This lets the dj-curator skill read existing playlists (past sets) as references and analyze curation tendencies (genre mixing, how tightly tracks are sequenced, rule-based vs. hand-picked, etc.). (#43)
- **Crash logging**: on panic, the message and location (file:line) are written to `crateforge.log` in the app data folder. Since stderr is not retained for a GUI launch, this makes it possible to pinpoint where previously-untraceable crashes occur. (#45)

## [v0.6.1] - 2026-06-19

### 日本語

#### 追加
- **内蔵 API に曲メタデータの書き込みを追加**：`POST /api/tracks/genre-tags/add` ・ `/remove` でジャンルタグを末尾に増減でき、`PATCH /api/tracks/{id}` で name / artist / album / genre / year / bpm / rating などの任意フィールドを部分更新できます。DB 更新に加えて**実ファイルの ID3 / Vorbis / MP4 タグへ書き戻し**（フォルダ移動はせずタグのみ更新）、書き込み後は GUI に即時反映します。dj-curator プラグインの選曲スキルもこの API に対応しました。(#39)

#### 変更
- アクセントカラーをアプリアイコンの色 **#6CA1B5** に統一しました。(#42)

### English

#### Added
- **Metadata writing in the built-in API**: `POST /api/tracks/genre-tags/add` / `/remove` append or remove a genre tag, and `PATCH /api/tracks/{id}` partially updates arbitrary fields (name / artist / album / genre / year / bpm / rating, etc.). Beyond the DB, changes are **written back to the actual file's ID3 / Vorbis / MP4 tags** (tags only, no folder move) and reflected in the GUI immediately. The dj-curator curation skill now uses this API too. (#39)

#### Changed
- Unified the accent color to the app icon color **#6CA1B5**. (#42)

## [v0.6.0] - 2026-06-19

### 日本語

#### 追加
- **CJK 字体ゆれ吸収検索**：繁体字 / 簡体字 / 日本語漢字・かな(ひら↔カタ)・全角半角・英大小を正規化し、どの字体で入力しても横断的にヒットする。強度はユーザー設定（オフ / 軽量 / 標準）。検索ボックス・内蔵 API・スマートプレイリストに適用。(#32)
- **dj-curator プラグインの強化**：選曲ワークスペースを対話で初期化する `/dj-curator:init-workspace` を追加。選曲ヒアリングを再設計し、非 ASCII（日本語・中国語など）クエリの URL エンコード不具合を修正。(#35)

#### 変更
- アプリアイコンを Crateforge ダイヤ（dark）に刷新。(#33)

#### その他
- ライセンスを **MIT** に設定（`LICENSE` 追加・各 manifest に明記）。(#38)
- CI を見直し：PR / push は軽量チェック（型チェック + テスト）のみとし、フル多 OS ビルドはタグ時に分離。(#37)

### English

#### Added
- **CJK variant-insensitive search**: folds Traditional / Simplified / Japanese kanji, kana (hiragana↔katakana), full/half-width, and letter case so any variant matches. Configurable strength (off / light / standard). Applies to the search box, the built-in API, and smart playlists. (#32)
- **dj-curator plugin improvements**: added `/dj-curator:init-workspace` to bootstrap a curation workspace interactively, redesigned the song-selection interview, and fixed URL-encoding of non-ASCII (Japanese / Chinese, etc.) queries. (#35)

#### Changed
- New app icon (Crateforge diamond, dark). (#33)

#### Misc
- Licensed under **MIT** (added `LICENSE`, declared in manifests). (#38)
- CI overhaul: PRs / pushes run lightweight checks (typecheck + tests) only; full multi-OS builds run on tags. (#37)

## [v0.5.1] - 2026-06-18

### 日本語

#### 修正
- **内蔵 API 経由で作成・変更したプレイリストが、起動中アプリの UI に即時反映されない問題を修正**しました。API がライブラリを変更した際に `library-changed` イベントを発火し、UI 側がプレイリスト一覧と表示中のトラックを再読み込みするようにしました。

### English

#### Fixed
- **Fixed playlists created/modified via the built-in API not appearing in the running app immediately.** The API now emits a `library-changed` event on writes, and the UI reloads the playlist list and the current track view in response.

## [v0.5.0] - 2026-06-18

### 日本語

#### 追加
- **AI エージェント連携用のローカル HTTP API サーバーを内蔵**しました。アプリの「設定 → AI 連携 / API」で有効化すると、`127.0.0.1`（既定ポート 8787）でライブラリ・解析データ・プレイリストを読み書きできる REST API を公開します。デフォルトは無効で、ループバックのみで待ち受けます。
- **DJ 選曲プラグイン `dj-curator`** を追加し、このリポジトリを Claude Code の plugin marketplace 化しました。イベントのフライヤー画像やテーマなどのインプットからコンセプトをヒアリングし、ライブラリから候補を選んで新規プレイリストの「叩き台」と選定根拠レポートを生成します（曲順は GUI で調整）。`/plugin marketplace add tainakanchu/itunes-playlist-viewer` → `/plugin install dj-curator@crateforge` で導入できます。

### English

#### Added
- **Built-in local HTTP API server for AI agents.** Enable it under Settings → "AI 連携 / API" to expose a REST API on `127.0.0.1` (default port 8787) for reading/writing the library, analysis data, and playlists. Disabled by default; loopback-only.
- **`dj-curator` DJ curation plugin**, turning this repository into a Claude Code plugin marketplace. From an input (event flyer, theme, reference track) it interviews for the concept, picks candidates from the library, and creates a new playlist "draft" plus a per-track rationale report (ordering is left to the GUI). Install via `/plugin marketplace add tainakanchu/itunes-playlist-viewer` then `/plugin install dj-curator@crateforge`.

## [v0.4.1] - 2026-06-13

### 日本語

#### 修正
- **Windows 版のリリースビルドが失敗していた問題を修正**しました。v0.4.0 で追加した OS メディアコントロール連携用クレート `souvlaki` の依存定義が、誤って `cfg(unix)` 限定のセクション配下に置かれていたため、Windows ターゲットではリンクされず `error[E0432]: unresolved import souvlaki` でビルドが落ちていました。全 OS 共通の依存として宣言し直し、Windows の SMTC を含めて正しくビルドされるようにしました（アプリの挙動に変更はありません）。

### English

#### Fixed
- **Fixed the broken Windows release build.** The `souvlaki` crate (added in v0.4.0 for OS media controls) was accidentally declared under a `cfg(unix)`-only dependency section, so it was never linked for the Windows target and the build failed with `error[E0432]: unresolved import souvlaki`. It is now declared as an all-platform dependency, so Windows (SMTC) builds correctly again. No behavioral change.

## [v0.4.0] - 2026-06-11

### 日本語

#### 変更
- **曲の自動送りを Rust 側のワーカースレッドに移行**しました。従来はフロントエンドの 500ms ポーリングが曲送りを駆動していたため、ウィンドウの最小化などで WebView がスロットルされると次の曲へ進まないことがありました。今後は UI の状態に関係なく再生が継続し、曲間の待ち時間も短くなります。次の曲のファイルが見つからない場合は自動でスキップして再生を続けます。

#### 追加
- **「Play Next（次に再生）」**をコンテキストメニューに追加しました。選択した曲（複数可・選択順を保持）を再生中の曲の直後に割り込ませます。
- **Up Next（再生キュー）の編集**：行のホバーで表示される「×」でキューから削除、ドラッグ＆ドロップで並び替えができるようになりました。
- **Up Next がライブラリの全曲を表示できるように**なりました（従来は読み込み済みページ内の曲しかタイトル解決できませんでした）。
- **OS のメディアコントロール連携を macOS / Linux にも拡張**しました（Windows: SMTC / Linux: MPRIS / macOS: Now Playing）。メディアキーと「再生中」表示が全 OS で機能します。
- **音量のキーボードショートカット**（Ctrl/Cmd+↑/↓）を追加しました。
- 残っていた Unicode 文字アイコン（CD 取り込み進捗・ルール適用結果・再生中レーティングの ★ など）を SVG アイコンに置き換えました。

### English

#### Changed
- **Track auto-advance now runs in a Rust-side worker thread.** Previously a 500ms frontend poll drove advancement, so playback could stall at track end while the window was minimized (WebView throttling). Playback now continues regardless of UI state, with shorter gaps between tracks. Missing files are skipped automatically.

#### Added
- **"Play Next"** context menu action — inserts the selected tracks (multi-select keeps selection order) right after the current track.
- **Up Next queue editing**: remove rows via the hover "×" button, reorder via drag & drop.
- **Up Next now resolves any track in the library** (previously only tracks on the loaded page could be displayed).
- **OS media controls extended to macOS / Linux** (Windows: SMTC / Linux: MPRIS / macOS: Now Playing) — media keys and Now Playing work on all platforms.
- **Volume keyboard shortcut** (Ctrl/Cmd+↑/↓).
- Replaced the remaining Unicode glyph icons (rip progress, rules result, now-playing rating ★) with SVG icons.

## [v0.3.2] - 2026-06-07

### 日本語

#### 追加
- **macOS / Linux 版の配布を開始**しました。リリースに以下を追加します（手動ダウンロード用）。
  - macOS: **未署名**の `.dmg`（Apple Silicon / Intel の各ネイティブ版）。初回は Gatekeeper の警告が出るため、右クリック→「開く」または `xattr -cr` で回避してください。
  - Linux: `.AppImage`（単一ファイル）と `.deb`。
- ※ アプリ内の自動更新は引き続き **Windows 専用**です。macOS / Linux は手動更新になります。また ffmpeg の自動取得も Windows のみで、macOS / Linux は PATH 上の ffmpeg（および CD 取り込み用の cdparanoia / flac / lame）を利用します。

### English

#### Added
- **macOS / Linux builds are now distributed** (manual download) in releases:
  - macOS: **unsigned** `.dmg` for Apple Silicon and Intel (native per-arch). On first launch, bypass Gatekeeper via right-click → Open or `xattr -cr`.
  - Linux: `.AppImage` (single file) and `.deb`.
- Note: in-app auto-update remains **Windows-only**; macOS / Linux update manually. ffmpeg auto-download is also Windows-only — on macOS / Linux the app uses ffmpeg (and cdparanoia / flac / lame for ripping) from PATH.

## [v0.3.1] - 2026-06-07

### 日本語

#### 追加
- **Windows での CD 取り込みに対応**しました。TOC 検出と CDDA の読み取りを Windows の IOCTL で直接行い（外部ツール非依存）、エンコードは自動取得済みの ffmpeg を使います（FLAC / MP3 / ALAC / WAV）。MusicBrainz / freedb の disc id も自前計算します。
- **メタデータ編集モーダルの拡充**：ジャンルを **タグチップ＋既存タグ補完** で編集できるようにし、**Compilation**（コンピレーション）トグルと、**詳細情報パネル**（形式 / 長さ / 再生回数 / スキップ回数 / 追加日 / 更新日 / 最終再生 / ファイル有無）を追加しました。
- **一覧画面からジャンルを直接編集**できるようにしました（ジャンル列のえんぴつアイコン→チップ式エディタ）。
- **サードパーティ・ライセンスの全文表示**。設定の「情報・ライセンス」から、**推移的依存を含む全パッケージ（Rust / JS）**とライセンス本文を表示します。本文を同梱していない依存にも、SPDX に応じた正規ライセンス全文を補完します。

#### 変更
- Compilation 編集はファイルのタグ（`cpil` 等）にも書き戻します。

#### 修正
- カバー（タイル）表示でカードが重なる／高さが揃わない不具合を修正しました。
- アルバム単位のカバー表示で右クリックメニューが正しく出ない不具合を修正しました（一覧と同じトラック操作メニューを表示します）。

### English

#### Added
- **CD ripping on Windows.** TOC detection and CDDA reads are done directly via Windows IOCTLs (no external tools); encoding uses the auto-downloaded ffmpeg (FLAC / MP3 / ALAC / WAV). MusicBrainz / freedb disc IDs are computed in-house.
- **Richer metadata editor**: edit Genre as **tag chips with autocomplete** from existing tags, plus a **Compilation** toggle and a **details panel** (format / duration / play & skip counts / date added & modified / last played / file presence).
- **Edit genre directly from the list view** (pencil icon on the Genre column → chip editor).
- **Full third-party license texts**: the About & Licenses settings section now lists **every package including transitive deps (Rust / JS)** with full license texts, filling in canonical SPDX texts where a package didn't bundle one.

#### Changed
- Compilation edits are also written back to the file's tags (`cpil`, etc.).

#### Fixed
- Fixed overlapping / unevenly-sized cards in the covers (tile) view.
- Fixed the right-click menu in the album-grouped covers view (now shows the same track-action menu as the list).

## [v0.3.0] - 2026-06-06

### 日本語

#### 追加
- **設定（Preferences）画面**を新設しました。ツールバー右端の⚙から開け、**一般 / 変換(ffmpeg) / アップデート / 情報・ライセンス** の4セクションを備えます。
- **ライセンス / クレジット表記**（情報タブ）。FFmpeg(GPL) や主要 OSS 依存を明記します。
- **ポータブル版（zip）配布**。解凍して `crateforge.exe` を起動するだけ・インストール不要。アプリ内アップデートは exe を直接差し替えるので高速です。

#### 変更
- **変換用 ffmpeg を同梱から「初回利用時に自動取得＋キャッシュ」へ変更**。PATH → `%LOCALAPPDATA%` のキャッシュ → 無ければ上流(BtbN)から取得、の順で解決します。**アプリを更新しても ffmpeg は保持**され、毎回の再展開が無くなります。配布物も軽量化し、GPL バイナリの再配布も回避します（CLI 経由で外部プロセスとして利用）。
- **インストーラからデスクトップショートカット作成を既定オフ**にしました。
- インストーラから ffmpeg の同梱を取りやめました（上記の自動取得に統一）。

### English

#### Added
- **Settings (Preferences) screen**, opened from the toolbar's gear, with four sections: **General / Conversion (ffmpeg) / Updates / About & licenses**.
- **License / credits** listing (About tab), explicitly noting FFmpeg (GPL) and the main open-source dependencies.
- **Portable build (zip)**: just unzip and run `crateforge.exe` — no installer. In-app updates swap the exe directly, so they're fast.

#### Changed
- **ffmpeg is no longer bundled** — it's fetched on first use and cached. Resolution order is PATH → `%LOCALAPPDATA%` cache → download from upstream (BtbN). **ffmpeg survives app updates** and is never re-extracted; downloads are smaller, and we avoid redistributing the GPL binary (it's used as an external CLI process).
- **The installer no longer creates a desktop shortcut by default.**
- Removed ffmpeg from the installer bundle (unified with the on-demand fetch above).

## [v0.2.1] - 2026-06-06

### 日本語

#### 追加
- **キーボードでの複数選択**: 曲リストで **↑ / ↓** でカーソル移動、**Shift + ↑ / ↓** で範囲拡張、**Ctrl/Cmd + A** で全選択できるようになりました。移動先へ自動スクロールします。

#### 変更
- **Shift クリックの挙動を自然に**: 直前にクリックした行を起点（アンカー）として固定し、Shift クリックで何度でも同じ起点から範囲を伸縮できるようにしました。**Shift + Ctrl/Cmd クリック**で既存の選択へ範囲を追加できます。
- **カバー表示をアルバム単位に集約**: 同じアルバムを 1 枚のカードにまとめ、**クリックすると中の曲一覧がその場で展開**します（曲数バッジ・hover の再生ボタン・アルバムごとクレート追加つき）。展開した各曲は BPM・時間・クレート追加を備え、ダブルクリックでアルバムを再生します。
- 矢印キーを選択操作に使うため、これまで ↑ / ↓ に割り当てていた音量調整を外しました（音量はプレイヤーバーで操作できます）。

### English

#### Added
- **Keyboard multi-select**: in the track list, **↑ / ↓** move the cursor, **Shift + ↑ / ↓** extend the selection, and **Ctrl/Cmd + A** selects all, with scroll-into-view.

#### Changed
- **More natural Shift-click**: the previously clicked row is kept as a fixed anchor, so Shift-clicking re-extends the range from the same start; **Shift + Ctrl/Cmd-click** adds the range onto the existing selection.
- **Album-merged covers view**: tracks from the same album collapse into one card that **expands an inline track list on click** (with a track-count badge, a hover play button, and add-whole-album-to-crate). Each expanded track shows BPM / time / crate-add and plays the album on double-click.
- Removed the old ↑ / ↓ volume shortcut so the arrow keys drive selection (volume lives on the player bar).

## [v0.2.0] - 2026-06-06

### 日本語

#### 変更
- **アプリ名を「Crateforge」にリブランドしました**（旧 "iTunes Playlist Viewer"）。crate（掘る・集める）+ forge（鍛える・組み上げる）で、解析して選曲しセットを鍛える、という中身を表す名前です。機能は同じで、表示名・内部識別子・インストーラ名が新しくなりました。
  - ⚠️ バンドル識別子（`com.tainakanchu.crateforge`）が変わったため、**旧版とは別アプリとしてインストールされます**。旧 "iTunes Playlist Viewer" のインストールからは自動更新で引き継がれないので、お手数ですが新しい Crateforge を入れ直してください（更新チェック自体は引き続き有効です）。

### English

#### Changed
- **Renamed the app to "Crateforge"** (formerly "iTunes Playlist Viewer") — crate (dig/collect) + forge (craft/build) — the same app under a name that reflects its analyze-select-and-forge-a-set core. Display name, internal identifiers, and installer names are new.
  - ⚠️ The bundle identifier (`com.tainakanchu.crateforge`) changed, so it **installs as a separate app** and won't auto-update from older "iTunes Playlist Viewer" installs — please install the new Crateforge once (update checks keep working from there).

## [v0.1.3] - 2026-06-06

### 日本語

#### 追加
- **メタデータ一括編集**: 複数曲を選んで Get Info / Cmd+I すると 1 つのエディタで編集でき、**触ったフィールドだけ**を全曲へ適用します（共通の値はプリフィル、異なる値は「複数の値」表示）。
- **アートワーク編集**: トラックエディタにジャケット欄を追加。**クリップボードから貼り付け**、または**画像ファイルから選択**で、選択中の全曲にカバーアートを設定できます。
- **スマートプレイリスト**: 条件（フィールド / 演算子 / 値・すべて/いずれか一致・並び替え・上限）で**自動的に中身が決まる**プレイリストを作れます。開くたびにライブラリ全体を評価するので常に最新。**BPM / Key(Camelot) / Energy / 再生回数 / レーティング**などに加え解析結果も条件に使えます。サイドバーの🎛ボタンで作成、右クリック →「[e]」でルール編集。
- **アップデート「閉じるときに更新」**: いまは使い続けて、**アプリを閉じるタイミングで自動的にインストーラを実行**する選択肢を追加しました（起動時に作業を中断されません）。
- **iTunes 互換 XML の自動エクスポート**: ツールバーの🕐トグルで ON にすると、変更があったときだけ・約30分間隔＋終了時に Library XML を自動で書き出します。

### English

#### Added
- **Bulk metadata edit**: selecting multiple tracks and choosing Get Info / Cmd+I opens one editor that applies only the fields you actually touch to every track (shared values are pre-filled; differing ones show "複数の値").
- **Artwork editing**: the track editor gains a cover-art panel — set the cover on all selected tracks by **pasting from the clipboard** or **choosing an image file**.
- **Smart playlists**: create playlists whose contents are defined by rules (field / operator / value, match all-or-any, sort, limit) and evaluated live over the whole library, so they stay current. Rules can use **BPM / key (Camelot) / energy / play count / rating** and more. Create from the sidebar's 🎛 button; right-click → "[e]" to edit rules.
- **"Update on close"**: a new update option that keeps the app running and **launches the installer when you close the window**, so updates don't interrupt you at launch.
- **Auto-export of the iTunes-compatible XML**: a toolbar toggle (clock icon) re-exports the Library XML only when the library changed — at most every ~30 minutes and once when the app closes.

## [v0.1.2] - 2026-06-06

### 日本語

#### 追加
- **曲のフォーマット変換**: 曲を右クリック →「Convert to…」で、**MP3 / FLAC / ALAC / AAC / Opus / WAV** に変換できるようになりました（ffmpeg 使用）。形式・ビットレート・出力先を選べ、変換後にライブラリへ追加できます。ライブラリのタグと埋め込みカバーを引き継ぎ、進捗を表示します。
- Windows ビルドに **ffmpeg を同梱**したので、別途インストールしなくても変換が使えます（インストーラ版）。

### English

#### Added
- **Audio format conversion**: right-click a track → "Convert to…" to re-encode to **MP3 / FLAC / ALAC / AAC / Opus / WAV** (via ffmpeg). Pick the format, bitrate, and output folder, and optionally add the results to the library; it carries over the library's tags and embedded cover art and shows progress.
- Windows builds now **bundle ffmpeg**, so conversion works without installing it separately (installer builds).

## [v0.1.1] - 2026-06-06

### 日本語

#### 追加
- **プレイリストフォルダの折りたたみ**: サイドバーでフォルダをクリックすると開閉できるようになりました（シェブロンが回転）。たたんだ状態は保存され、再起動しても保たれます。
- **アップデートの直接ダウンロード**: 更新通知の「Download」が、ブラウザでリリースページを開く代わりに、この OS 向けのインストーラ（Windows）を**直接ダウンロードして起動**するようになりました。インストーラが見つからない / 失敗した場合は従来どおりリリースページを開きます。

#### 修正
- **プレイリストを選んでも曲が絞り込まれない不具合 (v0.1.0 の回帰)** を修正しました。プレイリスト取得クエリの列が `last_played` 追加後の行マッピングと食い違っていて失敗し、一覧が更新されていませんでした。再発防止のテストも追加しています。

---

### English

#### Added
- **Collapsible playlist folders**: clicking a folder in the sidebar now collapses / expands it (with a rotating chevron). The collapsed state is saved and persists across restarts.
- **Direct download for updates**: the update banner's "Download" now downloads this OS's installer (Windows) and launches it directly, instead of opening the release page in a browser. It falls back to the release page when no installer asset is found or the download fails.

#### Fixed
- Fixed selecting a playlist not filtering the track list (a v0.1.0 regression). The playlist query's columns no longer matched the row mapping after `last_played` was added, so it failed and the list never updated. Added a regression test.

## [v0.1.0] - 2026-06-05

### 日本語

#### 追加
- **DJ 向け音声解析**: 純 Rust の DSP で BPM / キー (Camelot) / エネルギー / ラウドネス と類似度ベクトルを解析します。再生した曲・★4 以上・右クリック「Analyze」をきっかけに「よく使う曲」だけをバックグラウンドで解析（進捗をツールバーに表示）。**Key / Energy** 列を追加しました。
- **類似度サジェスト**: 右レールに **Similar** タブを追加。曲を右クリック →「Find similar」で、Camelot キー互換 + テンポ近接の「次の一手」を提示します（Harmonic トグルで絞り込み）。結果はクレートやキューに追加できます。
- **スムーズな並び替え (smooth set)**: クレートを貪欲最近傍で滑らかな流れに自動ソートする「smooth」ボタンを追加。
- **検索フィルタ構文**: `bpm:120-128` / `key:8A` / `energy:60-100` で解析値による絞り込みができます（テキスト検索と AND 結合）。
- **実波形 + ReplayGain**: プレイヤーの波形が解析ピークによる実波形になりました。ReplayGain（曲ごとの音量正規化、−18 LUFS 基準）のトグルを追加。
- **再生実績の記録**: アプリ内での再生で再生回数 / 最終再生日時 / スキップ数を記録するようになりました。**Last Played** 列とソートを追加。
- **BPM タグの読み取り**: 取り込み時にファイルの BPM タグ (TBPM / tmpo / Vorbis BPM) を読むようになりました。
- **ファイル自動整理**: 整理先フォルダを設定すると、取り込み・編集時に `<整理先>/<アルバムアーティスト>/<アルバム>/` へ iTunes 準拠のリネームで配置します。
- **コンテキストメニュー刷新**: レーティング、ネストしたプレイリストのサブメニュー、最近入れたプレイリスト、アプリケーションキー / Shift+F10 でのキーボード操作に対応。

#### 修正
- 再生まわりを全体的に修正しました: キューの整合、シャッフル / リピート、シーク、前へ / 次へ、Up Next からの頭出しなど。

---

### English

#### Added
- **Audio analysis for DJing**: a pure-Rust DSP pipeline estimates BPM / key (Camelot) / energy / loudness and a similarity vector. Only "hot" tracks are analyzed in the background — triggered by playing, a ≥4★ rating, or a right-click "Analyze" (progress shown in the toolbar). Adds **Key / Energy** columns.
- **Similarity suggestions**: a new **Similar** rail tab. Right-click a track → "Find similar" to surface Camelot-compatible, tempo-close "next picks" (with a Harmonic toggle); results can be added to the crate or queue.
- **Smooth set ordering**: a "smooth" button reorders the crate into a greedy nearest-neighbor flow.
- **Search filter syntax**: `bpm:120-128` / `key:8A` / `energy:60-100` filter by analyzed values (ANDed with the text search).
- **Real waveform + ReplayGain**: the player waveform now renders the analyzed peaks, and a ReplayGain toggle (per-track volume normalization, −18 LUFS reference) was added.
- **Play history**: in-app playback now records play count / last played / skip count. Adds a **Last Played** column and sort.
- **BPM tag reading**: imported files now have their BPM tag (TBPM / tmpo / Vorbis BPM) read.
- **Automatic file organization**: with an organize root set, imports/edits relocate files into `<root>/<Album Artist>/<Album>/` with iTunes-style renaming.
- **Reworked context menu**: rating, a nested playlist submenu, recently-used playlists, and keyboard operation via the Application key / Shift+F10.

#### Fixed
- A broad fix to playback: queue consistency, shuffle / repeat, seeking, previous / next, and jumping into a position from Up Next.

## [v0.0.4] - 2026-05-30

### 日本語

#### 追加
- ジャンル / 語句フィルタチップ: ジャンルタグをクリックすると、検索を置き換える代わりに削除可能なフィルタチップとして追加されるようになりました。複数のチップは AND 条件として積み重なり、それぞれ個別に削除できます（「すべてクリア」もあり）。フリーテキストの検索ボックスとも組み合わせられます。

#### 変更
- 検索がクエリをスペースで分割し、各トークンを AND 結合するようになりました。各トークンは 名前 / アーティスト / アルバム / アルバムアーティスト / ジャンル / コメント のいずれかに一致する必要があります。（以前は空白を含む文字列全体が 1 つの部分文字列として一致する必要がありました。）
- シャッフルが実際のシャッフル再生順（Fisher–Yates）を事前計算するようになりました。これにより **Up Next** リストが、元の順序ではなく実際にこれから再生されるシャッフル後のトラックを反映します。シャッフルをオンにすると未再生の末尾だけを再シャッフルし、リピート（全曲）で 1 周すると次の周回用に再シャッフルします。
- GitHub Release の本文に、そのタグの CHANGELOG セクションを含め、その下に自動生成の "What's Changed" を付与するようになりました。

---

### English

#### Added
- Genre / term filter chips: clicking a genre tag now adds it as a removable filter chip instead of replacing the search. Multiple chips stack as AND conditions, each removable individually (with a "clear all"), and they combine with the free-text search box.

#### Changed
- Search now splits the query on spaces and ANDs the tokens — each token must match somewhere in name / artist / album / album artist / genre / comments. (Previously the whole string, spaces included, had to appear as one substring.)
- Shuffle now precomputes a real shuffled play order (Fisher–Yates), so the **Up Next** list reflects the actual upcoming shuffled tracks instead of the original order. Turning shuffle on reshuffles only the not-yet-played tail; a full pass under repeat-all reshuffles for the next lap.
- The GitHub Release body now includes this CHANGELOG section for the tag, followed by the auto-generated "What's Changed".

## [v0.0.3] - 2026-05-30

### 日本語

#### 追加
- アルバムアートワーク: 各トラックのファイルから埋め込みカバーアート（FLAC picture / MP3 APIC / MP4 covr など）を読み込み、List のサムネイル、Covers カード、プレイヤーバー、Now Playing レール、クレート / Up Next、Album / Artist カードに表示するようになりました。埋め込みアートがない（またはファイルが見つからない）トラックは、従来の生成グラデーション + グリフのプレースホルダのままです。`artwork://` URI スキームで遅延配信し、表示中のアイテムだけを読み込みます（webview が URL 単位でキャッシュ）。

#### 修正
- × ボタンで必ずウィンドウが閉じるようになりました。新しいリリースが公開されていると、終了時の「アップデートあり」ダイアログが最初のクローズを（`preventDefault` で）横取りしていた挙動を取り除きました。アップデートはウィンドウ上部の非ブロッキングなバナーで引き続き通知されます。

---

### English

#### Added
- Album artwork: embedded cover art (FLAC picture / MP3 APIC / MP4 covr, etc.) is now read from each track's file and shown in the List thumbnails, Covers cards, player bar, Now Playing rail, crate / up-next, and Album / Artist cards. Tracks without embedded art (or with a missing file) keep the generated gradient + glyph placeholder. Served lazily via an `artwork://` URI scheme so only visible items are read, and the webview caches by URL.

#### Fixed
- The window now always closes on the × button. The close-time "update available" dialog was intercepting the first close (via `preventDefault`) whenever a newer release was published; that interception is removed. Updates are still surfaced by the non-blocking banner at the top of the window.

## [v0.0.2] - 2026-05-29

### 日本語

#### 変更
- UI を **Cratebox**（アート志向 / DJ テーマ）に刷新しました:
  - ティール基調のパレットと Lucide 風のラインアイコンセット（絵文字アイコンを全廃）。
  - 3 ペイン構成: サイドバー / 中央 / **右レール** + フル幅のプレイヤーバー。
  - **List** / **Covers** ビューモード（ツールバーのセグメント）。
  - List 行: アルバムアートのプレースホルダ（生成グラデーション + 先頭グリフ）、BPM の色分け、ジャンルのピルチップ、インライン ★ 評価。
  - **カラムピッカー** ポップオーバー: 列のドラッグ並べ替え、表示項目のトグル、行高スライダー（32〜64px）、アートワークサイズ（なし / 豆 / 小）— いずれも永続化。
  - サイドの **ステージングクレート** レール（Now Playing / Up Next / Crate）で選曲を組み立て、プレイリストとして保存; プレイヤーには波形シークバー。

#### 修正
- トラックのソートをバックエンド（SQLite の `ORDER BY`）で行うようにし、結果セット全体が正しく並ぶようになりました。以前はメモリに読み込み済みの行だけがソートされていたため、末尾までスクロールして戻るまではソートでトラックが欠落して見えていました。
- プレイリストからのトラック削除を、表示インデックスではなくトラック ID で対象指定するようにし、リストがソートされているときに誤った行を削除する不具合を修正しました。

---

### English

#### Changed
- Redesigned the UI to the **Cratebox** art-forward / DJ theme:
  - Teal palette and a Lucide-style line-icon set (all emoji icons removed).
  - Three-pane shell: sidebar / center / **right rail** + full-width player bar.
  - **List** and **Covers** view modes (toolbar segment).
  - List rows: album-art placeholders (generated gradient + leading glyph), BPM color coding, genre pill chips, inline ★ rating.
  - **Column picker** popover: drag-reorder columns, toggle fields, row-height slider (32–64 px), artwork size (none / 豆 / 小) — persisted.
  - **Staging Crate** side rail (Now Playing / Up Next / Crate) for building a selection and saving it as a playlist; waveform seek bar in the player.

#### Fixed
- Track sorting is now applied in the backend (SQLite `ORDER BY`) so the entire result set orders correctly. Previously only the rows already paged into memory were sorted, so sorting appeared to drop tracks until you scrolled to the bottom and back.
- Removing a track from a playlist now targets it by track id instead of display index, fixing wrong removals when the list was sorted.

## [v0.0.1] - 2026-05-29

### 日本語

最初の公開リリース。ライブラリのインポート / 編集 / 再生 / エクスポート、MusicBrainz 照会付きの CD リッピング、YAML ルールからの宣言的プレイリスト生成までを単体で完結させる、iTunes ライクな音楽マネージャです。実装した主な機能をおおまかに列挙します:

- **ライブラリ入出力** — iTunes `Library.xml`（Apple plist 形式）のインポート / エクスポート、FLAC / MP3 / M4A / WAV / Ogg / Opus / AIFF の追加、1 万曲以上で検証した SQLite (WAL) キャッシュ。
- **再生** — ローカル再生（rodio + symphonia）、キューの自動送り、シャッフル、リピート（オフ / 全曲 / 1 曲）、ボリューム、Windows SMTC のメディアキー連携。
- **ライブラリビュー** — All Tracks（仮想スクロール）、Albums、Artists、Recently Played、フォルダ階層のプレイリストツリー。
- **トラック編集** — ソート可能なカラム、カラムピッカー、インライン ★ 評価、クリック可能なジャンルチップ、全メタデータを編集できる Get Info ダイアログ。
- **CD リッピング** — TOC + MusicBrainz ディスク照会、Cover Art Archive プレビュー、FLAC / ALAC / MP3 320 / WAV への進捗表示付きリッピング。
- **宣言的プレイリスト** — YAML ルール（条件・ジェネレータ・テンプレート）をライブラリにコンパイルし、アプリ内エディタ（検証 / プレビュー / 適用）で操作。
- **アップデート** — 新しい GitHub Release の公開時に、起動バナーと終了時ダイアログで通知。
- **キーボードショートカット** — Space / Enter / J / K / S / R / 音量 / 検索 / Get Info など。
- **ビルド & 開発** — Nix flake によるツールチェーン、タグ push で GitHub Actions が `.exe` + MSI + NSIS インストーラをビルド。

---

### English

Initial public release. A self-contained, iTunes-style music manager that imports / edits / plays / exports your library, rips CDs with MusicBrainz lookup, and builds playlists declaratively from a YAML rules file. A rough list of the main features shipped:

- **Library I/O** — import / export iTunes `Library.xml` (Apple plist format); add FLAC / MP3 / M4A / WAV / Ogg / Opus / AIFF files; SQLite (WAL) cache tested on 10,000+ tracks.
- **Playback** — local playback (rodio + symphonia) with queue auto-advance, shuffle, repeat (off / all / one), and volume; Windows SMTC media-key integration.
- **Library views** — All Tracks (virtualized), Albums, Artists, Recently Played, and a folder-based playlist tree.
- **Track editing** — sortable columns, column picker, inline ★ rating, clickable genre chips, and a Get Info dialog for every metadata field.
- **CD ripping** — TOC + MusicBrainz disc lookup, Cover Art Archive preview, rip to FLAC / ALAC / MP3 320 / WAV with live progress.
- **Declarative playlists** — YAML rules (conditions, generators, templates) compiled into the library, with an in-app editor (validate / preview / apply).
- **Updates** — startup banner + close-time dialog when a newer GitHub Release is published.
- **Keyboard shortcuts** — Space / Enter / J / K / S / R / volume / search / Get Info, etc.
- **Build & dev** — Nix flake toolchain; GitHub Actions builds the `.exe` + MSI + NSIS installers on tag push.

[Unreleased]: https://github.com/tainakanchu/itunes-playlist-viewer/compare/v0.0.4...HEAD
[v0.0.4]: https://github.com/tainakanchu/itunes-playlist-viewer/compare/v0.0.3...v0.0.4
[v0.0.3]: https://github.com/tainakanchu/itunes-playlist-viewer/compare/v0.0.2...v0.0.3
[v0.0.2]: https://github.com/tainakanchu/itunes-playlist-viewer/compare/v0.0.1...v0.0.2
[v0.0.1]: https://github.com/tainakanchu/itunes-playlist-viewer/releases/tag/v0.0.1
