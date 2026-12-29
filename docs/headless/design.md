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
- アルバムアーティスト・コンピレーション・ジャンルの 1 回だけの読み直し（`library::tag_recheck`）は、解析と違って起動後に
  バックグラウンドで走る。初回はほぼ全曲を 1 回読むが、読むのはタグだけで、終われば何もしない。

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
- トレイ常駐では、ウィンドウを作らずトレイアイコン（`tray-icon` feature）を出す。メニューは、今の曲（選べない）/
  「再生」か「一時停止」・「前の曲」・「次の曲」/「ウィンドウを開く」・「終了」（**仕様変更**: v0.27.0 までは最後の 2 つだけ）。
  左クリックでも開く（Linux の AppIndicator はクリックを通知しないのでメニューから）。トレイを作れない
  （Linux で AppIndicator のライブラリが無い → tray-icon が panic する）ときは、ログと stderr に残してサーバーは続ける。
- API サーバーは設定の「有効」に関係なく起動し、ポート・LAN 公開は起動引数が優先（`LaunchState::server` を `commands::api::server_args` で読む。
  決め方はヘッドレスと共通の `server_mode::resolve_listen`）。設定画面から LAN・トークン・ポートを変えて再起動しても、
  上書きは続く（`effective_config`）。起動できなければ終了コード 1。
- `AppCtx` の mode は `Server`。再生エンジン（`DesktopServices`）は生きているので `remotePlayback` は true。
- 起動行はヘッドレスと同じ形式で標準出力とログへ。ペアリング要求の行も同じ形式で常に出し、メインウィンドウが無いときは
  OS 通知（`tauri-plugin-notification`。トレイ常駐のときだけ登録）も出す。ウィンドウがあればフロントの承認ダイアログ。
- 閉じたとき: `RunEvent::ExitRequested` の `code` が `None`（最後のウィンドウを閉じた）で、プロセスを残す
  （`keeps_running_on_close`）なら `prevent_exit`。ウィンドウは通常どおり破棄されるので WebView のメモリは返る。
  残すのは、サーバー役（トレイ常駐で起動した・下の切り替え）なら常に、通常起動なら設定「閉じたときにトレイに残す」（§4b'）が
  オンでトレイアイコンが出ているとき。トレイの「終了」・`quit_app` は API サーバーを止めてから `app.exit(0)`。
  `app.exit(n)`（トレイの「終了」・`quit_app`・更新）は `code` が `Some` なので止めない。macOS の「終了」（Cmd+Q）は
  `applicationWillTerminate` から直接 `RunEvent::Exit` になる（`ExitRequested` を通らない）ので、止められない＝必ず終わる。
