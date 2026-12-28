#!/usr/bin/env bash
set -euo pipefail

# Installs the package and uses it with real windows: in a container, or on a worker of GitHub.
# usage: live/run.sh <folder with the packages> <folder for pictures> [minutes to stay open]
if [ "${GITHUB_ACTIONS:-}" != true ] && [ ! -f /.dockerenv ]; then
  echo "this opens windows and installs a package, so it only runs on a worker or in a container" >&2
  exit 2
fi
packages=$(cd "$1" && pwd)
mkdir -p "$2"
out=$(cd "$2" && pwd)
minutes=${3:-0}
archives=$(cd "$(dirname "$0")/../crates/twinecut/tests/archives" && pwd)
desk=$(mktemp -d)
status=0

fail() {
  echo "FAILED: $*" >&2
  status=1
}

wait_for() {
  for _ in $(seq 150); do
    if "$@"; then return 0; fi
    sleep 0.2
  done
  return 1
}

case "$(uname -s)" in
  Linux)
    export DEBIAN_FRONTEND=noninteractive DISPLAY=:7
    sudo=$(command -v sudo || true)
    $sudo apt-get update -qq
    $sudo apt-get install -y -qq --no-install-recommends "$packages"/*.deb xvfb xdotool imagemagick dbus-x11 xdg-utils shared-mime-info desktop-file-utils procps openbox > /dev/null
    desktop-file-validate /usr/share/applications/twinecut.desktop
    Xvfb :7 -screen 0 1280x800x24 > /dev/null 2>&1 &
    trap 'kill $(jobs -p) 2> /dev/null || true' EXIT
    wait_for xdotool getdisplaygeometry > /dev/null 2>&1
    eval "$(dbus-launch --sh-syntax)"
    openbox > /dev/null 2>&1 &
    launch() { twinecut-window "$@" > "$out/output.txt" 2>&1 & }
    picture() { import -window root "$out/$1.png"; }
    shown() { xdotool search --onlyvisible --name '^twinecut$' > /dev/null 2>&1; }
    write() { xdotool type --delay 30 "$1"; xdotool key Return; }
    processes() { pgrep -f 'twinecut-window|WebKit' || true; }
    grep -q '^application/x-7z-compressed=.*twinecut.desktop' /usr/share/applications/mimeinfo.cache || fail "the system does not offer it for a 7z"
    ;;
  Darwin)
    mount=$(mktemp -d)
    hdiutil attach -quiet -nobrowse -mountpoint "$mount" "$packages"/*.dmg
    cp -R "$mount/twinecut.app" /Applications/
    hdiutil detach -quiet "$mount"
    codesign --verify --strict --deep /Applications/twinecut.app
    launch() { open -a /Applications/twinecut.app "$@"; }
    picture() { screencapture -x "$out/$1.png"; }
    shown() { osascript -e 'tell application "System Events" to if (count windows of process "twinecut-window") is 0 then error "none"' > /dev/null 2>&1; }
    write() { osascript -e "tell application \"System Events\" to keystroke \"$1\"" -e 'tell application "System Events" to key code 36'; }
    processes() { pgrep -f 'twinecut-window|com.apple.WebKit' || true; }
    ;;
  *)
    (cd "$desk" && 7z x "$packages"/twinecut-app-*-x86_64.zip > /dev/null)
    app=$(echo "$desk"/twinecut-app-*/twinecut-window.exe)
    launch() {
      if [ "$1" = --pack ]; then "$app" --pack "$(cygpath -w "$2")" & else "$app" "$(cygpath -w "$1")" & fi
    }
    picture() {
      powershell -NoProfile -Command "Add-Type -AssemblyName System.Windows.Forms, System.Drawing; \$b = [Windows.Forms.Screen]::PrimaryScreen.Bounds; \$p = New-Object Drawing.Bitmap \$b.Width, \$b.Height; [Drawing.Graphics]::FromImage(\$p).CopyFromScreen(0, 0, 0, 0, \$p.Size); \$p.Save('$(cygpath -w "$out/$1.png")')"
    }
    shown() { powershell -NoProfile -Command "if (Get-Process twinecut-window -ErrorAction SilentlyContinue | Where-Object MainWindowTitle -eq 'twinecut') { exit 0 } else { exit 1 }"; }
    write() { powershell -NoProfile -Command "\$w = New-Object -ComObject wscript.shell; \$null = \$w.AppActivate('twinecut'); Start-Sleep 1; \$w.SendKeys('$1{ENTER}')"; }
    processes() { ps -W | awk '/twinecut-window|msedgewebview2/ { print $4 }'; }
    ;;
esac

running() { if command -v pgrep > /dev/null; then pgrep -f twinecut-window > /dev/null; else [ -n "$(processes)" ]; fi; }
gone() { ! running; }

echo "a double click"
cp "$archives/deflate.zip" "$desk/one.zip"
launch "$desk/one.zip"
wait_for test -f "$desk/tree/docs/a.txt" || fail "nothing was unpacked"
wait_for gone || fail "it stays after its work"
picture unpacked

echo "a rar"
cp "$archives/rar5-links.rar" "$desk/two.rar"
rm -rf "$desk/tree"
launch "$desk/two.rar"
wait_for test -f "$desk/tree/docs/lines.txt" || fail "the rar was not unpacked"
cmp "$desk/tree/docs/a.txt" <(echo hello) || fail "the rar came out wrong"
wait_for gone || fail "it stays after its work"

echo "a password"
rm -rf "$desk/tree"
cp "$archives/aes256.zip" "$desk/locked.zip"
launch "$desk/locked.zip"
wait_for shown || fail "no window asks for the password"
sleep 3
picture password
write 'not it'
sleep 3
picture wrong
write secret
if ! wait_for test -f "$desk/tree/docs/a.txt"; then
  picture not-unpacked
  fail "the password was not taken"
fi
wait_for gone || fail "it stays after its work"

echo "a damaged archive"
head -c 3000 "$archives/pax.tar.gz" > "$desk/half.tar.gz"
launch "$desk/half.tar.gz"
wait_for shown || fail "no window tells about the damage"
sleep 3
picture damaged
if [ -e "$desk/half" ]; then fail "half an archive looks like a whole one"; fi

if [ "$(uname -s)" = Darwin ]; then
  echo "every part of the window"
  "$(dirname "$0")/mac.sh" "$out" || status=1
  launch "$desk/half.tar.gz"
  wait_for shown || fail "no window tells about the damage"
else
  echo "packing, as the menu of the files starts it"
  mkdir -p "$desk/notes"
  echo hello > "$desk/notes/letter.txt"
  launch --pack "$desk/notes"
  wait_for shown || fail "no window asks how to pack"
  sleep 3
  picture packing
  write ''
  if ! wait_for test -s "$desk/notes.zip"; then
    picture not-packed
    fail "nothing was packed"
  fi
fi

echo "staying open"
# shellcheck disable=SC2046 # one word for every process
measure() { ps -o pid=,time=,rss=,comm= -p $(processes | paste -sd, -) 2> /dev/null || ps -W | grep -E 'twinecut|webview2'; }
measure | tee "$out/before.txt"
for ((minute = 1; minute <= minutes; minute++)); do
  for _ in 1 2 3 4 5 6; do
    launch "$desk/one.zip"
    sleep 10
  done
  echo "minute $minute: $(measure | tr -s ' ' | tr '\n' ';')"
done
sleep 10
measure | tee "$out/after.txt"
if command -v lsof > /dev/null && lsof -nP -a -i -p "$(processes | paste -sd, -)" 2> /dev/null; then
  fail "it opened a network connection"
fi
exit "$status"
