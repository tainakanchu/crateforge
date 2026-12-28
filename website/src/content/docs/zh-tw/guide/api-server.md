---
title: 內建 API 伺服器
description: 本機 HTTP API 伺服器（權杖 / 配對）、AI 整合、iPad 等的遙控 Web UI。
---

Crateforge 內建 **本機 HTTP API 伺服器**。
啟用後，即可與 AI 代理（如 dj-curator）整合，或從手機 / TV / iPad 進行播放與遙控操作。

> 截圖稍後補上

## 啟用與監聽位置

在設定的 **「モバイル・API」（行動裝置 / API）** 啟用 API 伺服器。

- 預設為 **OFF**。預設連接埠為 **8787**。
- 預設以 **`127.0.0.1`（僅 loopback）** 監聽。
- 啟用 **「LAN 公開」** 後，可從同一 Wi-Fi 的手機 / TV / PC 瀏覽器存取。
  連線 URL 與 **QR 碼** 會顯示在設定中。

伺服器已強化為在確實完成停止後才重新啟動（`SO_REUSEADDR`），
解決了「前一個伺服器尚未完全關閉而無法啟動（address in use）」的問題。
若已有其他 Crateforge 在同一連接埠等待連線，不會重複佔用該連接埠，而是改用其他空閒的連接埠（實際連接埠會顯示在設定的連線 URL，並以「8787 は使用中のため 9797 で起動しました」（8787 使用中，已改用 9797 啟動）明確標示）。

## 認證、權杖、配對

- 存取 **必須要有權杖**（顯示在設定中的權杖）。權杖可重新產生。
- 為了沒有相機的裝置（如 Android TV），備有 **裝置配對** 機制。
  以 `POST /api/pair/start` → `GET /api/pair/poll`（兩者皆不需 token）開始，
  在設定的 **「核准裝置」** UI 中允許後，即可不必手動輸入冗長的權杖就連線。

:::caution
寫入類的操作前提為 **僅限本機（同一台 PC）**。LAN 公開時的瀏覽以讀取為主。
:::

## 以伺服器常駐（系統匣常駐・無頭啟動）

也可以不開視窗，讓 API 伺服器常駐。適合在平常使用的電腦上於背景執行，或把音樂庫放在沒有螢幕的 Linux 機器（NAS、Orange Pi 等）上，再從手機 / TV / AI 代理使用的情境。

```bash
crateforge --server [--headless] [--port N] [--lan | --no-lan] [--data-dir PATH]
```

執行方式依有無顯示環境而不同。

- **有顯示環境（Windows / macOS / 桌面 Linux）：常駐系統匣**。不開視窗，在系統匣（通知區域・選單列）顯示圖示。遠端播放與投放都能使用。
  - 從系統匣選單的「ウィンドウを開く」（開啟視窗；Windows / macOS 點擊圖示也可以），或**再啟動一次 App**（捷徑或執行檔）即可開啟視窗。第二次啟動不會建立新的程序，而是開啟正在執行的伺服器的視窗。
  - 關閉視窗後伺服器仍會繼續執行（會釋放視窗佔用的記憶體）。要停止請使用系統匣選單的「終了」（結束）。
  - 沒有視窗時，OS 的媒體控制（Windows 的媒體覆疊、macOS 的「正在播放」、Linux 的 MPRIS）仍會顯示正在播放的曲目，也能用媒體鍵播放・暫停・切換上一首／下一首・跳轉。
  - 收到配對要求時，若視窗已開啟會顯示核准對話框。沒有視窗時會以 OS 通知與標準輸出告知（以「開啟視窗」→ 設定的「モバイル・API」核准，或使用下方的 `crateforge pair approve`）。
  - 在桌面 Linux 上，系統匣需要 AppIndicator（`libayatana-appindicator3` 等）。無法顯示圖示時伺服器仍會繼續執行（會記錄在記錄檔）。