- **single-instance**（`desktop_mode::on_second_instance`）: 2 回目の起動の argv に `--server` があれば、このプロセスが既に
  サーバー役なら何もしない。通常起動ならサーバー役に切り替わる（下記）。それ以外はメインウィンドウを出す（無ければ作る）→
  「このアプリで開く」のパスを `open_with::receive` へ（`classify_second_instance`）。メインウィンドウが破棄されたら
  `PendingOpen` の「フロント準備済み」を戻すので、ウィンドウが無いときに届いたファイルは次のフロントがマウント時に取り出す。
  - **setup の途中に届いた起動**（#324 の 5。Linux ではコールバックが D-Bus のスレッドで走るので、setup と並んで届きうる）:
    `LaunchGate` に溜め、setup の最後（`SetupDone` の後、`finish_setup`）に届いた順で処理する。`server.lock` が取れずに
    起動を止めたとき（`abort_setup`）は処理しない。
  - **終了の途中に届いた起動**（#324 の 1 / 3）: すべての終了の入口（止めなかった `ExitRequested`・`desktop_mode::quit`・
    `RunEvent::Exit`）で `begin_exit` し、以後に届いた起動は溜める。`RunEvent::Exit` の最後（`respawn_forwarded`）で、
    溜めた argv / 作業ディレクトリで新しいプロセスを起動する（AppImage は `$APPIMAGE`、それ以外は `current_exe`）。
  - **前のプロセスの終了を待つ**（`relaunch.rs`）: 次のプロセスを起動するとき（上の起動し直し・ポータブル版の更新の再起動）は、
    環境変数 `CRATEFORGE_WAIT_LOCK` にこのプロセスが持つ `server.lock` のパスを渡す。次のプロセスは `main` の先頭
    （single-instance のプラグインより前）でそのロックが離される（= 前のプロセスが終わる）まで最大 10 秒待ち、環境変数を消す。
    single-instance の登録は `RunEvent::Exit` の最初に自分で外す（`tauri_plugin_single_instance::destroy`。プラグインに任せると
    終了処理のあとになり、Windows ではそのあいだの転送が消える）ので、待たずに起動すると終了中の前のプロセスへ転送されて
    消えるか、`server.lock` が取れず「サーバーが動いています」で終わっていた。
    PID ではなくロックで待つのは、OS ごとの API（と依存）を増やさずに同じ方法で待てるため。プロセスが終われば OS が
    ロックを離すので、強制終了でも待ち続けない。
  - **ロックの取り直し**: デスクトップの setup は `server.lock` が取れないとき 3 秒まで取り直す（`acquire_data_dir_lock`。
    待たずに起動された場合でも、終了中のデスクトップがロックを離すのを待つ）。ヘッドレスのサーバーが動いているなら取れずに終わる。
  - 残る隙間: Windows で、古いプロセスが `ExitRequested` から `RunEvent::Exit` へ進むあいだ（イベントループがメッセージを
    処理しない、ごく短い時間）に届いた転送は失われうる（そのとき 2 回目のプロセスは何も出さずに終わる）。
- **サーバー役への切り替え**（#324 の 4。**仕様変更**: 以前は何もせず、2 回目のプロセスは終了コード 0 で終わっていた）:
  通常起動のプロセスへ `crateforge --server`（トレイ常駐の引数）が転送されてきたら、`become_server` で
  - 転送された引数を `Lifecycle::switched` に置く（`desktop_mode::server_args` → `commands::api` の上書きは、トレイ常駐で
    起動したときと同じく効く。設定画面の `serverMode` も true になる）。
  - `AppCtx` の mode を `Server` にする（`AppCtx::set_mode`。`/api/health` の `mode`、`server-port` の書き出し）。
  - API サーバーを止めて、設定の「有効」に関係なく起動引数のポート・LAN 公開で起動し直す（別スレッド）。起動行を出す。
    起動できなければログと stderr に残す（トレイ常駐の起動と違い、プロセスは終えない。デスクトップとして動いているため）。
  - ペアリング要求の行・通知を出し始め、トレイアイコンが無ければ出し（ツールチップは「Crateforge（サーバー）」）、
    以後は設定に関係なく閉じても残る。
  - `--data-dir` の指す場所がこのプロセスと違う（`same_data_dir`）ときは切り替えずにログに残す。
  - トレイ常駐で起動したときと違う点: 起動時に API サーバーを起動できなくても終了コード 1 で終わらない（上記）。
    ウィンドウはそのまま開いている。setup で決まる構成（通知プラグイン・解析ワーカーなど）は同じなので、ほかは揃う。
- OS のメディアコントロール（SMTC / MPRIS / Now Playing）は WebView を通さない（#324）。`smtc::sync_worker` がバックエンドの
  再生状態（`PlaybackCoordinator`）を 500ms ごとに読み、変わったときだけ OS へ送る。ボタンは `smtc::run_action` が
  バックエンドの再生操作（GUI・Remote API と同じ。キューもバックエンド）で処理する。Windows の SMTC は HWND に結び付くので、
  メインウィンドウではなくメインスレッドに作った非表示のウィンドウ（プロセスが終わるまで残す）に結び付ける（実機未確認）。
  ジャケット（`smtc::artwork`）は `artwork://` と同じサムネイルのキャッシュから裏で取り出し、今の曲の分だけを
  `<app_cache_dir>/now-playing-artwork/` に JPEG / PNG で置いて URL を渡す（キャッシュのファイルは掃除で消えうるので直接渡さない）。
  曲情報は変わったときだけ送り、位置合わせでは再生状態だけを送る（Windows / macOS は実機未確認）。
