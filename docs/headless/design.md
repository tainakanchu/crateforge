# ヘッドレス（サーバー常駐）起動 設計メモ — #88 P0 / P1a

`crateforge --server --headless` で、ウィンドウも GUI ツールキットも使わずに API サーバーだけを常駐させるための
設計判断と、承認まわりの脅威モデル。実装の現状と食い違ったらこのファイルを更新する。
ユーザー向けの手順は `website/src/content/docs/guide/api-server.md`（「サーバーとして常駐する（ヘッドレス起動）」）。

## 1. 方針

- **単一バイナリ・単一プロセス**。サーバー用に別のバイナリや別のプロセス（デーモン + GUI クライアント）を作らない。
  同じ `crateforge` が、起動引数で「デスクトップ」か「サーバー」かを選ぶ。API・DB・解析・変換配信のコードは両方で共通。
- **ヘッドレス時は Tauri の `App` を作らない**。Linux の Tauri（tao / wry）は起動時に GTK を初期化し、
  表示サーバーが無いと panic するため。`AppHandle` が無くても動くよう、API サーバー・解析ワーカー・CD 取り込み・
  ffmpeg の解決を `AppCtx` / `EventSink` に切り離した（P0。デスクトップの挙動は変えていない）。
- データの置き場所はデスクトップと同じ（`dirs` クレート + `identifier`、`--data-dir` で全部その下へ）。
  同じライブラリをそのまま使える。
- 追加だけで、既存の仕様は変えない（`/api/health` の既存フィールド、トークン・ペアリングの仕様など）。

## 2. モード判定（`src-tauri/src/cli.rs`）

起動引数は手書きのパーサで解く（オプションが数個なので clap は入れていない）。

| 引数 | 動作 |
| --- | --- |
| なし / ファイルパス / 未知のフラグ | 従来どおりデスクトップ起動（「このアプリで開く」のパスや OS が付けるフラグで止めない） |
| `--data-dir PATH`（`--server` 無し） | デスクトップ起動。データ（DB・キャッシュ・ログ・WebView のデータ・ウィンドウの位置）を `PATH` の下に置く |
| `--server`（`--headless` 付きでもよい） | サーバー常駐（トレイ常駐かヘッドレス。下記） |
| 先頭が `pair` | `pair list` / `pair approve`（起動中のインスタンスへの管理操作） |
| 先頭が `autostart` | `autostart enable` / `disable` / `status`（ログイン時の自動起動。デスクトップビルドのみ） |
| `--help` / `--version` | 表示して終了 |

- 使い方の誤りは終了コード 64。`pair` は 0（成功）/ 2（コードが見つからない）/ 3（サーバーに繋がらない）/ 1（そのほか）。
- `--server` の動かし方は `cli::server_launch` で決める。ヘッドレスにするのは、`--headless` が付いているとき、
  Linux / BSD で `DISPLAY` も `WAYLAND_DISPLAY` も空のとき（`should_run_headless`。Windows / macOS は環境変数を見ない）、
  またはサーバー専用ビルドのとき。それ以外（表示のあるデスクトップビルド）は**トレイ常駐**（§4b）。
- `autostart` は 0（成功）/ 1（失敗）。サーバー専用ビルドでは案内を出して 64。
- Windows のリリースビルドはコンソールが無い（`windows_subsystem = "windows"`）ので、CLI の出力先が無いときだけ
  親プロセスのコンソールへつなぐ（`AttachConsole`）。

## 3. 実行コンテキスト（`app_ctx.rs`）

- **`AppCtx`**: 各ディレクトリ（data / local data / cache / resource）、`EventSink`、`RunMode` をまとめた `Arc`。
  デスクトップでは `AppCtx::from_app`、ヘッドレスとテストでは `AppCtx::headless`。
- **`EventSink`**: イベントの送り先。デスクトップでは従来どおり `app.emit`（WebView）と broadcast の両方へ、
  ヘッドレスでは broadcast だけへ流す。名前とペイロードは WebView へ送るものと同じ。
  broadcast の購読者は、`GET /api/events`（SSE）と、ヘッドレスの標準出力（`pairing-requested` の表示）。
- `RunMode`（`desktop` / `server`）は `GET /api/health` の `mode` に出る。ほかに `pid` と、
  `capabilities`（`remotePlayback` = 再生エンジンがある / `analysis` = 解析ワーカーがある / `transcode`）も返す。