- 不加 `--server` 啟動的桌面版，預設在關閉視窗後也會留在系統匣（設定的「一般」→「閉じたときにトレイに残す」（關閉時留在系統匣）。見[自訂](../customize/#關閉視窗時留在系統匣)）。差別在於 `--server` 會不論設定一律執行 API 伺服器，且啟動時不開視窗。
- **沒有顯示環境，或加上 `--headless` 時：無頭執行**。不初始化 GUI（GTK）。在 Linux 上，若 `DISPLAY` 與 `WAYLAND_DISPLAY` 都沒有設定，即使不加此選項也會自動以無頭方式執行。

選項：

- **`--headless`**：即使有顯示環境也以無頭方式執行（沒有系統匣與遠端播放）。
- **`--port N`** / **`--lan`** / **`--no-lan`**：取代設定中的值，指定監聽連接埠與 LAN 公開（不指定則使用設定的值）。
- **`--data-dir PATH`**：將音樂庫資料庫、快取、記錄檔放在 `PATH` 下。不指定時使用與桌面版相同的位置，因此可直接使用同一個音樂庫。
- 即使設定中的「啟用 API 伺服器」為 OFF 也會啟動。
- 同一個資料資料夾無法啟動第二個（以 `server.lock` 防止）。
- **在一般啟動的桌面版執行期間啟動 `crateforge --server`，正在執行的 App 會直接切換為伺服器**（v0.25.0 之前不會有任何動作）。會以 `--server` 的選項重新啟動 API 伺服器（即使設定中的「啟用 API 伺服器」為 OFF），之後關閉視窗也會留在系統匣。資料資料夾（`--data-dir`）不同時不會切換（會記錄在記錄檔）。
- **無頭伺服器執行期間，無法以同一個音樂庫開啟桌面版**（會顯示「伺服器（crateforge --server）正以同一個音樂庫執行」後結束）。這是為了避免兩個程序寫入同一個資料庫，以及搶用 API 連接埠。反之，桌面版（包含系統匣常駐）執行期間，無頭伺服器也不會啟動。系統匣常駐的視窗與伺服器是同一個程序，因此沒有這個限制。

啟動後（系統匣常駐與無頭啟動皆同），標準輸出會顯示下面這一行。

```text
crateforge server listening on http://127.0.0.1:8787 (mode=server, data=/home/you/.local/share/com.tainakanchu.crateforge)
```

啟用 LAN 公開時，會接著顯示相關說明的一行。實際使用的連接埠也會寫入資料資料夾的 `server-port`（伺服器停止時會刪除；強制結束時會留下，但 `crateforge pair` 連不上該連接埠時會改用設定中的連接埠）。以 **Ctrl+C** 或 **SIGTERM** 停止。

在 Windows 上從命令提示字元 / PowerShell 啟動時，伺服器與殼層共用同一個主控台，為了不讓在殼層按下的 Ctrl+C 停止伺服器，會忽略 Ctrl+C。要停止時，常駐系統匣請使用系統匣選單的「終了」（結束），無頭模式請按 **Ctrl+Break**、關閉該主控台，或使用 `taskkill`。

系統匣常駐時，`GET /api/health` 的 `mode` 為 `server`，`capabilities` 的 `remotePlayback` 為 `true`。

無頭啟動與桌面版有以下不同。

- 遠端播放（`/api/remote/*`）因為沒有播放引擎，會回傳 `503`。
- 解析只在以 `POST /api/tracks/analyze` 加入佇列時才會執行（不會自動執行）。
- `GET /api/health` 的 `mode` 為 `server`，`capabilities` 的 `remotePlayback` 為 `false`。

### 登入時自動啟動

在設定的「モバイル・API」開啟 **ログイン時にサーバーとして起動する**（登入時以伺服器啟動），登入 OS 時就會啟動 `crateforge --server`（系統匣常駐；預設為 OFF）。也可以從終端機切換。

```bash
crateforge autostart enable     # 登入時啟動 crateforge --server
crateforge autostart disable    # 取消
crateforge autostart status     # 顯示 enabled / disabled
```

- 登錄位置：Windows 為目前使用者的啟動項目（登錄檔的 `Run`），macOS 為 LaunchAgent（`~/Library/LaunchAgents`），Linux 為 XDG autostart（`~/.config/autostart`）。登錄的是當時正在執行的 App 路徑（移動 App 的位置後，請再開啟一次）。
- 結束代碼：成功 0、失敗 1、用法錯誤 64。
- Linux 的 XDG autostart 是在登入桌面環境時執行，在沒有螢幕的伺服器上不會生效，請改用下方的 systemd。Linux 伺服器版（不需 GTK 的建置）沒有 `autostart`（指定時以結束代碼 64 結束）。

### 無螢幕進行配對

因為沒有可顯示核准對話框的畫面，所以從終端機（例如 SSH）核准。

1. 從手機 / TV 的 App 嘗試連線到伺服器（`POST /api/pair/start`）。裝置上會顯示代碼。
2. 伺服器的標準輸出會顯示一行，通知有請求進來。

   ```text
   pairing requested: code=K7QM4D device="Pixel 9" — approve with: crateforge pair approve K7QM4D
   ```

3. 在這台 PC（伺服器機器）的終端機核准代碼。

   ```bash
   crateforge pair list                    # 等待核准的清單（代碼、經過秒數、裝置名稱、OS）
   crateforge pair approve K7QM4D          # 核准（角色預設為 remote）
   crateforge pair approve K7QM4D --role sync
   ```

`crateforge pair` 對執行中的實例運作，無頭伺服器與有畫面的桌面版都可使用。可用 `--port` 指定連接埠。未指定時，會先嘗試 `--server`（常駐系統匣、無頭）寫入的 `server-port` 中的連接埠，連不上（或沒有該檔案）時改連設定中的連接埠。未加 `--server` 啟動的桌面版不會寫入 `server-port`，若因設定的連接埠被占用而改用其他連接埠，請加上 `--port`。若啟動時變更了資料資料夾，請對 `pair` 也加上相同的 `--data-dir`。

結束代碼如下。

| 代碼 | 意義 |
| --- | --- |
| 0 | 成功 |
| 1 | 其他錯誤（無法讀取管理用密鑰、伺服器拒絕等） |
| 2 | 找不到代碼（包含已過期、已核准） |
| 3 | 無法連線到執行中的伺服器 |
| 64 | 用法錯誤（請以 `crateforge --help` 確認） |

Windows 的 `crateforge.exe` 是以有視窗的應用程式建置，在命令提示字元 / PowerShell 直接輸入時，不會等它結束就出現下一個提示字元（輸出仍會顯示在同一視窗）。需要結束代碼時請等待它結束：命令提示字元用 `start /wait crateforge pair approve K7QM4D`，PowerShell 用 `Start-Process -Wait -NoNewWindow crateforge -ArgumentList 'pair','approve','K7QM4D'`，或從 `.cmd` 批次檔呼叫。

### 管理 API

`crateforge pair` 的內部就是管理 API，也可以直接用 curl 等工具呼叫。

- `GET /api/admin/pair/pending` — 等待核准的請求清單（`code` / `ageSecs` / `deviceName` / `platform`）
- `POST /api/admin/pair/approve` — 以 `{ "code": "...", "role": "remote" | "sync" }` 核准（`role` 預設為 `remote`）。核准成功時回傳 `{ "approved": true }`，找不到代碼時為 `404`。

只有在 **同時** 滿足以下兩項時才會受理。

- 連線來自這台 PC 本身（`Host` / `Origin` 也指向這台 PC）。來自 LAN 時為 `403`。
- 標頭 `X-Crateforge-Admin` 帶有資料資料夾中 `admin-token` 的內容。沒有或不符時為 `401`。

`admin-token` 會在 API 伺服器第一次啟動時自動建立（macOS / Linux 上僅限本人可讀取）。

```bash
DATA=~/.local/share/com.tainakanchu.crateforge   # 若使用 --data-dir，請改為該資料夾
curl -H "X-Crateforge-Admin: $(cat $DATA/admin-token)" \
  http://127.0.0.1:8787/api/admin/pair/pending

curl -X POST -H "X-Crateforge-Admin: $(cat $DATA/admin-token)" \
  -H "Content-Type: application/json" \
  -d '{"code":"K7QM4D","role":"remote"}' \
  http://127.0.0.1:8787/api/admin/pair/approve
```

之所以不只看連線來源是否為這台 PC，還要求密鑰，是因為像 `tailscale serve` 或 cloudflared 這類把外部連線轉送到 localhost 的通道，會讓來自外部的請求看起來也像是這台 PC 本身的連線。密鑰檔案只有能以這台 PC 上的使用者身分讀取檔案的人才讀得到。

### 重新指定檔案路徑

把在 Windows 桌面建立的音樂庫（`D:\Music\...`）搬到無螢幕的 Linux 伺服器（`/srv/music/...`），或音樂磁碟的磁碟機代號 / 掛載點改變時，可一次改寫歌曲檔案路徑的開頭。不會移動檔案（只改寫音樂庫的參照）。

- 桌面版：**設定 →「ライブラリ」（音樂庫）→「パスの付け替え…」（重新指定路徑）**。輸入原路徑與新路徑後按「プレビュー」（預覽），確認符合的歌曲數、新路徑上有檔案的歌曲數與範例後再套用。缺失檔案較多的資料夾會作為候選顯示，點選即可填入原路徑。
- 只有歌曲位置等於原路徑，或位於該資料夾之下時才算符合（`D:\Music` 不會符合 `D:\Musicals`）。結尾的分隔字元會被忽略。
- Windows 路徑（`D:\…`、`\\NAS\share`）不區分大小寫，`\` 與 `/` 都視為分隔字元。在 Windows 與 Linux / macOS 之間改寫時，其餘部分的分隔字元也會配合新路徑轉換。
- 新路徑已被其他歌曲使用時，該歌曲會略過不改。整理目標資料夾若位於原路徑之下，也會一併改寫。
- 在操作歷史中記為 1 筆，可以復原（只把仍在新路徑上的歌曲改回）。

在沒有螢幕的伺服器上，請使用 CLI 或管理 API（對執行中的伺服器作用；連接埠與 `--data-dir` 的處理與 `crateforge pair` 相同）。

```bash
crateforge relocate suggest                                   # 缺失檔案較多的資料夾（原路徑候選）
crateforge relocate --from 'D:\Music' --to /srv/music --dry-run # 預覽（不改寫）
crateforge relocate --from 'D:\Music' --to /srv/music           # 改寫
```

結束代碼：0 = 成功、3 = 無法連線到伺服器、1 = 其他錯誤（例如原路徑為相對路徑）。

- `POST /api/admin/library/relocate` — `{ "from": "...", "to": "...", "dryRun": true }`。省略 `dryRun` 時為預覽（要改寫請指定 `false`）。回應包含 `matched`（符合的歌曲數）/ `exists` / `missing`（新路徑上有 / 沒有檔案的歌曲數）/ `conflicts`（略過的歌曲數）/ `updated`（已改寫的歌曲數）/ `samples` 與 `conflictSamples`（最多 20 筆 `{trackId, from, to, exists}`）/ `libraryRoot`（整理目標資料夾也一併改寫時為 `{from, to}`）。輸入錯誤時為 `400`。
- `GET /api/admin/library/relocate/suggestions` — 原路徑候選 `[{ "prefix": "...", "count": 12 }]`

由於這是改寫整個音樂庫的操作，因此與配對核准一樣放在管理 API（上方「管理 API」的條件）之下。

### 以 systemd 常駐

`~/.config/systemd/user/crateforge.service`：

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
journalctl --user -u crateforge -f     # 配對請求的那一行也會顯示在這裡
loginctl enable-linger $USER           # 登出後、重新開機後也持續執行
```

### 從外部使用時的注意事項

:::caution
請不要使用 `tailscale serve` 或 cloudflared 這類把外部連線轉送到 localhost 的方式。被轉送的連線會被視為來自這台 PC 本身（loopback），連寫入類 API 都能在沒有權杖的情況下通過。
從外部使用時，請以 `--lan`（LAN 公開）監聽，並以 tailnet 的 IP 等 **直接連線到 LAN 公開的連接埠**。這條路徑必須要有權杖。
:::

### 限制

- 目前的執行檔會連結 GTK / WebKitGTK 的共用函式庫。沒有顯示器也能啟動，但函式庫本身必須已安裝。不需要 GTK 的輕量建置（供 Orange Pi 等 aarch64 伺服器使用）預計日後提供。
- 無頭啟動時無法使用遠端播放（如上所述；系統匣常駐時可以使用）。

## AI 整合（讀寫 API）

公開可讀寫音樂庫、解析資料、播放清單的 REST API。主要端點：

### 讀取

- `GET /api/health` — 伺服器資訊 + 目前曲目數。另會回傳 `mode`（`desktop` / `server`）、`pid`、`capabilities`（`remotePlayback` / `analysis` / `transcode`）
- `GET /api/events` — Server-Sent Events。以與傳送到桌面視窗相同的名稱與內容，串流 `library-changed`、`analysis-progress`、`now-playing-changed`、`rip-progress` 等事件（認證與其他 GET 相同；`pairing-requested` 只會傳送給來自這台 PC 本身的連線）
- `GET /api/tracks`（`?q` 搜尋、`?album` 部分比對、`?genre` 類型標籤完全比對、offset/limit）。加上 `?albumExact=true` 可讓 `album` 完全比對
- `GET /api/tracks/{trackId}` / `POST /api/tracks/by-ids`（ID 列 → 曲目。屬唯讀查詢，LAN 端帶權杖也可使用）
- `GET /api/tracks/{trackId}/stream` — 音訊串流（`?native=true` 裝置可播放的格式不轉檔 / `?original=true` 原始檔 / `?fmt=aac&br=192` 轉為 AAC）
- `GET /api/tracks/{trackId}/analysis` — 解析結果（未解析時為 null）
- `GET /api/tracks/{trackId}/similar` — 相似曲
- `GET /api/now-playing` — DJ 助手目前的曲目（來源、對應的 `trackId`、候選）與本次工作階段的紀錄
- `GET /api/stats` / `GET /api/genres` / `GET /api/albums`
- `GET /api/playlists` / `GET /api/playlists/{id}`（含智慧型條件 `smartCriteria`） / `GET /api/playlists/{id}/tracks`
  （智慧型播放清單的 `trackCount` 為條件即時評估後的曲數）

指定曲目一律使用 **`trackId`**（路徑與內文皆同）。曲目 JSON 的 `id` 是 `trackId` 的**已棄用別名**（值相同）。
先前的版本在 `id` 回傳的是內部列編號，與 `trackId` 不同。新撰寫的用戶端請勿使用 `id`。

回傳曲目的 API（`/api/tracks` 系列・`/api/tracks/by-ids`・`/api/tracks/lookup`・`/similar`・`/api/playlists/{id}/tracks`・
`PATCH /api/tracks/{trackId}` 的回應）的 `bpm` 一律為**實效 BPM**（標籤的 BPM，沒有時為解析 BPM）。
需要標籤原值時，請加上 `?effectiveBpm=false` 明確指定（sync 角色的權杖也一律回傳標籤值）。
同步（取回・寫回）為避免把解析值存成標籤，一定會帶上 `?effectiveBpm=false` 發出請求。

標籤中沒有演出者 / 專輯的曲目不會以資料夾名稱補上，而是維持空白（曲名仍會以檔名補上）。
`GET /api/artists` 會把這些曲目彙整為一筆 `artist: ""`，並排在最後。
`GET /api/albums` 會把沒有專輯的曲目**依演出者**（連演出者也沒有的曲目則**依檔案的上層資料夾**）分成多筆 `album: ""`，並排在最後。
這些項目帶有 `albumKey`（依資料夾分的項目另有上層資料夾 `folderPath`），可用 `GET /api/tracks?albumKey=<albumKey>` 只取得該項目的曲目
（「未知的演出者」「未知的專輯」等顯示名稱請由用戶端自行加上）。
沒有演出者的曲目也可透過 `GET /api/tracks?artist=`（空值）取得，所有沒有專輯的曲目可透過 `GET /api/tracks?album=&albumExact=true` 取得。
沒有專輯演出者標籤的曲目，匯入時會以演出者作為專輯演出者（僅限音樂庫中的值，不會寫入檔案）。

查詢參數的布林值除了 `true` / `false` 之外，也接受 `1` / `0`。
用戶端送出 `Accept-Encoding: gzip` 時，較大的 JSON 回應（例如全部曲目清單）會以 gzip 壓縮回傳。

### 寫入（中繼資料）

- `PATCH /api/tracks/{trackId}` — 部分更新 name / artist / album / genre / year / bpm / rating / composer / comments 等。
  name / artist / album / genre / year / composer / comments 會寫回實際檔案的標籤，`rating` / `disabled` / `playCount` / `skipCount` 僅寫入 DB。
  `rating` 為 0〜100，超出範圍會回傳 `400`（不會更新任何內容）。只更新 `rating` 時不會推進 `dateModified`。
  也可更新排序用讀音 `sortName` / `sortArtist` / `sortAlbum` / `sortAlbumArtist`（`""` 表示清除），並寫回標籤。
  沒有專輯演出者標籤的曲目，只要 `albumArtist` 與演出者相同就不會寫入標籤。`PATCH` 中有指定 `albumArtist` 時，即使與演出者相同也會寫入。
- `PATCH /api/tracks`（`{trackIds, edit}` 或 `{persistentIds, edit}`） — 多曲一次更新。`trackIds` 與 `persistentIds` 只能指定其中一個（兩者皆有或皆無為 `400`）。
  找不到的曲目會以所指定的值（trackId / persistentId）列在 `notFound`。
- `PATCH /api/tracks/batch`（`[{ trackId, edit, expect? }, ...]`） — 一次對各曲套用不同的編輯。`edit` / `expect` 的格式與單曲 `PATCH` 相同。
  只要有一筆輸入有誤（例如超出範圍的 `rating`），就不寫入任何內容並回傳 `400`（`index` 為出錯的位置）。
  回應為 `{ updated, results }`，`results` 依送出順序列出 `{ trackId, status, fileWriteFailed, relocateFailed, error? }`，
  `status` 為單曲 `PATCH` 會回傳的狀態碼（`200` / `404` / `409` / `500`）。某一曲失敗也不會中斷其餘曲目。
- `POST /api/tracks/genre-tags/add` / `/remove` — 對類型標籤在尾端批次增減。

**防止指錯曲目（選用）**：`PATCH /api/tracks/{trackId}` 可接受標頭 `If-Match: <persistentId>`，
或內文的 `expect: { persistentId?, name?, artist?, album? }`。與目標曲目不符時**不寫入任何內容**並回傳 `409`，
內文的 `track`（`trackId` / `persistentId` / `name` / `artist` / `album`）會告知實際指到的曲目。
`PUT` / `DELETE /api/tracks/{trackId}/artwork` 也接受 `If-Match`。
以腳本大量改寫曲目時，建議使用以 `persistentIds` 指定的批次更新，或附上 `If-Match` / `expect` 的單曲更新。

中繼資料的寫入除了更新 DB 之外，還會 **寫回實際檔案的 ID3 / Vorbis / MP4 標籤**，
並即時反映到 GUI。寫回的處理與桌面 GUI 的編輯共用同一條路徑。
檔案中的值已相同的項目不會被改動（多個演出者、類型等，只要不變更該項目就會保留）。
若已設定整理目標資料夾（自動整理），會與 GUI 編輯相同，依編輯後的中繼資料 **移動資料夾並重新命名**，
回應中的 `locationPath` 即為移動後的路徑（移動失敗時編輯本身仍視為成功，並以 `relocateFailed` 告知）。

寫回的內容也包含 **BPM** 與 **Key**（與桌面端的編輯相同）。

- **BPM** — 以整數寫入 TBPM（ID3v2）/ tmpo（MP4）/ `BPM`（Vorbis Comments）。
  優先採用曲目自身的 BPM，未設定時則採用解析結果。
- **Key** — 將實際採用的調性（有手動覆寫則用覆寫值，否則用解析結果）寫入 **InitialKey**（ID3v2 TKEY / MP4 initialkey / Vorbis INITIALKEY），
  使用音樂記法（例如 `Am`）而非 Camelot。

### 執行解析

- `POST /api/tracks/analyze`（`{trackIds, force?}`） — 將指定曲目的 BPM / Key / Energy / 相似度解析排入背景佇列，以 `202` 回傳 `queued`（排入件數）等資訊。已解析的曲目除非 `force: true` 否則不會排入。每次請求最多 1000 筆。僅限 loopback（從 LAN 會回 `403`）。
- `GET /api/analysis/status` — 解析進度（`analyzed` / `total` / 佇列剩餘 `pending`）。排入後用來輪詢。

這與同步用、匯入其他裝置已計算之解析結果的 `POST /api/analysis` 不同。進度仍會照常顯示在桌面 GUI。

### 轉換並取代

將曲目轉換為其他格式，並讓**同一首曲目**（ID、評分、播放次數、播放清單、編輯過的標籤都不變）改指向新檔案。由於會移動、刪除檔案，**僅限 loopback**（從 LAN 不論權杖或角色一律回 `403`）。

- `POST /api/convert-replace`（`{trackIds, format?, bitrateKbps?, original?}`） — 開始背景工作，以 `202` 回傳 `{jobId, total}`。`format` 為 `mp3`（預設）/ `aac` / `opus` / `flac` / `alac` / `wav`，`bitrateKbps` 僅適用於有損格式（MP3 預設 320）。`original` 決定原始檔案的處理：`trash`（預設，作業系統的資源回收筒）或 `replaced`（保留在 `_replaced/<日期>/`）。每次請求最多 5000 筆。工作一次執行一個。
- `GET /api/convert-replace/{jobId}` — `state`（`queued` / `running` / `done` / `failed`）、`done` / `total`、`counts`（`ok` / `skipped` / `failed`）與每首曲目的 `results`。

`results` 的每個項目包含 `trackId`、`status`（`ok` / `skipped` / `failed`）、`reason`（`already_target_format` / `no_file` / `encode_failed` / `decode_failed` / `duration_mismatch` 等）、`warnings`（`lossy_to_lossy` = 有損轉有損，`trash_failed` = 無法移到資源回收筒，改保留在 `_replaced`）、`sourceCodec` / `sourceLossless`（由實際檔案判定）、`newLocationPath` 與 `original`（`{kind: "trashed" | "moved" | "keptShared" | ...}`）。

- 已是目標編碼且位元率相同或更低的曲目（例如 MP3 320 → MP3 320）不做任何事，回報為 `skipped`。有損轉有損不會拒絕，只會加上警告。
- 改指向之前會將新檔案完整解碼，並確認長度與原始檔案幾乎相同。失敗的曲目不會動到原始檔案與曲目資訊。
- 其他曲目也參照的原始檔案不會被移動。
- 篩選對象時可使用曲目的 `codec`（`ALAC` / `AAC` / `FLAC` / `MP3` …）、`bitrateKbps`、`bitDepth`（工作本身也會由實際檔案判定編碼，直接傳入候選也沒問題）。

### 匯入（檔案 / 資料夾）

將這台電腦上的音訊檔案、資料夾匯入資料庫。處理方式與 GUI 的「匯入」相同，整理目的資料夾的設定（複製並整理 / 原地參照）也照樣套用。由於會讀取這台電腦的路徑，**僅限 loopback**（從 LAN 不論權杖或角色一律回 `403`）。

- `POST /api/import/plan`（`{paths}`） — 匯入前的確認。遞迴掃描資料夾、讀取每個檔案的標籤並與資料庫比對（不會寫入任何東西）。回傳 `{total, counts, items}`，`counts` 為 `new` / `duplicate` / `samePath` / `broken` 的數量。`items` 的每個項目包含 `path`、`title` / `artist` / `album` / `durationMs`、`hits`（比對到的已匯入曲目：`trackId`、`name`、`artist`、`album`、`locationPath`、`kind` = `exact` / `probable` / `weak` 等）、`alreadyImportedSamePath`、`registeredPath`、`sourceBroken`，以及預設處理方式 `suggestedAction`（`import` / `skip`）與略過原因 `skipReason`（`same_path` / `broken` / `duplicate` / `null`）。
- `POST /api/import` — 執行匯入，完成後才回傳結果。主體為下列其中之一。
  - `{paths, duplicates?, importBroken?}` — 先建立計畫，再以預設處理方式匯入。路徑已登錄的檔案（`same_path`）、疑似補零損毀的檔案（`broken`）、與以其他檔案匯入的曲目為 `exact` / `probable` 相符的檔案（`duplicate`）不會匯入。`duplicates: "import"` 會將相符的檔案當成另一首曲目匯入，`importBroken: true` 則連疑似損毀的檔案也匯入。只有 `weak` 相符的檔案會匯入。
  - `{items}` — 以 `{path, action, replaceTrackId?}` 逐檔指定。`action` 為 `import` / `skip` / `replace`（將 `replaceTrackId` 曲目的檔案換成這個檔案；ID、評分、播放次數、播放清單都不變）。

回應包含 `imported` / `skipped` / `replaced` / `failed` 的數量，以及每個檔案的 `results`（`path`、`action`、`ok`、`error`、`trackId`、`newPath`、`oldFileMovedTo`）。指定 `paths` 時，計畫階段決定不匯入的檔案會列在 `planSkipped`（`path`、`reason`、`trackIds`、`registeredPath`）。

- `paths` 必須是絕對路徑，每次請求最多 1000 筆，可處理的檔案最多 20,000 個。相對路徑、不存在的路徑、空陣列會回 `400`。
- 收錄在其他專輯的同一首曲目（演出者、曲名、長度相同）會是 `probable` 相符，預設不匯入。想以專輯為單位收齊時，請先用 `/api/import/plan` 確認相符內容，再以 `duplicates: "import"` 或 `items` 指定。
- 請求在匯入完成前不會回應。大量匯入時請依資料夾分批。
- 僅限 loopback 的端點（匯入與「轉換並取代」）在 `Host` 不是 `localhost` / `127.0.0.1` / `[::1]`，或帶有非 loopback 的 `Origin` 時，同樣回 `403`。請以 `http://127.0.0.1:<連接埠>` 或 `http://localhost:<連接埠>` 呼叫。

### CD 擷取

從這台 PC（伺服器）的 CD 光碟機，在沒有畫面的情況下擷取 CD。與桌面版「擷取 CD」使用相同的處理。

- `GET /api/disc/drives` — CD 光碟機清單 `{ drives, default }`。
- `GET /api/disc?device=` — 是否放入光碟（`present`），放入時回傳 TOC（`toc`：`musicbrainzId`、`trackCount`、`trackLengthsSec`、`offsets` 等）。
- `GET /api/disc/lookup?device=` — MusicBrainz 的發行候選 `{ toc, source, candidates }`。先以 disc id 查詢，找不到時改以 TOC 查詢（`source` 為 `discId` / `toc` / `null`）。無法讀取光碟時為 `404`，無法連上 MusicBrainz 時為 `502`。
- `POST /api/rip`（`{device?, format?, tracks?, release?, trackActions?, outputDir?, addToLibrary?}`） — 開始擷取，以 `202` 回傳 `{jobId, job}`。`format` 為 `flac`（預設）/ `mp3` / `alac` / `wav`，`tracks` 為從 1 起算的音軌編號（空白則為發行的全部音軌），`release` 直接傳入 `/api/disc/lookup` 的候選（沒有時檔名會像「Track 01」）。`trackActions` 為已匯入歌曲的處理方式：`{position, action: "import" | "skip" | "replace", replaceTrackId?}`。
- `GET /api/rip` — 擷取狀態。`state`（`idle` / `running` / `done` / `failed` / `cancelled`）、`source`（`desktop` / `api`）、每個音軌的 `tracks`（`position`、`label`、`state`、`percent`、`stage`、`outputPath`）、`error`、`addedTracks` / `replacedTracks`、加入資料庫的歌曲 `importedTrackIds` 等。
- `POST /api/rip/cancel` — 要求中止擷取（`202`）。會在下一個音軌之前停止（Linux / macOS 也會停止正在讀取的音軌）。已擷取的音軌會保留。未在擷取時為 `409`。

- 省略 `device` 時使用第一台光碟機。`/api/disc/drives` 未列出的光碟機為 `400`。
- 省略輸出位置 `outputDir` 時，會整理到資料庫根目錄（整理資料夾）下並加入資料庫。未設定整理資料夾時為 `400`。只有從這台 PC 呼叫時才能指定 `outputDir`（絕對路徑）（從 LAN 為 `403`）。
- 同一時間只能擷取一張。擷取中（包含從桌面畫面開始的擷取）呼叫 `POST /api/rip` 會回傳 `409`（`job` 為目前狀態）。
- 進度也會透過 `GET /api/events` 的 `rip-progress`（`start` / `trackStart` / `trackProgress` / `trackDone` / `done`）送出。從 API 開始的擷取失敗或中止時會送出 `error`。
- 從 LAN 只有 sync 角色的權杖可以開始或中止（remote 角色為 `403`，狀態與光碟資訊可以讀取）。
- 不含 GTK 的伺服器專用版本無法擷取 CD（`/api/disc*` 與 `POST /api/rip` 為 `501`）。

### 播放清單

- `POST /api/playlists` — 新增建立
- `POST /api/playlists/{id}/tracks` — 加入曲目
- `DELETE /api/playlists/{id}/tracks/{trackId}` — 移除 1 首曲目

經由 API 的變更會以 `library-changed` 事件即時反映到執行中應用程式的 UI。
連續寫入多筆時，UI 的更新會合併為約每 0.5 秒一次。

**延後反映到 UI**：在寫入類請求加上 `?notify=false`，該請求就不會通知 UI，只記下「有變更」。
最後送出 `POST /api/library/notify`，即可將記下的變更一次反映（回應 `{ notified, artworkChanged }`；沒有記下的變更時不做任何事）。適合以腳本大量寫入時使用。

### 操作歷史與復原

桌面與 API 的變更都會記錄在操作歷史中（API 每個請求為 1 筆，來源為 `api`）。

- `GET /api/activity`（`?limit=50`（上限 200）、`?beforeId=`） — 由新到舊的清單 `{ items }`。每筆含 `id` / `createdAt` / `source`（`desktop` / `api` / `sync`（回寫、傳送至母艦、移出））/ `kind` / `summary` / `itemCount` / `undoState`（`available` / `unavailable` / `undone`）/ `undoReason` 等。LAN 也可帶權杖讀取。
- `GET /api/activity/{id}` — 上述內容加上 `changes: [{ target, field, before, after }]` 的詳細資料。不存在為 `404`。LAN 也可讀取。
- `POST /api/activity/{id}/undo`（本文可選 `{ "partial": true }`） — 對目前狀態套用相反的變更。成功為 `200 { status: "undone", activity, reverted, skipped }`。
  若對象之後已被改動，則不寫入任何內容並回傳 `409 { error, conflicts: [{ target, field, expected, current, reason }], revertable }`（`partial: true` 時只還原一致的項目）。
  已復原或無法復原的記錄同為 `409`，不存在為 `404`。**僅限本機迴路**（LAN 為 `403`）。

### AI 選曲（dj-curator）

此儲存庫同時也是 Claude Code 的 **plugin marketplace**。

```text
/plugin marketplace add tainakanchu/crateforge
/plugin install dj-curator@crateforge

# 從概念產生選曲初稿
/dj-curator:build-set 夏天黃昏的 chill house，90分鐘，輕鬆起步
```

方針是 AI **專注於候選池的篩選**，**曲序由人類用 GUI 細修**。
詳情請參閱 [dj-curator 的 README](https://github.com/tainakanchu/crateforge/tree/main/plugins/dj-curator)。

## 伺服器名稱

在設定的 **「モバイル・API」** 中可設定 **伺服器名稱**。這是顯示在行動版 / TV 伺服器清單中的名稱，未設定（留空）時為這台 PC 的主機名稱（也會用於 `/api/health` 的 `name` 與 mDNS 的 TXT）。


## 投放用媒體 URL

為了 [Google Cast 投放播放](../playback/)，有一個供投放裝置取得音源的端點 `GET /api/cast/media/{ticket}`（支援 `HEAD` 與 `Range`）。

- **僅供 Cast 使用**，不使用 LAN 權杖，而是以 **短效的 Media Ticket**（綁定單一曲目、有期限、可撤銷）驗證。
  票證無效 / 過期 / 已撤銷時會回傳 `404`。
- 票證會在切換曲目、中斷連線、結束應用程式時失效。LAN 權杖不會交給投放裝置。
- 此路徑上 `GET` / `HEAD` 以外的請求，仍需要一般的權杖。

## iPad 等的遙控 Web UI

啟用 LAN 公開後，可在瀏覽器開啟 **同源的遙控 Web UI**（`http://PC-IP:PORT/`）。
可從 iPad 等切換「在 PC 播放（遙控）」與「在此裝置播放」。
iOS 可用 **「加入主畫面」全螢幕應用程式化（PWA）**。

遙控具備 **播放 / 暫停、前後、搜尋、音量滑桿、隨機播放 / 重複播放的切換**，
狀態以 `GET /api/remote/state`（含 音量 / 隨機播放 / 重複播放）取得，操作以 `POST /api/remote/*`
（`play` / `pause` / `resume` / `next` / `prev` / `seek` / `volume` / `shuffle` / `repeat` 等）進行。
停止後的 `resume` 會從佇列目前位置的曲目重新播放。若要從佇列的任意位置播放，請使用
`POST /api/remote/play-at`（`{index}`，即 `GET /api/remote/queue` 的 `trackIds` 中的位置）；
若要替換佇列並立即播放，請在 `POST /api/remote/set-queue` 加上 `play: true`。

Web UI 也具備接近桌面本體的 **鍵盤快捷鍵**，按 `?` 可開啟一覽
（`Space` 播放 / 暫停、`J` / `K` 上一首 / 下一首、`Shift + ←` / `Shift + →` 5 秒搜尋、`S` 隨機播放、`R` 重複播放、
`Ctrl + ↑` / `Ctrl + ↓` 音量、`/` 與 `Ctrl + F` 搜尋、`Ctrl + L` 返回音樂庫、`↑` / `↓` 移動清單選取）。
即使在「在此裝置播放」時，也能從 Web UI 操作隨機播放 / 重複播放 / 音量。