- **トレイのメニューと Windows のタスクバーのボタン**（`taskbar/`）も `smtc` の同じキュー（`smtc::dispatch`）と同期を使う。
  キューと同期は OS のメディアコントロールを作れなくても始める。曲・再生中かが変わったときだけメインスレッドで描き直し
  （位置の変化では描き直さない）、あとから作ったトレイ・ウィンドウは最後の状態（`LatestNowPlaying`）から始める。
  メニューの処理は `Builder::on_menu_event` で 1 回だけ登録する（トレイごとに登録すると、設定で出し直すたびに増えて
  1 回のクリックが重なる）。タスクバーのボタンはメインウィンドウに付くので、`create_main_window` のたびに付ける
  （ウィンドウが無いあいだは出ない。実機未確認）。
- 2 回目の `--server` の起動自体は、転送したら（プラグインが）すぐ終了コード 0 で終わる。切り替えの成否はログ
  （`crateforge.log`）と、動いているプロセスの標準出力の起動行で確かめる。
- **`server.lock` はデスクトップも取る**（通常起動・トレイ常駐とも。setup の先頭、single-instance の転送より後）。
  ヘッドレスのサーバーが同じデータで動いていれば、ダイアログ（「サーバー（crateforge --server）が同じライブラリで動いています。
  止めてから開いてください。」）を出し、閉じたら終了コード 1。このときは何も初期化せず、終了時の保存（再生キュー）もしない。
  ロックファイルを作れない環境では、警告をログに出して従来どおり起動する。

## 4b'. 通常起動で閉じたらトレイに残す（#324、`desktop_mode.rs`）

**仕様変更**（v0.25.0 までは、通常起動はトレイアイコンを出さず、閉じたら終了していた）。

- 設定「閉じたときにトレイに残す」（設定の「一般」。`app_state` の `close_to_tray`、既定オン）。setup で読み、
  オンならトレイ常駐と同じトレイアイコン（メニューは §4b と同じ。ツールチップ「Crateforge」）を起動時から出す。
  設定画面で変えるとすぐ出す / 消す（`set_close_to_tray`。同期コマンドなのでメインスレッドで作る）。
  Linux では、オフにしたら消さずに隠し（`TrayIcon::set_visible`）、オンで同じアイコンを出し直す。libappindicator クレートが
  C のオブジェクトを解放せず D-Bus の登録が残るため、同じ ID で作り直すと登録に失敗して見えない。終了時に消す。
- 閉じたら: トレイアイコンが出ていればプロセスを残す（WebView は破棄、`on_main_window_destroyed` はトレイ常駐と同じ）。
  再生・API サーバー（設定の「有効」に従う）・Cast はそのまま。`AppCtx` の mode は `Desktop` のまま。
- **トレイアイコンを作れない**（Linux で AppIndicator が無い・`install_tray` の失敗）ときは、閉じたら終了する
  （見えないプロセスを残さない。`keeps_running_on_close` は `close_to_tray && tray_active`）。Linux ではアイコンの作成時に
  tray-icon が panic するので、そのたびに panic のログが残る（`catch_unwind` で捕まえて続ける）。
- プロセスで最初に閉じたときだけ OS 通知「トレイで動いています。終了はトレイのメニューから。」
  （macOS は「メニューバーで…」）を出す（`on_closed_to_tray`）。通知プラグインは常に登録する（トレイ常駐のペアリング通知と共用）。
- ウィンドウは、トレイ・もう一度起動する（single-instance）・macOS の Dock のクリック（`RunEvent::Reopen`）で作り直す。
- 終わり方: トレイの「終了」・`quit_app`（「閉じるときに更新」のあと）・macOS の「終了」・アプリ内の更新
  （`download_and_run_update` は、ポータブルの再起動でもインストーラの起動でも、そのあと `desktop_mode::quit` で終える。
  インストーラが実行ファイルを置き換えられるように）。
