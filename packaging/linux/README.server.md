# Crateforge — Linux サーバー版 / Linux server build

デスクトップの画面 (Tauri / GTK / WebKitGTK) と再生エンジンを含まない、API サーバー専用のビルドです。
GTK の入っていない Linux サーバー (x86_64 / aarch64。Orange Pi・Raspberry Pi など) で動きます。

A build of Crateforge that contains only the API server, without the desktop UI (Tauri / GTK / WebKitGTK)
or the playback engine. It runs on Linux servers without GTK (x86_64 / aarch64, e.g. Orange Pi, Raspberry Pi).

## 起動 / Run

```sh
./crateforge --server --lan --data-dir ./data
```

- 引数なしでは起動しません (`--server` が必要。終了コード 64)。 / It refuses to start without `--server` (exit code 64).
- `--server` は常に `--headless` 扱いです。 / `--server` always runs headless.
- ペアリングの承認 / Approve a pairing: `./crateforge pair approve <CODE> --data-dir ./data`
- 変換配信・変換して置き換えには `ffmpeg` が PATH に要ります。 / Transcoding needs `ffmpeg` on PATH.
- systemd で常駐させる例は `crateforge-server.service` を見てください。 / See `crateforge-server.service` for a systemd example.

## 使えない機能 / Not included

再生 (`/api/remote/*` は 503)・Google Cast への再生・CD 取り込み・USB 書き出し・アプリ内アップデート。
Playback (`/api/remote/*` returns 503), casting, CD ripping, USB export and in-app updates.
