#!/usr/bin/env bash
# macOS の .app を実際に起動して、AppleScript と Dock のメニューを確かめる (CI の check-macos)。
#
# usage: scripts/macos-smoke.sh <path/to/Crateforge.app> [<ログの出力先>]
#
# 間違った答え・クラッシュは失敗にする。ランナーの制約 (オートメーションの許可を聞くダイアログが出て
# osascript が進まない・オーディオデバイスが無い) は ::warning:: を出して、その先の確認を飛ばす。
# 外部コマンドは止まり得るので、すべて wd (perl の alarm。macOS には GNU timeout が無い) で見張る。
set -uo pipefail

APP="$(cd "${1:?usage: $0 <Crateforge.app> [<out-dir>]}" && pwd)"
OUT="${2:-$(mktemp -d)}"
mkdir -p "$OUT"
BIN="$APP/Contents/MacOS/crateforge"
WORK="$(mktemp -d)"
PIDS=""
FAILED=0
SKIPPED=""

wd() {
  local secs="$1"
  shift
  perl -e 'alarm shift; exec @ARGV or die "exec $ARGV[0]: $!\n"' "$secs" "$@"
}
ok() { echo "ok: $*"; }
note() { echo "note: $*"; }
fail() {
  echo "::error::$*"
  FAILED=1
}
skip() {
  echo "::warning::skipped: $*"
  SKIPPED="$SKIPPED\n  - $*"
}
section() { echo; echo "=== $* ==="; }

cleanup() {
  local pid
  for pid in $PIDS; do
    kill "$pid" 2>/dev/null || true
  done
  sleep 1
  for pid in $PIDS; do
    kill -9 "$pid" 2>/dev/null || true
  done
  rm -rf "$WORK"
}
trap cleanup EXIT

# --- AppleScript -----------------------------------------------------------

OSA_OUT=""
# このアプリへ 1 行送る。出力 (エラーも) は OSA_OUT、終了コードをそのまま返す (142 = 時間切れ)。
osa() {
  OSA_OUT="$(wd 30 osascript -e "tell application \"$APP\" to $1" 2>&1)"
}

# 許可のダイアログで止まった・断られたか。
osa_blocked() {
  [ "$1" -eq 142 ] || grep -qE -- '-1743|-1712|Not authori[sz]ed' <<< "$OSA_OUT"
}

# <説明> <式> <期待する答え>
expect() {
  local rc=0
  osa "$2" || rc=$?
  if [ "$rc" -eq 0 ] && [ "$OSA_OUT" = "$3" ]; then
    ok "$1: $2 -> $OSA_OUT"
  else
    fail "$1: '$2' returned '$OSA_OUT' (exit $rc), expected '$3'"
  fi
}

# <説明> <式> <期待する答え>: 状態は遅れて届くので、合うまで 10 秒待つ。
expect_soon() {
  local i rc
  for i in 1 2 3 4 5 6 7 8 9 10; do
    rc=0
    osa "$2" || rc=$?
    if [ "$rc" -eq 0 ] && [ "$OSA_OUT" = "$3" ]; then
      ok "$1: $2 -> $OSA_OUT (try $i)"
      return 0
    fi
    sleep 1
  done
  fail "$1: '$2' returned '$OSA_OUT' (exit $rc), expected '$3'"
  return 1
}

# <コマンド>: エラーにならず、何も返さない。
expect_command() {
  local rc=0
  osa "$1" || rc=$?
  if [ "$rc" -eq 0 ] && [ -z "$OSA_OUT" ]; then
    ok "command: $1"
  else
    fail "command '$1' returned '$OSA_OUT' (exit $rc)"
  fi
}

# --- アプリのログ ------------------------------------------------------------

# <pid> <ログ> <秒> <正規表現>
wait_log() {
  local i=0
  while [ "$i" -lt "$3" ]; do
    grep -qE -- "$4" "$2" 2>/dev/null && return 0
    kill -0 "$1" 2>/dev/null || return 1
    sleep 1
    i=$((i + 1))
  done
  return 1
}

# <pid> <データフォルダ> <説明>: 起動の後に確かめること。
check_log() {
  if ! kill -0 "$1" 2>/dev/null; then
    fail "$3: the app is not running any more"
  fi
  if grep -qF 'Dock menu installed (5 items)' "$2/crateforge.log" 2>/dev/null; then
    ok "$3: the Dock menu is installed"
  else
    fail "$3: the log has no 'Dock menu installed (5 items)' line"
  fi
  if grep -nE '\[PANIC\]|Objective-C exception|panicked' "$2/crateforge.log"; then
    fail "$3: the log has a panic or an Objective-C exception (see above)"
  fi
}

# --- 1. バンドルの中身 --------------------------------------------------------

