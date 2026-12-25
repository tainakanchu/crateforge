---
title: 内蔵 API サーバー
description: ローカル HTTP API サーバー（トークン / ペアリング）、AI 連携、iPad 等のリモコン Web UI。
---

Crateforge は **ローカル HTTP API サーバー** を内蔵しています。
これを有効にすると、AI エージェント（dj-curator など）との連携や、スマホ / TV / iPad からの再生・リモコン操作ができます。

> 画像は後日追加

## 有効化と待受先

設定の **「モバイル・API」** で API サーバーを有効化します。

- 既定は **OFF**。既定ポートは **8787**。
- 既定では **`127.0.0.1`（ループバックのみ）** で待ち受けます。
- **「LAN 公開」** を有効にすると、同じ Wi-Fi のスマホ / TV / PC のブラウザからアクセスできます。
  接続 URL と **QR コード** が設定に表示されます。

サーバーの停止が確実に完了してから再起動するよう堅牢化されており（`SO_REUSEADDR`）、
「前のサーバーが落ち切らずに起動できない（address in use）」を解消しています。
別の Crateforge が同じポートで待ち受け中のときは同じポートに二重に待ち受けず、空いている別のポートへ切り替えます
（実際のポートは設定の接続 URL に表示され、「8787 は使用中のため 9797 で起動しました」のように切り替えたことも明示されます）。

## 認証・トークン・ペアリング

- アクセスには **トークンが必須** です（設定に表示されるトークン）。トークンは再生成できます。
- カメラの無い端末（Android TV など）向けに **デバイスペアリング** を用意しています。
  `POST /api/pair/start` → `GET /api/pair/poll`（いずれも token 不要）で開始し、
  設定の **「端末を承認」** UI で許可すると、長いトークンを手入力せずに接続できます。

:::caution
書き込み系の操作は **ローカル（同一 PC）からのみ** を前提としています。LAN 公開時のブラウズは読み取り中心です。
:::

## サーバーとして常駐する（トレイ常駐・ヘッドレス起動）

ウィンドウを開かずに、API サーバーを常駐させることもできます。いつも使う PC で裏に置いておく用途や、モニターの無い Linux 機（NAS や Orange Pi など）にライブラリを置いて、スマホ / TV / AI エージェントから使う用途向けです。

```bash
crateforge --server [--headless] [--port N] [--lan | --no-lan] [--data-dir PATH]
```

動き方は、表示があるかどうかで変わります。

- **表示のある環境（Windows / macOS / デスクトップの Linux）: トレイ常駐**。ウィンドウは開かず、トレイ（通知領域・メニューバー）にアイコンを出します。リモート再生・キャストも使えます。
  - ウィンドウは、トレイのメニューの「ウィンドウを開く」（Windows / macOS はアイコンのクリックでも）か、**アプリをもう一度起動する**（ショートカットや exe を開く）と出ます。2 回目の起動は新しいプロセスを作らず、動いているサーバーのウィンドウを開きます。
  - ウィンドウを閉じてもサーバーは動き続けます（ウィンドウの分のメモリは返します）。止めるときはトレイのメニューの「終了」です。
  - ウィンドウが無いあいだも、OS のメディアコントロール（Windows のメディアオーバーレイ・macOS の「再生中」・Linux の MPRIS）に再生中の曲が出て、メディアキーで再生・一時停止・前後の曲・シークを操作できます。
  - ペアリングの要求が来たとき、ウィンドウが開いていれば承認のダイアログが出ます。ウィンドウが無いときは OS の通知と標準出力で知らせます（承認は「ウィンドウを開く」→設定の「モバイル・API」か、下の `crateforge pair approve`）。
  - デスクトップの Linux では、トレイの表示に AppIndicator（`libayatana-appindicator3` など）が要ります。表示できないときもサーバーは動き続けます（ログに残ります）。