- デスクトップ専用のサービス（再生エンジン・Cast・DJ アシストの今の曲）は `ApiServices::desktop` / `now_playing`
  が `None` のときは作らない。`/api/remote/*` は 503（`remote playback is not available in server mode`）。
- 解析ワーカー（`Analyzer`）は作るが、起動時に自動で走らせない。`POST /api/tracks/analyze` で投入されたときだけ動く
  （CPU の弱いサーバー機で常時 1 コアを使わないため）。

## 4. サーバー常駐の流れ（`server_mode.rs`）

1. ディレクトリを解決する。
2. `<データ>/server.lock` を OS のファイルロックで排他する（二重起動の防止。異常終了してもロックは残らない）。
   同じデータで 2 つのサーバーが動くと、ポート・解析ワーカー・ペアリングのセッション（プロセスのメモリ上）が分かれてしまう。
3. ログ（`crateforge.log` + panic フック）→ `AppCtx::headless` → DB を開く（初回はマイグレーション）→ 有効トークンを読み込む。
4. 設定のポート・LAN 公開を読み、`--port` / `--lan` / `--no-lan` で上書き。設定の「API サーバーを有効にする」は見ない
   （サーバー常駐なので OFF でも起動する）。LAN 公開でトークンが無ければ作る（デスクトップの自動起動と同じ手順）。
5. API サーバーを起動し、起動行を標準出力とログへ出す:
   `crateforge server listening on http://127.0.0.1:<port> (mode=server, data=<データフォルダ>)`。
   **この行の形式は固定**（e2e テストや運用スクリプトが実ポートを読む）。
   実際に bind したポートは `<データ>/server-port` に書く（`--server`（ヘッドレス・トレイ常駐、`RunMode::Server`）のときだけ。停止時に消す。設定のポートが使用中でフォールバックしたときも実ポートが分かる）。`--server` なしのデスクトップ版は書かない（終了時に stop を通らず古い値が残る・同じデータフォルダのヘッドレスの値を上書きするため）。
6. `pairing-requested` を標準出力とログに出す:
   `pairing requested: code=… device=… — approve with: crateforge pair approve CODE`。
   端末名は相手の申告なので Debug 表記（制御文字をエスケープ）で出す。購読はサーバー起動より前に始める（取りこぼし防止）。
7. Ctrl+C / SIGTERM で `ServerControl::stop` して終了コード 0。

## 4b. トレイ常駐（P1b、`desktop_mode.rs`）

表示のある環境のデスクトップビルドで `--server`（`--headless` 無し）を付けると、Tauri の App をウィンドウ無しで起動する。

- **メインウィンドウはコードで作る**。属性は `tauri.conf.json` の `app.windows`（label `main`、`create: false`）に残し、
  Tauri の自動生成と同じ `WebviewWindowBuilder::from_config` で作る。通常起動は setup の先頭で作る（以前の自動生成は
  setup の直前だったので、順序もほぼ同じ）。window-state プラグインはウィンドウの生成時に復元するので、そのまま効く。
  capabilities の `windows: ["main"]` も同じ label なのでそのまま。
- トレイ常駐では、ウィンドウを作らずトレイアイコン（`tray-icon` feature）を出す。メニューは「ウィンドウを開く」「終了」、
  左クリックでも開く（Linux の AppIndicator はクリックを通知しないのでメニューから）。トレイを作れない
  （Linux で AppIndicator のライブラリが無い → tray-icon が panic する）ときは、ログと stderr に残してサーバーは続ける。
- API サーバーは設定の「有効」に関係なく起動し、ポート・LAN 公開は起動引数が優先（`LaunchState::server` を `commands::api::server_args` で読む。
  決め方はヘッドレスと共通の `server_mode::resolve_listen`）。設定画面から LAN・トークン・ポートを変えて再起動しても、
  上書きは続く（`effective_config`）。起動できなければ終了コード 1。
- `AppCtx` の mode は `Server`。再生エンジン（`DesktopServices`）は生きているので `remotePlayback` は true。
- 起動行はヘッドレスと同じ形式で標準出力とログへ。ペアリング要求の行も同じ形式で常に出し、メインウィンドウが無いときは
  OS 通知（`tauri-plugin-notification`。トレイ常駐のときだけ登録）も出す。ウィンドウがあればフロントの承認ダイアログ。