section "bundle"
PLIST="$APP/Contents/Info.plist"
plist() { /usr/libexec/PlistBuddy -c "Print :$1" "$PLIST" 2>&1; }
[ "$(plist NSAppleScriptEnabled)" = true ] || fail "Info.plist: NSAppleScriptEnabled is '$(plist NSAppleScriptEnabled)'"
SDEF="$APP/Contents/Resources/$(plist OSAScriptingDefinition)"
if [ -f "$SDEF" ]; then ok "dictionary: $SDEF"; else fail "the scripting dictionary is missing: $SDEF"; fi
if wd 60 codesign --verify --deep --strict "$APP"; then ok "code signature"; else fail "codesign --verify failed"; fi

section "scripting dictionary"
if wd 60 sdef "$APP" > "$OUT/sdef.xml" 2> "$OUT/sdef.err" && grep -q 'name="playpause"' "$OUT/sdef.xml"; then
  ok "sdef reads the dictionary"
else
  cat "$OUT/sdef.err"
  fail "sdef cannot read the dictionary"
fi
if [ -f /System/Library/DTDs/sdef.dtd ]; then
  if wd 60 xmllint --noout --dtdvalid /System/Library/DTDs/sdef.dtd "$SDEF"; then
    ok "the dictionary is valid against sdef.dtd"
  else
    echo "::warning::the dictionary does not validate against sdef.dtd (see above)"
  fi
fi
# 用語だけの確認 (アプリへイベントを送らないので、オートメーションの許可は要らない)。
cat > "$WORK/terms.applescript" <<APPLESCRIPT
tell application "$APP"
	playpause
	play
	pause
	next track
	previous track
	if player state is playing or player state is paused or player state is stopped then
		if exists current track then
			set t to {name, artist, album} of current track
			set n to name of current track
		end if
	end if
end tell
APPLESCRIPT
if wd 60 osacompile -o "$WORK/terms.scpt" "$WORK/terms.applescript"; then
  ok "osacompile knows every term"
else
  fail "osacompile does not know the terms"
fi

# --- 2. トレイ常駐 (ウィンドウ無し) ---------------------------------------------

section "tray mode (no window)"
DATA="$OUT/data-tray"
mkdir -p "$DATA"
"$BIN" --server --no-lan --port 0 --data-dir "$DATA" > "$OUT/tray.out" 2>&1 &
PID=$!
PIDS="$PIDS $PID"
if wait_log "$PID" "$DATA/crateforge.log" 90 'server mode start \(tray'; then
  ok "started (pid $PID)"
else
  cat "$OUT/tray.out" "$DATA/crateforge.log" 2>/dev/null
  fail "the app did not start in tray mode"
  exit 1
fi
sleep 2
check_log "$PID" "$DATA" "tray mode"
BASE="http://127.0.0.1:$(cat "$DATA/server-port")"

OSA=1
rc=0
osa 'player state' || rc=$?
if osa_blocked "$rc"; then
  OSA=0
  echo "osascript: exit $rc, output '$OSA_OUT'"
  # アプリが固まっているのか、許可待ちなのかを見分けるための材料。
  wd 30 sample "$PID" 1 -file "$OUT/sample.txt" > /dev/null 2>&1 || true
  sed -n '/Call graph/,$p' "$OUT/sample.txt" 2>/dev/null | head -40
  wd 60 log show --last 2m --style compact --predicate 'subsystem == "com.apple.TCC"' 2>/dev/null \
    | grep -iE 'AppleEvents|crateforge|osascript' | tail -20
  skip "AppleScript replies (osascript could not send events: the runner probably waits for the Automation permission; see the lines above)"
fi

if [ "$OSA" -eq 1 ]; then
  section "nothing loaded"
  expect "nothing loaded" 'player state' stopped
  expect "nothing loaded" 'exists current track' false
  for c in playpause play pause 'next track' 'previous track'; do expect_command "$c"; done
  sleep 1
  expect "after commands with an empty queue" 'player state' stopped
  rc=0
  osa 'get current track' || rc=$?
  note "current track -> '$OSA_OUT' (exit $rc)"
  rc=0
  osa 'get name of current track' || rc=$?
  if [ "$rc" -eq 142 ]; then
    fail "name of current track hangs when nothing is loaded"
  elif [ "$rc" -eq 0 ] && [ "$OSA_OUT" != "missing value" ]; then
    fail "name of current track returned '$OSA_OUT' when nothing is loaded"
  else
    ok "name of current track, nothing loaded -> '$OSA_OUT' (exit $rc)"
  fi
  expect "standard properties" 'frontmost is in {true, false}' true
fi