- ペアリング要求の知らせ方は起動のしかたによらず同じ（`spawn_pairing_notifier` をデスクトップビルドの全起動で 1 回だけ始める）。
  標準出力・ログには常に出し、ウィンドウが無いあいだ（閉じてトレイにいるとき）は OS 通知も出す。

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

## 4d. macOS のメニューバー（`app_menu/`）

**仕様変更**（v0.27.0 までは Tauri の既定のメニュー）。項目と操作の決まりは `docs/ui-spec.md` §2.8。

- `Builder::menu` で起動時に 1 回だけ作る（macOS だけ。ほかの OS で呼ぶとウィンドウにメニューが付く）。ウィンドウの有無に関係なく
  アプリに付くので、トレイ常駐・閉じてトレイに残っているあいだも使える。作れなければ Tauri の既定のメニューにする。
- **項目の id** はすべて `menubar:` で始める。アプリ全体のメニューの通知は、トレイのメニューと同じ
  `desktop_mode::on_menu_event` に届くため（トレイの id は `toggle` / `open` / `quit` など）。
- 再生の操作は `smtc::dispatch`。「再生」/「一時停止」の表示は、トレイと同じ同期（`smtc::refresh_buttons`）で書き換える。
- **画面の操作はフロントのコマンド**（`src/commands/`）を実行する。メインウィンドウを出してから、イベント `menu-command` で id を送る。
  開いた直後はフロントがまだ聞いていないので `CommandGate` に溜め、フロントは購読を始めたあと `take_pending_menu_command` で
  取り出す（「このアプリで開く」の `PendingOpen` と同じ形）。メインウィンドウが破棄されたら準備済みの印を戻す。
- **終了は OS の標準の項目**（`PredefinedMenuItem::quit` = `terminate:`）のまま。`ExitRequested` を通らず `RunEvent::Exit` になるので、
  §4b の「Cmd+Q は止められない＝必ず終わる」は変わらない。自前の項目にして `app.exit` を呼ぶ形にはしない。
- 「ウィンドウを閉じる」（Cmd+W）は標準の項目ではなく自前。標準の `performClose:` は枠の無い DJ アシストを閉じられず、警告音が鳴るだけ
  なので、DJ アシストが手前なら Tauri から閉じ、それ以外は `performClose:` を送る（赤いボタンと同じ `CloseRequested`）。
- **キーが二重に動かない理由**: WKWebView は Cmd 付きのキーを先にページへ渡し、`preventDefault` されなかったときだけメニューへ回す。
  メニューに出すキーは、フロントが必ず `preventDefault` する（`tests/desktop/appShortcuts.test.tsx`）。
- `server.lock` が取れずに起動を止めたとき（`SetupDone` が無い）は、項目を選んでも何もしない。
- 実機では未確認。

## 4e. macOS の Dock のメニュー（`dock_menu/`）

- Tauri / tao に API が無いので、tao の app delegate のクラスに `applicationDockMenu:` を実行時に足す（`class_addMethod`。
  既にあれば触らない。tao を上げたら確かめる）。足すのは `Builder::build` のあと・イベントループを動かす前（`before_run`）。
- メニューは Dock が開くたびに AppKit が聞きに来るので、そのつど `LatestNowPlaying` から作る（書き換えて合わせる必要が無い）。
  Tauri の `Menu` は中の `NSMenu` を公開していないので AppKit で直接作る。トレイと違って `&` のエスケープは要らない。
- **失敗してもアプリは落とさない**: Objective-C から呼ばれる関数と、そこから呼ぶ処理は `mac_native::guard` で包み、Rust の panic も
  Objective-C の例外も外へ出さない。付けた結果は、試しに 1 回作った項目の数と一緒に
  `Dock menu installed (5 items)` とログに残す（CI が確かめる）。
- 実機では未確認。

## 4f. macOS の AppleScript（`apple_script/`）