- 閉じたとき: トレイ常駐では `RunEvent::ExitRequested` の `code` が `None`（最後のウィンドウを閉じた）なら `prevent_exit`。
  ウィンドウは通常どおり破棄されるので WebView のメモリは返る。通常起動は従来どおり終了（`should_prevent_exit`）。
  トレイの「終了」は API サーバーを止めてから `app.exit(0)`。
- **single-instance**: 2 回目の起動の argv に `--server` があれば何もしない。それ以外はメインウィンドウを出す（無ければ作る）→
  「このアプリで開く」のパスを `open_with::receive` へ（`classify_second_instance`）。メインウィンドウが破棄されたら
  `PendingOpen` の「フロント準備済み」を戻すので、ウィンドウが無いときに届いたファイルは次のフロントがマウント時に取り出す。
- OS のメディアコントロール（SMTC / MPRIS / Now Playing）は WebView を通さない（#324）。`smtc::sync_worker` がバックエンドの
  再生状態（`PlaybackCoordinator`）を 500ms ごとに読み、変わったときだけ OS へ送る。ボタンは `smtc::run_action` が
  バックエンドの再生操作（GUI・Remote API と同じ。キューもバックエンド）で処理する。Windows の SMTC は HWND に結び付くので、
  メインウィンドウではなくメインスレッドに作った非表示のウィンドウ（プロセスが終わるまで残す）に結び付ける（実機未確認）。
- **`server.lock` はデスクトップも取る**（通常起動・トレイ常駐とも。setup の先頭、single-instance の転送より後）。
  ヘッドレスのサーバーが同じデータで動いていれば、ダイアログ（「サーバー（crateforge --server）が同じライブラリで動いています。
  止めてから開いてください。」）を出し、閉じたら終了コード 1。このときは何も初期化せず、終了時の保存（再生キュー）もしない。
  ロックファイルを作れない環境では、警告をログに出して従来どおり起動する。

## 4c. ログイン時の自動起動（`autostart.rs`）

- `auto-launch` クレートを直接使う（`tauri-plugin-autostart` は `AppHandle` が要り、Tauri を起動しない CLI から使えない。
  プラグインの中身も `auto-launch`）。登録名は `Crateforge`、引数は `--server`。
- Windows は HKCU の `Run`（管理者権限不要）、macOS は LaunchAgent、Linux は XDG autostart。
- 登録するパスは `current_exe`（AppImage は `$APPIMAGE`）。Windows のポータブル版の自己更新は同じパスの exe を差し替えるので
  登録はそのまま使える。アプリを移動したら登録し直す必要がある（起動時に自動で書き換えはしない。開発ビルドなど別の
  コピーを起動しただけで登録先が変わるのを避けるため）。
- 状態は OS の登録をそのまま読む（DB には持たない）。Tauri コマンド `get_autostart` / `set_autostart`、
  CLI `crateforge autostart enable|disable|status`。
- 表示の無い Linux サーバーでは XDG autostart は効かない（ガイドで systemd を案内）。

## 5. 管理 API と admin-token の脅威モデル（`api/admin.rs`）

### 問題

ヘッドレスには承認ダイアログを出す画面が無いので、この PC の CLI からペアリングを承認したい。
承認は起動中プロセスのメモリ上のペアリングセッションに対して行うものなので、DB を直接書き換えても意味が無く、
起動中のサーバーの API を叩く必要がある。

既存の `auth_guard` は、ループバックからの接続を**無条件で通す**（トークン不要）。ここに承認 API を載せると危ない。
`tailscale serve` や cloudflared のように、外から来た接続を localhost へ転送するトンネルでは、
外部からのリクエストも接続元が 127.0.0.1 に見える。ループバックだけを条件にすると、トンネル越しに誰でも
ペアリングを承認して LAN トークン（= 書き込みを含む API の権限）を手に入れられる（#278 の調査）。

### 対策

`/api/admin/*` は、次の **すべて** を満たすときだけ受け付ける（`admin_guard`）。

1. 接続元がループバックで、`Host` / `Origin` もこの PC 自身を指している（`is_same_machine_request`。
   ブラウザ経由の DNS リバインディング対策）。LAN からは 403。接続元が分からない経路も 403（閉じる側に倒す）。
