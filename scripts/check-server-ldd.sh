#!/usr/bin/env bash
# Linux サーバー版 (`--no-default-features`、#88) のバイナリが、GUI (GTK / WebKitGTK / libsoup /
# JavaScriptCore / AppIndicator) と音声出力 (ALSA)・libdiscid にリンクしていないことを確かめる。
# 使い方: scripts/check-server-ldd.sh <path/to/crateforge>
set -euo pipefail
bin="${1:?usage: check-server-ldd.sh <binary>}"
echo "=== ldd $bin ==="
ldd "$bin"
if ldd "$bin" | grep -Ei 'gtk|gdk|webkit|soup|javascriptcore|appindicator|asound|discid'; then
  echo "::error::the server build links GUI / audio libraries (see above)"
  exit 1
fi
echo "ok: no GTK / WebKitGTK / libsoup / JavaScriptCore / AppIndicator / ALSA / libdiscid"
