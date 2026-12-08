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

## AI 整合（讀寫 API）

公開可讀寫音樂庫、解析資料、播放清單的 REST API。主要端點：

### 讀取

- `GET /api/health` — 伺服器資訊 + 目前曲目數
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

查詢參數的布林值除了 `true` / `false` 之外，也接受 `1` / `0`。
用戶端送出 `Accept-Encoding: gzip` 時，較大的 JSON 回應（例如全部曲目清單）會以 gzip 壓縮回傳。

### 寫入（中繼資料）

- `PATCH /api/tracks/{trackId}` — 部分更新 name / artist / album / genre / year / bpm / rating / composer / comments 等。
  name / artist / album / genre / year / composer / comments 會寫回實際檔案的標籤，`rating` / `disabled` / `playCount` / `skipCount` 僅寫入 DB。
  `rating` 為 0〜100，超出範圍會回傳 `400`（不會更新任何內容）。只更新 `rating` 時不會推進 `dateModified`。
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