- 用語説明 `src-tauri/macos/Crateforge.sdef` を `Contents/Resources` に入れ、`Info.plist` の `NSAppleScriptEnabled` と
  `OSAScriptingDefinition` で指す。macOS だけの設定なので `src-tauri/Info.plist` と `src-tauri/tauri.macos.conf.json`
  （`bundle.macOS.files`）に置く。どちらも release.yml が渡す `--config`（`bundle.macOS.infoPlist` など）と**合わさる**:
  `--config` は JSON Merge Patch なので `bundle.macOS` のほかのキーは残り、tauri-cli は `src-tauri/Info.plist` に `infoPlist` を
  キーごとに重ねる（tauri-cli 2.13.1 / tauri-bundler 2.11.1 のソースで確認）。release.yml でもバンドルの中身を確かめる。
- 実装は Cocoa Scripting: コマンドは `NSScriptCommand` のサブクラス 1 つ（Apple イベントの ID で振り分ける）、`player state` と
  `current track` は NSApplication に足したキー（カテゴリと同じ）。クラスとキーは、最初の Apple イベントで探される前に要るので
  `run_desktop` の先頭で登録する。このとき `NSApplication` のインスタンスは作らない（tao より先に作ると tao のサブクラスにならない）。
- 処理はメインスレッドで走るので、再生エンジンのロック（数秒握られることがある）は取らない。操作は `smtc::dispatch` で積むだけ、
  状態は `LatestNowPlaying` を返す（最大 500ms の遅れ）。
- **App Intents（ショートカット App の専用アクション）は使わない**: Apple が発行した証明書（Team ID）で署名したアプリでないと
  使えず、このアプリは Apple Developer Program に入っていないため。ショートカットからは「AppleScript を実行」で呼べる。
- WebView を通さないので、トレイ常駐（`--server`）でも答える。ヘッドレス（`--headless`）は対象外（GUI ツールキットを初期化しない）。
- 実機では未確認。CI の `check-macos` が、バンドルを起動して `osascript` で確かめる（`scripts/macos-smoke.sh`）。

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
- GTK 無しビルド（`--no-default-features` のサーバー専用ビルド）と aarch64 の配布は #320 で入れた
  （`release.yml` の `build-linux-server` が x86_64 / aarch64 の tarball を systemd ユニット付きで作る）。
- ~~**パスの付け替え**~~: 入れた（§8）。
- CD 取り込み API（画面なしで CD を取り込む）は入れた（§9）。

## 8. パスの付け替え（`library/relocate.rs`）

Windows のデスクトップで作ったライブラリ（`D:\Music\...`）をヘッドレスの Linux サーバー（`/srv/music/...`）へ持っていったときや、
音楽用ドライブの文字・マウント先が変わったときに、曲のファイルパスの先頭をまとめて書き換える。ファイルは動かさない。

- 照合と変換の規則・プレビューの内容・取り消しは `docs/ui-spec.md` 設定 › ライブラリ「パスの付け替え」と同じ（コアは 1 か所: `library::relocate::plan` / `apply` と `Journal::relocate_paths`）。
- 書き換えるもの: `tracks.location_path` / `location_raw`（付け替え先の形式の `file://` URL）/ `file_exists`、
  付け替え元の下にあるときの `app_state.library_root`（整理先フォルダ）。操作履歴には曲ごとの前後のパスを持たず、
  付け替え元・先と track_id の列だけを持つ（`Change::PathRemap`。数万曲でも 5000 件の上限に掛からず、取り消せる）。
- 書き換えないもの: サムネイルのキャッシュ（キーがパス + ファイルの指紋なので、新しいパスで取り直す。古い項目は容量の上限で消える）、
  解析結果（persistent ID で引く）、再生キュー・履歴・プレイリスト（track_id で引く）、同期（`sync_selection` / `sync_track` の
  `landing_root` は同期で取得した曲の置き場所で、この PC の設定なので別に設定し直す）、`activity_file_writes`（整理で動かした
  ファイルの指紋。付け替え後は記録時の場所と違うので、その記録の取り消しは衝突する）、`last_xml_path` などの設定。