section "play a generated WAV through the local API"
api() { # <method> <path> [<json>]
  curl -sS --noproxy '*' --max-time 60 -X "$1" -H 'Content-Type: application/json' \
    ${3:+--data "$3"} -w '\n%{http_code}' "$BASE$2"
}
json() { python3 -c "import json,sys; print(json.load(sys.stdin)$1)"; }
TITLE='Smoke & 試験 "曲"'
ARTIST='Test & Artist'
ALBUM='Test Album'
python3 - "$WORK/smoke.wav" <<'PY'
import math, struct, sys, wave
rate = 22050
with wave.open(sys.argv[1], "wb") as w:
    w.setnchannels(1)
    w.setsampwidth(2)
    w.setframerate(rate)
    w.writeframes(b"".join(struct.pack("<h", int(600 * math.sin(i * 0.06))) for i in range(rate * 120)))
PY
res="$(api POST /api/import "{\"paths\": [\"$WORK/smoke.wav\"]}")"
echo "import: $res"
TRACK="$(api GET /api/tracks | sed '$d' | json '[0]["trackId"]')"
PLAYING=0
if [ -z "$TRACK" ]; then
  fail "the generated WAV was not imported"
else
  body="$(TITLE="$TITLE" ARTIST="$ARTIST" ALBUM="$ALBUM" python3 -c \
    'import json,os; print(json.dumps({"name": os.environ["TITLE"], "artist": os.environ["ARTIST"], "album": os.environ["ALBUM"]}))')"
  echo "edit: $(api PATCH "/api/tracks/$TRACK" "$body")"
  res="$(api POST /api/remote/play "{\"trackId\": $TRACK}")"
  echo "play: $res"
  sleep 2
  state="$(api GET /api/remote/state | sed '$d')"
  echo "state: $state"
  if [ "$(printf '%s' "$state" | json '["isPlaying"]')" = True ]; then
    PLAYING=1
  else
    skip "playback (the app cannot play here; the runner probably has no audio device)"
  fi
fi

if [ "$OSA" -eq 1 ] && [ "$PLAYING" -eq 1 ]; then
  section "a track is loaded"
  expect_soon "playing" 'player state' playing
  expect "playing" 'name of current track' "$TITLE"
  expect "playing" 'artist of current track' "$ARTIST"
  expect "playing" 'album of current track' "$ALBUM"
  expect "playing" 'exists current track' true
  expect "playing" 'player state is playing' true
  rc=0
  osa 'get current track' || rc=$?
  note "current track -> '$OSA_OUT' (exit $rc)"
  [ "$rc" -eq 0 ] || fail "current track cannot be returned: $OSA_OUT"
  expect_command pause
  expect_soon "after pause" 'player state' paused
  expect "paused" 'name of current track' "$TITLE"
  expect_command play
  expect_soon "after play" 'player state' playing
  expect_command playpause
  expect_soon "after playpause" 'player state' paused
fi
check_log "$PID" "$DATA" "tray mode, at the end"
others="$(pgrep -x crateforge | grep -vx "$PID" || true)"
[ -z "$others" ] || fail "AppleScript started another process instead of using the running one: $others"
kill "$PID" 2>/dev/null
for _ in 1 2 3 4 5 6 7 8 9 10; do
  kill -0 "$PID" 2>/dev/null || break
  sleep 1
done
kill -9 "$PID" 2>/dev/null || true

# --- 3. 通常起動 (ウィンドウあり、LaunchServices 経由) ------------------------------

section "normal launch"
DATA="$OUT/data-window"
mkdir -p "$DATA"
if ! wd 60 open -n "$APP" --args --data-dir "$DATA"; then
  fail "open could not start the app"
fi
PID=""
for _ in $(seq 1 60); do
  PID="$(pgrep -f -- "--data-dir $DATA" | head -n 1)"
  [ -n "$PID" ] && grep -qF 'Dock menu' "$DATA/crateforge.log" 2>/dev/null && break
  sleep 1
done
if [ -z "$PID" ]; then
  fail "the app did not start with a window"
else
  PIDS="$PIDS $PID"
  # 画面を開いた直後の失敗も拾えるよう、少し待つ。
  sleep 10
  check_log "$PID" "$DATA" "normal launch"
  wd 20 screencapture -x "$OUT/window.png" || note "no screenshot"
  if [ "$OSA" -eq 1 ]; then
    expect "normal launch" 'player state' stopped
    # メニューの「終了」と同じ経路 (terminate:) で終わること。
    rc=0
    osa quit || rc=$?
    for _ in $(seq 1 20); do
      kill -0 "$PID" 2>/dev/null || break
      sleep 1
    done
    if kill -0 "$PID" 2>/dev/null; then
      fail "the app did not quit (osascript exit $rc: '$OSA_OUT')"
    else
      ok "quit"
    fi
  fi
fi

section "result"
if [ -n "$SKIPPED" ]; then printf 'not checked:%b\n' "$SKIPPED"; fi
if [ "$FAILED" -ne 0 ]; then
  echo "macOS smoke test: FAILED"
  exit 1
fi
echo "macOS smoke test: passed"