- `--server` を付けずに起動したデスクトップ版も、既定ではウィンドウを閉じるとトレイに残ります（設定の「一般」→「閉じたときにトレイに残す」。[表示のカスタマイズ](../customize/#ウィンドウを閉じたときトレイに残す)）。違いは、`--server` では API サーバーが設定に関係なく動き、ウィンドウを開かずに起動することです。
- **表示の無い環境、または `--headless` を付けたとき: ヘッドレス**。GUI（GTK）を初期化しません。Linux で `DISPLAY` / `WAYLAND_DISPLAY` が無いときは、付けなくても自動でヘッドレスになります。

オプション:

- **`--headless`**: 表示があってもヘッドレスで動かします（トレイ・リモート再生なし）。
- **`--port N`** / **`--lan`** / **`--no-lan`**: 待受ポートと LAN 公開を、設定の値の代わりに指定します（指定しなければ設定の値）。
- **`--data-dir PATH`**: ライブラリのデータベース・キャッシュ・ログの置き場所を `PATH` にします。指定しなければデスクトップ版と同じ場所を使うので、同じライブラリをそのまま使えます。
- 設定の「API サーバーを有効にする」が OFF でも起動します。
- 同じデータフォルダで 2 つ目は起動できません（`server.lock` で防ぎます）。
- **通常起動のデスクトップ版が動いているところで `crateforge --server` を起動すると、動いているアプリがそのままサーバーになります**（v0.25.0 までは何も起きませんでした）。API サーバーを `--server` のオプションで起動し直し（設定の「API サーバーを有効化」が OFF でも起動します）、以後はウィンドウを閉じてもトレイに残ります。データフォルダ（`--data-dir`）が違うときは切り替わりません（ログに残ります）。
- **ヘッドレスのサーバーが動いているあいだは、同じライブラリのデスクトップ版を開けません**（「サーバー（crateforge --server）が同じライブラリで動いています」と出て終わります）。同じデータベースへ 2 つのプロセスから書き込んだり、API のポートを取り合ったりしないためです。逆に、デスクトップ版（トレイ常駐も含む）が動いているあいだは、ヘッドレスのサーバーは起動しません。トレイ常駐ならウィンドウもサーバーも 1 つのプロセスなので、この制限はありません。

起動すると（トレイ常駐・ヘッドレスとも）、標準出力に次の行が出ます。

```text
crateforge server listening on http://127.0.0.1:8787 (mode=server, data=/home/you/.local/share/com.tainakanchu.crateforge)
```

LAN 公開が有効なときは、続けてその旨の行も出ます。実際に使っているポートは、データフォルダの `server-port` にも書かれます（サーバーを止めると消えます。強制終了したときは残りますが、`crateforge pair` はそのポートに繋がらなければ設定のポートを使います）。止めるときは **Ctrl+C** か **SIGTERM** です。

Windows でコマンドプロンプト / PowerShell から起動したときは、シェルと同じコンソールを使うため、シェルで押した Ctrl+C でサーバーが止まらないよう Ctrl+C を無視します。止めるときは、トレイ常駐ならトレイのメニューの「終了」、ヘッドレスなら **Ctrl+Break** を押すか、そのコンソールを閉じるか、`taskkill` を使ってください。

トレイ常駐では `GET /api/health` の `mode` は `server`、`capabilities` の `remotePlayback` は `true` です。

ヘッドレス起動では、次の点がデスクトップ版と違います。

- リモート再生（`/api/remote/*`）は再生エンジンが無いため `503` を返します。
- 解析は、`POST /api/tracks/analyze` で投入したときだけ動きます（自動では走りません）。
- `GET /api/health` の `mode` は `server`、`capabilities` の `remotePlayback` は `false` になります。

### ログイン時に自動で起動する

設定の「モバイル・API」の **ログイン時にサーバーとして起動する** を ON にすると、OS にログインしたときに `crateforge --server` が起動します（トレイ常駐。既定は OFF）。端末からも切り替えられます。

```bash
crateforge autostart enable     # ログイン時に crateforge --server を起動する
crateforge autostart disable    # やめる
crateforge autostart status     # enabled / disabled を表示
```

- 登録先は、Windows はこのユーザーの「スタートアップ」（レジストリの `Run`）、macOS は LaunchAgent（`~/Library/LaunchAgents`）、Linux は XDG autostart（`~/.config/autostart`）です。登録するのは、その時点で動いているアプリのパスです（アプリの場所を移したら、もう一度 ON にしてください）。
- 終了コードは成功 0・失敗 1・使い方の誤り 64 です。
- Linux の XDG autostart はデスクトップ環境へのログインで動くものです。モニターの無いサーバー機では効かないので、下の systemd を使ってください。Linux サーバー版（GTK 不要のビルド）には `autostart` がありません（指定すると終了コード 64）。

### 画面なしでペアリングする

承認のダイアログを出す画面が無いので、端末（SSH など）から承認します。

1. スマホ / TV のアプリから、サーバーへ接続しようとします（`POST /api/pair/start`）。端末にコードが表示されます。
2. サーバーの標準出力に、要求が来たことを知らせる行が出ます。

   ```text
   pairing requested: code=K7QM4D device="Pixel 9" — approve with: crateforge pair approve K7QM4D
   ```

3. この PC（サーバー機）の端末で、コードを承認します。

   ```bash
   crateforge pair list                    # 承認待ちの一覧（コード・経過秒・端末名・OS）
   crateforge pair approve K7QM4D          # 承認する（ロールの既定は remote）
   crateforge pair approve K7QM4D --role sync
   ```

`crateforge pair` は、起動中のインスタンスに対して働きます。ヘッドレスのサーバーでも、画面のあるデスクトップ版でも使えます。接続先のポートは `--port` で指定できます。指定しなければ、`--server`（トレイ常駐・ヘッドレス）が書いた `server-port` のポートを試し、繋がらなければ（ファイルが無いときも）設定のポートに繋ぎます。`--server` を付けずに起動したデスクトップ版は `server-port` を書かないので、設定のポートが使用中で別のポートにずれたときは `--port` を付けてください。データフォルダを変えて起動したときは、`pair` にも同じ `--data-dir` を付けてください。

終了コードは次のとおりです。

| コード | 意味 |
| --- | --- |
| 0 | 成功 |
| 1 | そのほかのエラー（管理用シークレットが読めない、サーバーが拒否したなど） |
| 2 | コードが見つからない（期限切れ・承認済みを含む） |
| 3 | 起動中のサーバーに繋がらない |
| 64 | 使い方の誤り（`crateforge --help` で確認） |

Windows の `crateforge.exe` は画面のあるアプリとして作られているため、コマンドプロンプト / PowerShell で直接打つと終了を待たずに次のプロンプトが出ます（出力は同じウィンドウに出ます）。終了コードを使うときは、コマンドプロンプトなら `start /wait crateforge pair approve K7QM4D`、PowerShell なら `Start-Process -Wait -NoNewWindow crateforge -ArgumentList 'pair','approve','K7QM4D'` のように終了を待つか、`.cmd` のバッチファイルから呼んでください。

### 管理 API

`crateforge pair` の中身は管理 API です。curl などから直接使うこともできます。

- `GET /api/admin/pair/pending` — 承認待ちの要求の一覧（`code` / `ageSecs` / `deviceName` / `platform`）
- `POST /api/admin/pair/approve` — `{ "code": "...", "role": "remote" | "sync" }` で承認します（`role` の既定は `remote`）。承認できると `{ "approved": true }`、コードが見つからないときは `404` です。

次の **両方** を満たすときだけ受け付けます。

- この PC 自身からの接続であること（`Host` / `Origin` もこの PC を指していること）。LAN からは `403` です。
- ヘッダ `X-Crateforge-Admin` に、データフォルダの `admin-token` の中身が入っていること。無い・違うときは `401` です。

`admin-token` は API サーバーの初回起動時に自動で作られます（macOS / Linux では本人だけが読める権限）。

```bash
DATA=~/.local/share/com.tainakanchu.crateforge   # --data-dir を使ったときはそのフォルダ
curl -H "X-Crateforge-Admin: $(cat $DATA/admin-token)" \
  http://127.0.0.1:8787/api/admin/pair/pending

curl -X POST -H "X-Crateforge-Admin: $(cat $DATA/admin-token)" \
  -H "Content-Type: application/json" \
  -d '{"code":"K7QM4D","role":"remote"}' \
  http://127.0.0.1:8787/api/admin/pair/approve
```

接続元がこの PC というだけでは足りず、シークレットも求めるのは、`tailscale serve` や cloudflared のように外からの接続を localhost へ転送するトンネルでは、外部からのリクエストもこの PC 自身からの接続に見えるためです。シークレットのファイルは、この PC のユーザーとして読める人だけが読めます。

### パスを付け替える

Windows のデスクトップで作ったライブラリ（`D:\Music\...`）をヘッドレスの Linux サーバー（`/srv/music/...`）へ持っていったときや、音楽用ドライブの文字・マウント先が変わったときは、曲のファイルパスの先頭をまとめて書き換えます。ファイルは動かしません（ライブラリの参照だけを書き換えます）。

- デスクトップ版: **設定 →「ライブラリ」→「パスの付け替え…」**。付け替え元と付け替え先を入れて「プレビュー」を押し、一致した曲数・付け替え先にファイルがある曲数・付け替え例を確かめてから適用します。リンク切れの曲が多いフォルダが候補として出るので、押すと付け替え元に入ります。
- 曲の場所が付け替え元と同じか、付け替え元のフォルダの下にあるときだけ一致します（`D:\Music` は `D:\Musicals` に一致しません）。末尾の区切りは無視します。
- Windows のパス（`D:\…`、`\\NAS\share`）は大文字小文字を区別せず、`\` と `/` のどちらも区切りとして扱います。Windows と Linux / macOS の間で付け替えるときは、残りの部分の区切りも付け替え先に合わせます。
- 付け替え先のパスを別の曲が使っているときは、その曲は付け替えずに飛ばします。整理先フォルダが付け替え元の下にあれば、一緒に書き換えます。
- 操作履歴に 1 件として残り、元に戻せます（今も付け替え先にある曲だけを戻します）。

画面の無いサーバーでは CLI か管理 API を使います（起動中のサーバーに対して働きます。接続先・`--data-dir` の扱いは `crateforge pair` と同じです）。

```bash
crateforge relocate suggest                                   # リンク切れの曲が多いフォルダ（付け替え元の候補）
crateforge relocate --from 'D:\Music' --to /srv/music --dry-run # プレビュー（書き換えない）
crateforge relocate --from 'D:\Music' --to /srv/music           # 書き換える
```

終了コードは 0 = 成功、3 = サーバーに繋がらない、1 = それ以外（付け替え元が相対パスなど）です。

- `POST /api/admin/library/relocate` — `{ "from": "...", "to": "...", "dryRun": true }`。`dryRun` を省略するとプレビューです（書き換えるときは `false` を指定）。応答は `matched`（一致した曲数）/ `exists` / `missing`（付け替え先にファイルがある / 無い曲数）/ `conflicts`（飛ばす曲数）/ `updated`（書き換えた曲数）/ `samples` と `conflictSamples`（`{trackId, from, to, exists}` を最大 20 件）/ `libraryRoot`（整理先フォルダも書き換えるとき `{from, to}`）。入力の誤りは `400` です。
- `GET /api/admin/library/relocate/suggestions` — 付け替え元の候補 `[{ "prefix": "...", "count": 12 }]`

ライブラリ全体を書き換える操作なので、ペアリングの承認と同じ管理 API（上の「管理 API」の条件）に置いています。

### systemd で常駐させる

`~/.config/systemd/user/crateforge.service`:

```ini
[Unit]
Description=Crateforge API server
After=network-online.target

[Service]
ExecStart=/path/to/crateforge --server --lan
Restart=on-failure

[Install]
WantedBy=default.target
```

```bash
systemctl --user daemon-reload
systemctl --user enable --now crateforge
journalctl --user -u crateforge -f     # ペアリング要求の行もここに出ます
loginctl enable-linger $USER           # ログアウト後・再起動後も動かし続ける
```

### 外から使うときの注意

:::caution
`tailscale serve` や cloudflared のように、外からの接続を localhost へ転送する方法は使わないでください。転送された接続はこの PC 自身からの接続（ループバック）として扱われ、トークン無しで書き込み系の API まで通ってしまいます。
外から使うときは、`--lan`（LAN 公開）で待ち受けて、tailnet の IP などで **LAN 公開のポートへ直接** 接続してください。この経路はトークンが必須です。
:::

### 制限

- 今のバイナリは GTK / WebKitGTK の共有ライブラリにリンクしています。ディスプレイが無くても起動できますが、ライブラリ自体はインストールされている必要があります。GTK を必要としない軽量ビルド（Orange Pi などの aarch64 サーバー向け）は今後用意する予定です。
- ヘッドレスではリモート再生は使えません（上記。トレイ常駐では使えます）。

## AI 連携（読み書き API）

ライブラリ・解析データ・プレイリストを読み書きできる REST API を公開します。主なエンドポイント:

### 読み取り

- `GET /api/health` — サーバーの素性 + 現在の曲数。`mode`（`desktop` / `server`）・`pid`・`capabilities`（`remotePlayback` / `analysis` / `transcode`）も返します
- `GET /api/events` — Server-Sent Events。`library-changed`・`analysis-progress`・`now-playing-changed`・`rip-progress` などのイベントを、デスクトップの画面へ送るのと同じ名前・内容で流します（認証はほかの GET と同じ。`pairing-requested` はこの PC 自身からの接続にだけ流します）
- `GET /api/tracks`（`?q` 検索、`?album` 部分一致、`?genre` ジャンルタグの完全一致、offset/limit）。`?albumExact=true` を付けると `album` を完全一致で絞ります
- `GET /api/tracks/{trackId}` / `POST /api/tracks/by-ids`（ID 列 → 曲。読み取り専用なので LAN からもトークン付きで使えます）
- `GET /api/tracks/{trackId}/stream` — 音源の配信（`?native=true` 端末で再生できる形式は無変換 / `?original=true` 原本 / `?fmt=aac&br=192` AAC 変換）
- `GET /api/tracks/{trackId}/analysis` — 解析結果（未解析なら null）
- `GET /api/tracks/{trackId}/similar` — 類似曲
- `GET /api/now-playing` — DJ アシストの今の曲（取得元・一致した `trackId`・候補）とこのセッションの履歴
- `GET /api/stats` / `GET /api/genres` / `GET /api/albums`
- `GET /api/playlists` / `GET /api/playlists/{id}`（スマート条件 `smartCriteria` を含む） / `GET /api/playlists/{id}/tracks`
  （スマートプレイリストの `trackCount` は条件のライブ評価の件数です）

曲の指定は常に **`trackId`** です（パス・ボディとも）。曲 JSON の `id` は `trackId` の**非推奨の別名**（値は同じ）です。
以前のバージョンは `id` に内部の行番号を返しており、`trackId` とは別の値でした。新しく書くクライアントは `id` を使わないでください。

曲を返す API（`/api/tracks` 系・`/api/tracks/by-ids`・`/api/tracks/lookup`・`/similar`・`/api/playlists/{id}/tracks`・
`PATCH /api/tracks/{trackId}` の応答）の `bpm` は、常に **実効 BPM**（タグの BPM、無ければ解析 BPM）です。
タグの値そのものが要るときは `?effectiveBpm=false` を付けて明示してください（sync ロールのトークンも常にタグの値）。
同期（取り寄せ・書き戻し）は解析値をタグとして保存しないよう、必ず `?effectiveBpm=false` を付けて要求します。

タグにアーティスト / アルバムが無い曲は、フォルダ名などで補わず空のまま扱います（曲名はファイル名で補います）。
`GET /api/artists` はそのような曲を `artist: ""` の 1 件にまとめて末尾に返します。
`GET /api/albums` はアルバムの無い曲を、**アーティストごと**（アーティストも無い曲は**ファイルの親フォルダごと**）の
`album: ""` の行に分けて末尾に返します。その行には `albumKey` が付き（フォルダごとの行には親フォルダの `folderPath` も付きます）、
`GET /api/tracks?albumKey=<albumKey>` でその行の曲だけを取得できます
（「不明なアーティスト」「不明なアルバム」といった表示名はクライアント側で付けてください）。
アーティストの無い曲は `GET /api/tracks?artist=`（空）、アルバムの無い曲全部は `GET /api/tracks?album=&albumExact=true` でも取得できます。
アルバムアーティストのタグが無い曲は、取り込み時にアーティストをアルバムアーティストにします（ライブラリの値だけで、ファイルには書きません）。

クエリの真偽値は `true` / `false` のほか `1` / `0` も受け付けます。
クライアントが `Accept-Encoding: gzip` を送ると、大きな JSON 応答（全曲一覧など）は gzip 圧縮して返します。

### 書き込み（メタデータ）

- `PATCH /api/tracks/{trackId}` — name / artist / album / genre / year / bpm / rating / composer / comments などを部分更新。
  name / artist / album / genre / year / composer / comments などは実ファイルのタグへ書き戻し、`rating` / `disabled` / `playCount` / `skipCount` は DB のみ。
  `rating` は 0〜100 で、範囲外は `400`（何も更新されません）。`rating` だけの更新では `dateModified` は進みません。
  並べ替え用の読み `sortName` / `sortArtist` / `sortAlbum` / `sortAlbumArtist` も更新でき（`""` で未設定に戻す）、タグにも書き戻します。
  アルバムアーティストのタグが無い曲では、`albumArtist` がアーティストと同じあいだはタグに書きません。`albumArtist` を指定した `PATCH` なら、アーティストと同じ値でも書きます。
- `PATCH /api/tracks`（`{trackIds, edit}` または `{persistentIds, edit}`） — 複数曲の一括更新。`trackIds` と `persistentIds` はどちらか一方だけ指定します（両方・どちらも無しは `400`）。
  見つからない曲は `notFound` に指定した値（trackId / persistentId）で返ります。
- `PATCH /api/tracks/batch`（`[{ trackId, edit, expect? }, ...]`） — 曲ごとに違う編集をまとめて適用。`edit` / `expect` は単体の `PATCH` と同じ形です。
  入力の誤り（範囲外の `rating` など）が 1 件でもあれば何も書かずに `400`（`index` が誤りの位置）。
  応答 `{ updated, results }` の `results` は送った順に `{ trackId, status, fileWriteFailed, relocateFailed, error? }` で、
  `status` は単体の `PATCH` が返すステータス（`200` / `404` / `409` / `500`）。1 曲が失敗しても残りは続けます。
- `POST /api/tracks/genre-tags/add` / `/remove` — ジャンルタグを末尾に一括で増減。

**取り違え防止（任意）**: `PATCH /api/tracks/{trackId}` はヘッダー `If-Match: <persistentId>`、
またはボディの `expect: { persistentId?, name?, artist?, album? }` を受け付けます。対象曲と食い違うと**何も書かずに `409`** を返し、
本文の `track`（`trackId` / `persistentId` / `name` / `artist` / `album`）で実際に指していた曲を知らせます。
`PUT` / `DELETE /api/tracks/{trackId}/artwork` も `If-Match` を受け付けます。
スクリプトで多数の曲を書き換えるときは、`persistentIds` による一括更新か、`If-Match` / `expect` 付きの単体更新を推奨します。

メタデータの書き込みは DB 更新に加えて **実ファイルの ID3 / Vorbis / MP4 タグへ書き戻し**、
GUI に即時反映します。書き戻しの処理はデスクトップ GUI の編集と共通です。
ファイルの値が既に同じ項目には手を付けません（複数のアーティスト・ジャンルなどは、その項目を変えない限り残ります）。
整理先フォルダ（自動整理）が設定されているときは、GUI の編集と同じく編集後のメタデータで
**フォルダ移動 + リネーム** も行い、レスポンスの `locationPath` は移動後のパスになります
（移動に失敗しても編集自体は成功扱いで、`relocateFailed` で知らせます）。

書き戻しには **BPM** と **Key** も含まれます（デスクトップの編集と同じ扱い）。

- **BPM** — TBPM（ID3v2）/ tmpo（MP4）/ `BPM`（Vorbis Comments）へ整数で書きます。
  曲自身の BPM を優先し、未設定なら解析結果を使います。
- **Key** — 実効キー（手動上書きがあればそれ、無ければ解析結果）を **InitialKey**（ID3v2 TKEY / MP4 initialkey / Vorbis INITIALKEY）へ、
  Camelot ではなく音楽表記（`Am` など）で書きます。

### 解析の実行

- `POST /api/tracks/analyze`（`{trackIds, force?}`） — 指定曲の BPM / Key / Energy / 類似度解析をバックグラウンドキューへ投入し、`202` で `queued`（積んだ件数）などを返します。解析済みの曲は `force: true` でない限り積みません。1 リクエスト最大 1000 件。ループバック専用（LAN からは `403`）。
- `GET /api/analysis/status` — 解析の進捗（`analyzed` / `total` / キュー残数 `pending`）。投入後のポーリングに使います。

他のデバイスで計算済みの解析結果を取り込む同期用の `POST /api/analysis` とは別物です。進捗はデスクトップ GUI にも通常どおり表示されます。

### 変換して置き換え

曲を別フォーマットへ変換し、**同じ曲のまま**（ID・レート・再生回数・プレイリスト・編集したタグはそのまま）新しいファイルへ付け替えます。ファイルを移動・削除するため **ループバック専用** です（LAN からはトークン・ロールに関係なく `403`）。

- `POST /api/convert-replace`（`{trackIds, format?, bitrateKbps?, original?}`） — バックグラウンドのジョブを開始し、`202` で `{jobId, total}` を返します。`format` は `mp3`（既定）/ `aac` / `opus` / `flac` / `alac` / `wav`、`bitrateKbps` は非可逆の場合のみ（MP3 の既定は 320）。`original` は元ファイルの扱いで `trash`（既定、OS のゴミ箱）か `replaced`（`_replaced/<日付>/` に残す）。1 リクエスト最大 5000 件。ジョブは 1 つずつ順に実行されます。
- `GET /api/convert-replace/{jobId}` — `state`（`queued` / `running` / `done` / `failed`）、`done` / `total`、`counts`（`ok` / `skipped` / `failed`）と曲ごとの `results`。

`results` の各要素は `trackId`、`status`（`ok` / `skipped` / `failed`）、`reason`（`already_target_format` / `no_file` / `encode_failed` / `decode_failed` / `duration_mismatch` など）、`warnings`（`lossy_to_lossy` = 非可逆 → 非可逆、`trash_failed` = ゴミ箱へ移せず `_replaced` に退避）、`sourceCodec` / `sourceLossless`（実ファイルから判定）、`newLocationPath`、`original`（`{kind: "trashed" | "moved" | "keptShared" | ...}`）を持ちます。

- 変換先と同じコーデックで、ビットレートも同じか低い曲（MP3 320 → MP3 320 など）は何もせず `skipped` にします。非可逆 → 非可逆は拒否せず警告だけ付けます。
- 付け替える前に新しいファイルを最後までデコードし、長さが元とほぼ同じかを確かめます。失敗した曲は元ファイル・曲の情報に手を付けません。
- 他の曲も参照している元ファイルは移動しません。
- 対象を絞り込むには、曲の `codec`（`ALAC` / `AAC` / `FLAC` / `MP3` …）・`bitrateKbps`・`bitDepth` を使えます（ジョブ自体も実ファイルでコーデックを判定するので、候補をそのまま渡しても構いません）。

### 取り込み（ファイル / フォルダ）

この PC にある音声ファイル・フォルダをライブラリへ取り込みます。GUI の「取り込み」と同じ処理で、整理先フォルダの設定（コピーして整理する / その場で参照する）もそのまま使います。この PC のパスを読むため **ループバック専用** です（LAN からはトークン・ロールに関係なく `403`）。

- `POST /api/import/plan`（`{paths}`） — 取り込み前の確認。フォルダを再帰的に走査して各ファイルのタグを読み、ライブラリと照合します（何も書き込みません）。`{total, counts, items}` を返し、`counts` は `new` / `duplicate` / `samePath` / `broken` の件数です。`items` の各要素は `path`、`title` / `artist` / `album` / `durationMs`、`hits`（一致した取り込み済みの曲。`trackId`・`name`・`artist`・`album`・`locationPath`・`kind` = `exact` / `probable` / `weak` など）、`alreadyImportedSamePath`、`registeredPath`、`sourceBroken` に加えて、既定の扱い `suggestedAction`（`import` / `skip`）とスキップ理由 `skipReason`（`same_path` / `broken` / `duplicate` / `null`）を持ちます。
- `POST /api/import` — 取り込みを実行し、終わってから結果を返します。ボディは次のどちらか一方です。
  - `{paths, duplicates?, importBroken?}` — 計画を立てて既定の扱いで取り込みます。同じパスが登録済みのファイル（`same_path`）、ゼロ埋め破損の疑いがあるファイル（`broken`）、別ファイルとして取り込み済みの曲と `exact` / `probable` で一致したファイル（`duplicate`）は取り込みません。`duplicates: "import"` で一致があっても別の曲として取り込み、`importBroken: true` で破損の疑いがあるファイルも取り込みます。`weak` の一致だけなら取り込みます。
  - `{items}` — ファイルごとに `{path, action, replaceTrackId?}` で指示します。`action` は `import` / `skip` / `replace`（`replaceTrackId` の曲のファイルをこのファイルへ差し替える。ID・レート・再生回数・プレイリストはそのまま）。

応答は `imported` / `skipped` / `replaced` / `failed` の件数と、ファイルごとの `results`（`path`、`action`、`ok`、`error`、`trackId`、`newPath`、`oldFileMovedTo`）です。`paths` 指定のときは、計画の時点で取り込まないと決めたファイルを `planSkipped`（`path`、`reason`、`trackIds`、`registeredPath`）で返します。

- `paths` は絶対パスで 1 リクエスト最大 1000 件、扱えるファイルは最大 20,000 件です。相対パス・存在しないパス・空の配列は `400` です。
- 別アルバムに収録された同じ曲（同じアーティスト・曲名・長さ）は `probable` の一致になり、既定では取り込みません。アルバム単位でそろえたいときは先に `/api/import/plan` で一致の内容を確かめ、`duplicates: "import"` か `items` で指定します。
- リクエストは取り込みが終わるまで応答しません。大量に取り込むときはフォルダ単位に分けてください。
- ループバック専用のエンドポイント（取り込みと「変換して置き換え」）は、`Host` が `localhost` / `127.0.0.1` / `[::1]` でないリクエストと、ループバック以外の `Origin` が付いたリクエストも `403` にします。`http://127.0.0.1:<ポート>` か `http://localhost:<ポート>` で呼んでください。

### CD 取り込み

この PC（サーバー）の CD ドライブから、画面なしで CD を取り込みます。デスクトップの「CD を取り込む」と同じ処理です。

- `GET /api/disc/drives` — CD ドライブの一覧 `{ drives, default }`。
- `GET /api/disc?device=` — ディスクが入っているか（`present`）と、入っていれば TOC（`toc`: `musicbrainzId`・`trackCount`・`trackLengthsSec`・`offsets` など）。
- `GET /api/disc/lookup?device=` — MusicBrainz のリリース候補 `{ toc, source, candidates }`。disc id で照会し、見つからなければ TOC で照会します（`source` は `discId` / `toc` / `null`）。ディスクが読めなければ `404`、MusicBrainz に届かなければ `502`。
- `POST /api/rip`（`{device?, format?, tracks?, release?, trackActions?, outputDir?, addToLibrary?}`） — 取り込みを開始し、`202` で `{jobId, job}` を返します。`format` は `flac`（既定）/ `mp3` / `alac` / `wav`、`tracks` は 1 始まりのトラック番号（空ならリリースの全トラック）、`release` は `/api/disc/lookup` の候補をそのまま渡します（無ければ「Track 01」のような名前になります）。`trackActions` は取り込み済みの曲の扱いで、`{position, action: "import" | "skip" | "replace", replaceTrackId?}` です。
- `GET /api/rip` — 取り込みの状態。`state`（`idle` / `running` / `done` / `failed` / `cancelled`）、`source`（`desktop` / `api`）、トラックごとの `tracks`（`position`・`label`・`state`・`percent`・`stage`・`outputPath`）、`error`、`addedTracks` / `replacedTracks`、ライブラリへ足した曲の `importedTrackIds` など。
- `POST /api/rip/cancel` — 取り込みの中止を要求します（`202`）。次のトラックの前で止まります（Linux / macOS は読み取り中のトラックも止めます）。それまでに取り込んだトラックは残ります。取り込み中でなければ `409`。

- `device` を省くと先頭のドライブを使います。`/api/disc/drives` に出てこないドライブは `400` です。
- 出力先 `outputDir` を省くと、ライブラリのルート（整理先フォルダ）へ整理してライブラリに追加します。整理先が未設定なら `400` です。`outputDir`（絶対パス）を指定できるのはこの PC からの呼び出しだけです（LAN からは `403`）。
- 取り込みは同時に 1 つだけです。デスクトップの画面から取り込んでいる間も含めて、取り込み中に `POST /api/rip` すると `409`（`job` に今の状態）を返します。
- 進捗は `GET /api/events` の `rip-progress`（`start` / `trackStart` / `trackProgress` / `trackDone` / `done`）でも届きます。API から始めた取り込みが失敗・中止で終わると `error` が届きます。
- LAN から開始・中止できるのは sync ロールのトークンだけです（remote ロールは `403`。状態やディスクの情報は読めます）。
- GTK を含まないサーバー専用ビルドでは CD を取り込めません（`/api/disc*` と `POST /api/rip` は `501`）。

### プレイリスト

- `POST /api/playlists` — 新規作成
- `POST /api/playlists/{id}/tracks` — 曲を追加
- `DELETE /api/playlists/{id}/tracks/{trackId}` — 曲を 1 件外す

API 経由の変更は `library-changed` イベントで起動中アプリの UI に即時反映されます。
続けて何件も書き込んだときは、UI の更新を 0.5 秒あたり 1 回程度にまとめます。

**UI への反映を後回しにする**: 書き込み系のリクエストに `?notify=false` を付けると、そのリクエストでは UI に知らせず、
変更があったことだけを覚えておきます。最後に `POST /api/library/notify` を送ると、覚えておいた分をまとめて 1 回反映します
（応答 `{ notified, artworkChanged }`。覚えた分が無ければ何もしません）。大量の書き込みをスクリプトで流すときに使います。

### 操作履歴と元に戻す

デスクトップと API の変更は操作履歴に残ります（API は 1 リクエスト = 1 件、出所は `api`）。

- `GET /api/activity`（`?limit=50`（最大 200）、`?beforeId=`） — 新しい順の一覧 `{ items }`。各要素は `id` / `createdAt` / `source`（`desktop` / `api` / `sync`（母艦への書き戻し・送信・退避））/ `kind` / `summary` / `itemCount` / `undoState`（`available` / `unavailable` / `undone`）/ `undoReason` など。LAN からもトークン付きで読めます。
- `GET /api/activity/{id}` — 上記に `changes: [{ target, field, before, after }]` を加えた詳細。無ければ `404`。LAN からも読めます。
- `POST /api/activity/{id}/undo`（ボディ任意 `{ "partial": true }`） — 現在の状態に逆の変更を適用します。成功は `200 { status: "undone", activity, reverted, skipped }`。
  対象がその後に変わっていたら何もせず `409 { error, conflicts: [{ target, field, expected, current, reason }], revertable }`（`partial: true` なら一致する項目だけ戻す）。
  取り消し済み・戻せない記録も `409`、無ければ `404`。**ループバック専用**（LAN からは `403`）。

### AI 選曲（dj-curator）

このリポジトリは Claude Code の **plugin marketplace** にもなっています。

```text
/plugin marketplace add tainakanchu/crateforge
/plugin install dj-curator@crateforge

# コンセプトから選曲の叩き台を生成
/dj-curator:build-set 夏の夕暮れの chill house、90分、ゆるめスタート
```

AI は **候補プールの選定に集中** し、**曲順は GUI で人間が詰める** 方針です。
詳細は [dj-curator の README](https://github.com/tainakanchu/crateforge/tree/main/plugins/dj-curator) を参照してください。

## サーバー名

設定の **「モバイル・API」** で **サーバー名** を付けられます。モバイル / TV のサーバー一覧に表示される名前で、未設定（空欄）のときはこの PC のホスト名です（`/api/health` の `name` と mDNS の TXT にも使われます）。


## キャスト用メディア URL

[Google Cast 再生](../playback/)のために、キャスト端末が音源を取得するエンドポイント `GET /api/cast/media/{ticket}` があります（`HEAD` と `Range` に対応）。

- **Cast 専用** で、LAN トークンではなく **短命の Media Ticket**（1 曲に束縛・期限付き・失効可能）で認証します。
  チケットが不正 / 期限切れ / 失効のときは `404` を返します。
- チケットは曲の切り替え・切断・アプリ終了で失効します。LAN トークンはキャスト端末に渡りません。
- このパスの `GET` / `HEAD` 以外のリクエストは、通常どおりトークンが必要です。

## iPad 等のリモコン Web UI

LAN 公開を有効にすると、**同一オリジンのリモコン Web UI**（`http://PC-IP:PORT/`）をブラウザで開けます。
iPad などから「PC で再生（リモコン）」と「この端末で再生」を切り替えられます。
iOS は **「ホーム画面に追加」で全画面アプリ化（PWA）** できます。

リモコンには **再生 / 一時停止・前後・シーク・音量スライダー・シャッフル / リピートのトグル** があり、
状態は `GET /api/remote/state`（音量 / シャッフル / リピートを含む）、操作は `POST /api/remote/*`
（`play` / `pause` / `resume` / `next` / `prev` / `seek` / `volume` / `shuffle` / `repeat` など）で行います。
停止後の `resume` はキューの現在位置の曲から再生し直します。キューの任意の位置から再生するには
`POST /api/remote/play-at`（`{index}`。`GET /api/remote/queue` の `trackIds` に対する位置）を、
キューを置き換えてすぐ再生するには `POST /api/remote/set-queue` に `play: true` を付けます。

Web UI にはデスクトップ本体に近い **キーボードショートカット** があり、`?` で一覧を開けます
（`Space` 再生 / 一時停止、`J` / `K` 前後、`Shift + ←` / `Shift + →` 5 秒シーク、`S` シャッフル、`R` リピート、
`Ctrl + ↑` / `Ctrl + ↓` 音量、`/` と `Ctrl + F` 検索、`Ctrl + L` ライブラリへ戻る、`↑` / `↓` でリスト選択）。
「この端末で再生」しているときも、シャッフル / リピート / 音量を Web UI 側で操作できます。