- HTTP API: ライブラリ全体を書き換える操作なので、ペアリングの承認と同じ管理 API（§5、この PC + `X-Crateforge-Admin`）に置く。
  - `POST /api/admin/library/relocate` `{from, to, dryRun?}` → `{from, to, dryRun, matched, exists, missing, conflicts, updated, samples[], conflictSamples[], libraryRoot}`
    （`samples` / `conflictSamples` は `{trackId, from, to, exists}` を最大 20 件）。`dryRun` の既定は **true**（書き換えるときは `false` を明示する）。
    入力の誤り（空・相対パス・付け替え元と先が同じ）は 400。書き換えたら `library-changed`（`artworkChanged: true`）と `activity-recorded` を流す。
  - `GET /api/admin/library/relocate/suggestions` → `[{prefix, count}]`（リンク切れの曲に多いフォルダ）。
- CLI: `crateforge relocate --from <元> --to <先> [--dry-run] [--port N] [--data-dir P]`、`crateforge relocate suggest`。
  `pair` と同じく起動中のサーバーの管理 API を叩く（DB を直接書き換えない。接続先・`admin-token` の探し方は §6）。
  終了コードは 0 = 成功、3 = サーバーに繋がらない、1 = それ以外（入力の誤りを含む）。

## 9. CD 取り込み API（`src-tauri/src/api/rip.rs` / `src-tauri/src/rip_job.rs`）

画面の無いサーバーや、スマホなど別の端末から CD を取り込むための API。取り込み本体はデスクトップの取り込みダイアログと同じ
`cd_ripper::rip_cd`（P0 で `AppCtx` / `EventSink` に切り離したもの）をそのまま使う。

| エンドポイント | 内容 |
| --- | --- |
| `GET /api/disc/drives` | `{ drives, default }`。`drives` は見つかった CD ドライブ（Windows `E:`、Linux `/dev/sr0` など）、`default` はダイアログの既定のドライブ |
| `GET /api/disc?device=` | `{ device, present, toc, error }`。ディスクが入っていれば `toc`（`DiscToc`: `musicbrainzId`・`freedbId`・`trackCount`・`trackLengthsSec`・`totalSectors`・`firstTrack`・`offsets`） |
| `GET /api/disc/lookup?device=` | `{ device, toc, source, candidates }`。MusicBrainz を disc id で照会し、何も見つからなければ（disc id が無ければ）TOC で照会する。`source` は `discId` / `toc` / `null`。ディスクが読めなければ 404、MusicBrainz に届かなければ 502 |
| `POST /api/rip` | 取り込みを始める。`202` `{ jobId, job }` |
| `GET /api/rip` | 今の（無ければ最後の）ジョブの状態。起動後まだ取り込んでいなければ `state: "idle"` |
| `POST /api/rip/cancel` | 中止を要求する。`202` で今の状態（`cancelRequested: true`）。走っていなければ 409 |

`device` を省略すると先頭のドライブ（無ければ既定のドライブ）。見つかったドライブと既定のドライブ以外は 400
（任意のパスを libdiscid / cdparanoia へ渡さない）。

### `POST /api/rip` の本文

ダイアログが `rip_cd` に渡す `RipRequest` と同じ形で、省略できる項目に既定値がある。

- `device?`、`format?`（`flac` 既定 / `mp3` / `alac` / `wav`）、`tracks?`（1 始まりのトラック番号。空ならリリースの全トラック）、
  `release?`（`GET /api/disc/lookup` の候補をそのまま。無ければ「Track NN」で命名）、
  `trackActions?`（`{ position, action: "import" | "skip" | "replace", replaceTrackId? }`）、`outputDir?`、`addToLibrary?`。
- 検証（400）: トラック番号は 1〜99 で重複なし、`tracks` が空ならリリースが要る、`replace` には `replaceTrackId` が要る、
  スキップを除いて 1 曲以上、`outputDir` は絶対パス。`outputDir` が無いときはライブラリのルート（整理先）が要る。
- `outputDir` を省くとダイアログと同じくライブラリのルート配下へ整理して置き、ライブラリに追加する（`addToLibrary` は
  `outputDir` を指定したときだけ効く。既定 true）。

### 同時に 1 件だけ

