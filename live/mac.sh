#!/usr/bin/env bash
set -uo pipefail

# Uses every part of the window in the real application on macOS. live/run.sh starts it when the
# application is installed.
# usage: live/mac.sh <folder for pictures>
out=$1
here=$(cd "$(dirname "$0")/.." && pwd)
archives=$here/crates/twinecut/tests/archives
command=/Applications/twinecut.app/Contents/MacOS/twinecut
choices="$HOME/Library/Application Support/io.github.umpty.twinecut/choices.json"
desk=$HOME/desk
status=0
rm -rf "$desk"
mkdir -p "$desk"/{look,taken,drop,notes/deep,packed,service}
swiftc -swift-version 5 -suppress-warnings "$here/live/mac.swift" -o "$desk/driver" || exit 1

if ! "$desk/driver" trusted; then
  echo "SKIPPED: this system does not let a program press buttons"
  exit 0
fi

screencapture -x "$out/first.png" &
"$desk/driver" allow
wait

start() {
  open -a /Applications/twinecut.app
  sleep 3
  "$desk/driver" front
}
do_it() {
  if ! "$desk/driver" "$@"; then
    status=1
    screencapture -x "$out/failed-$1-$SECONDS.png"
    return 1
  fi
}
must() {
  for _ in $(seq 40); do
    if "$@" 2> /dev/null; then return; fi
    sleep 0.25
  done
  echo "FAILED: $*" >&2
  screencapture -x "$out/failed-$SECONDS.png"
  status=1
}
# A drag that Finder did not notice says nothing about the application.
drop() {
  local path=$1
  shift
  for _ in 1 2 3; do
    "$desk/driver" drag "$path"
    if "$@"; then return; fi
    echo "dragging $path again"
  done
}
quit() {
  osascript -e 'tell application id "io.github.umpty.twinecut" to quit' > /dev/null 2>&1
  sleep 1
}

echo "a look inside, and one file taken out"
cp "$archives/deflate.zip" "$desk/look/photos.zip"
start
do_it press 'Look inside' && "$desk/driver" choose "$desk/look/photos.zip"
do_it see tree
screencapture -x "$out/inside.png"
do_it row tree twice
do_it see docs
do_it row docs twice
do_it row a.txt
do_it press 'Take out'
must cmp "$desk/look/a.txt" <(echo hello)
must test ! -e "$desk/look/tree"
do_it fill Search noise
do_it row tree/noise.bin
do_it press 'Take out to' && "$desk/driver" choose "$desk/taken"
must test -s "$desk/taken/noise.bin"
screencapture -x "$out/taken.png"
quit

echo "the settings, also after a new start"
start
do_it press Settings
do_it check 'Always make a folder'
screencapture -x "$out/settings.png"
do_it press Done
must grep -q '"alwaysFolder": true' "$choices"
quit

echo "an archive dropped on the window"
start
cp "$archives/deflate.zip" "$desk/drop/box.zip"
drop "$desk/drop/box.zip" test -f "$desk/drop/box/tree/docs/a.txt"
# The folder around it is what the settings ask for.
must test -f "$desk/drop/box/tree/docs/a.txt"
screencapture -x "$out/dropped.png"

echo "a folder dropped on the window, packed with a password and a name of its own"
echo secret-thing > "$desk/notes/deep/letter.txt"
drop "$desk/notes" "$desk/driver" see "Add files"
"$desk/driver" front
do_it fill Name letters
do_it select Kind .7z
do_it press desk && "$desk/driver" choose "$desk/packed"
do_it fill Password geheim
do_it fill Repeat geheim
screencapture -x "$out/packing.png"
do_it press Pack
must test -s "$desk/packed/letters.7z"
must env TWINECUT_PASSWORD=geheim "$command" test --quiet "$desk/packed/letters.7z"
if "$command" test --quiet "$desk/packed/letters.7z" 2> /dev/null; then
  echo "FAILED: it opens without the password" >&2
  status=1
fi
quit

echo "the menu Services of Finder"
echo one > "$desk/service/one.txt"
/System/Library/CoreServices/pbs -update
sleep 3
do_it service "$desk/service/one.txt"
do_it see one.txt
"$desk/driver" front
screencapture -x "$out/service.png"
do_it press Pack
must "$command" test --quiet "$desk/service/one.txt.zip"
quit
exit "$status"