2. ヘッダ `X-Crateforge-Admin` が `<データ>/admin-token` の中身と一致する。無い・違うときは 401。
   比較は定数時間。

`admin-token` を読める = この PC のユーザーとしてファイルを読める、を条件にする。トンネルの向こうの相手はファイルを読めないので通らない。

- 作成: API サーバーの起動時（デスクトップ・ヘッドレスとも）、無ければランダム値で作る。既にあれば作り直さない
  （起動ごとに変わると、起動中のサーバーと CLI が読む値がずれることがあるため）。
- 権限: unix は 0600 で作る（作ってから chmod せず、最初から 0600 で開く）。既存ファイルも 0600 に直す。
  Windows はユーザープロファイル下（`%APPDATA%`）の既定の ACL に任せる。
- 毎回ファイルから読む。起動中にファイルを消せば管理 API を止められ、作り直せば新しい値に追従する。
- エンドポイント: `GET /api/admin/pair/pending`、`POST /api/admin/pair/approve`（`{code, role?}`、`role` の既定は `remote`、
  見つからなければ 404）。承認の処理はデスクトップの承認ダイアログと同じ関数（`pairing::approve`）。

### 残るリスク・前提

- 同じ PC の別ユーザーは、`admin-token` が 0600 なので読めない。同じユーザーで動く別のプロセスは読める（OS のユーザー境界が信頼の境界）。
- `GET /api/events` の `pairing-requested` は、セッション ID とコードを含む（セッション ID があれば承認後のトークンを
  `GET /api/pair/poll` で横取りできる）ので、この PC 自身からの接続（Host / Origin も確認）にだけ流す。
- 管理 API 以外の書き込み系 API は、従来どおりループバックなら通る。トンネルで転送する使い方は推奨しない。
  外から使うときは `--lan` で待ち受け、tailnet の IP などで LAN 公開のポートへ直接つなぐ（トークン必須）。
- `pair` CLI は 127.0.0.1 へ直接つなぐ（環境変数のプロキシを使わない）。DB は読み取り専用で開き、書かない。

## 6. `crateforge pair`

- `pair list`: 承認待ちを `CODE / AGE / DEVICE / PLATFORM` で一覧する。空なら `no pending pairing requests`。
- `pair approve <CODE> [--role remote|sync]`: 承認する。コードは大文字化して送る。
- 接続先ポートは `--port` があればそれだけ。無ければ `<データ>/server-port` → DB の `api_server_port`（読み取り専用、無ければ既定 8787）の順に試し、繋がらない（接続拒否・タイムアウト）ときだけ次へ進む（強制終了で残った古い `server-port` 対策）。
  実ポートを設定より優先するのは、設定のポートが使用中でフォールバックしたときや `--port` で上書きして起動したときに食い違うため。
- `--data-dir` で起動したサーバーには、`pair` にも同じ `--data-dir` を付ける（`admin-token` と `server-port` の場所が変わる）。

## 7. 残り

- トレイ常駐・single-instance でのウィンドウ再生成・デスクトップとヘッドレスの排他・autostart は P1b で入れた（§4b / §4c）。
- **Windows / macOS の実機確認**: トレイ・通知・SMTC（非表示ウィンドウに結び付ける）・autostart の登録は CI のビルドだけで、実機では見ていない。
- **ウィンドウ無しのときの承認待ちの表示**: ウィンドウを開いたとき、それより前に届いたペアリング要求は承認ダイアログに出ない
  （設定の「モバイル・API」の承認待ち一覧か `crateforge pair approve` で承認する）。
- **GTK 無しビルド**: 今のバイナリは GTK / WebKitGTK の共有ライブラリにリンクしている。ディスプレイが無くても起動できるが、
  ライブラリ自体は入っている必要がある。GTK を必要としない軽量ビルドを別 PR で用意する。
- **aarch64**: Orange Pi などの aarch64 サーバー向けのビルド・配布物（GTK 無しビルドとセット）。
- **パスの付け替え**: ライブラリに登録された曲のファイルパスを、機器をまたいで付け替える仕組み。
- **CD 取り込み API**: 画面なしで CD を取り込む API（CD 取り込みの `AppCtx` / `EventSink` への切り離しは P0 で済んでいる）。