`AppCtx` が `RipJobs`（ジョブの状態 + ガード）を持ち、デスクトップの `rip_cd` コマンドと `POST /api/rip` の両方が
`RipJobs::try_begin` で始める。走っている間はどちらから始めても 2 件目は断る（API は 409 `{ error, job }`、
ダイアログは「別の CD 取り込みが進行中です」のエラー）。ジョブのハンドルを閉じずに落ちても（panic）`Drop` で失敗として閉じる。

### 状態（`GET /api/rip`）

`{ jobId, state, source, device, format, startedAt, finishedAt, total, current, tracks, cancelRequested, error,
writtenFiles, addedTracks, replacedTracks, movedOldFiles, replaceErrors, importedTrackIds }`。

- `state`: `idle` / `running` / `done` / `failed` / `cancelled`。`source`: `desktop` / `api`（デスクトップから始めた取り込みも見える）。
- `tracks[]`: `{ position, label, state, percent, stage, outputPath }`。`state` は `pending` / `ripping` / `done` / `failed` / `cancelled`、
  `percent` はトラック全体の 0〜100（読み取り 0〜90・エンコード開始で 90）、`stage` は `reading` / `encoding`。
- `importedTrackIds`: ライブラリへ足した（置き換えた）曲の trackId。
- 状態はプロセス内だけに持つ（再起動で `idle` に戻る）。

### 進捗のイベント

デスクトップが受け取っているのと同じ `rip-progress` を `EventSink` へ流す（`GET /api/events` で読める）。ペイロードは
`kind` で分かれる: `start { total }` / `trackStart { index, total, label }` / `trackProgress { index, percent, stage }` /
`trackDone { index, outputPath }` / `done { writtenFiles, addedTracks, replacedTracks, movedOldFiles, replaceErrors }`。
`index` は読み取るトラック（スキップを除く）の 0 始まりの位置。

API から始めた取り込みが失敗・中止で終わったときは `error { message }` も送る（デスクトップの画面もこれで失敗を表示する）。
デスクトップから始めた取り込みの失敗は従来どおり `rip_cd` の戻り値で受け取るので、`error` は送らない（二重にしない）。
API から始めた取り込みで曲が増えた・置き換わったときは `library-changed` も送る（画面の無いサーバーでは誰も読み直さないため）。

### 中止

`POST /api/rip/cancel` は旗を立てるだけで、リッパーがトラックの区切りで旗を見て止まる。Unix は読み取り中の cdparanoia も
止める（`spawn` して 100 ms ごとに旗を見る）。Windows は IOCTL の読み取りを途中で止めないので、読み取り中のトラックを
読み終えたところで止まる。中止までに取り込み終えたトラックはライブラリに残す。デスクトップの画面に中止ボタンは無い。

### 認証

- GET（ドライブ・ディスク・照会・状態）は `auth_guard` の既定どおり（LAN はトークンがあれば読める）。
- `POST /api/rip` と `POST /api/rip/cancel` はライブラリへファイルと曲を足すので、LAN からは曲メタデータ・プレイリストの
  書き込みと同じく **sync ロールの端末だけ**（`is_sync_write`。remote ロールは 403）。ループバックは従来どおり通る。
- 任意の出力先 `outputDir` はこの PC のパスに書き込むので、この PC 自身からのリクエスト（接続元に加えて Host / Origin も
  ループバック）でだけ受け付ける（LAN からは 403）。LAN からはライブラリのルートへの整理だけ。

### ビルド

CD 取り込み本体（`cd_ripper`、libdiscid）はデスクトップのビルドにしか無い。サーバー専用ビルド（`--no-default-features`）では
`GET /api/disc*` と `POST /api/rip` は 501 を返す（本文の検証と 409 はそれより前に返す）。`GET /api/rip` は `idle`、
`POST /api/rip/cancel` は 409。デスクトップのビルドを `--server --headless` で動かせば画面なしで取り込める。

### MusicBrainz の TOC 照会

`lookup_by_toc` が送る `toc` パラメータは `最初のトラック+最後のトラック+リードアウト+各オフセット`。以前は最初のトラック番号が
抜けていて照会が外れていた（画面からは使っていなかった）。`DiscToc` に `firstTrack` と `offsets` を足して、TOC から照会できるようにした。
