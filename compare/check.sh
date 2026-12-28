#!/usr/bin/env bash
set -euo pipefail

# Unpacks every archive that make.sh made and compares the result with the tree it was made of.
twinecut=$1
archives=$2
work=$3
export TWINECUT_PASSWORD=secret
status=0

# What twinecut says that it does not read. Everything else has to come out right.
unreadable=''

state() {
  (cd "$1" && find . -mindepth 1 \( -type d -printf "%P %y ${2/\%s/}\n" -o -printf "%P %y $2 %l\n" \) | LC_ALL=C sort)
}

for archive in "$archives"/*; do
  name=${archive##*/}
  case "$name" in
    *.z[0-9]* | *.[0-9][0-9][2-9] | *.[0-9][1-9][0-9] | *.part[2-9].* | *.part[0-9][02-9].* | *.r[0-9]*) continue ;;
  esac
  target=$(mktemp -d)
  if [ "$name" = bomb.tar.gz ]; then
    if "$twinecut" unpack --to "$target" "$archive" 2> "$target.err" || ! grep -q 'far more than its own size' "$target.err" || [ -n "$(ls -A "$target")" ]; then
      echo "$name: expected to be refused: $(cat "$target.err")" >&2
      status=1
    fi
    continue
  fi
  if "$twinecut" unpack --folder --to "$target" "$archive" > "$target.out" 2> "$target.err"; then
    code=0
  else
    code=$?
  fi
  if [[ " $unreadable " == *" $name "* ]]; then
    if [ "$code" != 1 ] || [ -n "$(ls -A "$target")" ]; then
      echo "$name: expected to be refused, exit $code" >&2
      status=1
    fi
    continue
  fi
  folder=$(find "$target" -mindepth 1 -maxdepth 1)
  want=$work/tree
  parts='%s %m %TY-%Tm-%Td %TH:%TM'
  case "$name" in
    holes*) want=$work/want-holes ;;
    long*) want=$work/want-long parts='%s' ;;
    text-*) want=$work/want-text parts='%s' ;;
    program-*) want=$work/want-program parts='%s' ;;
    lines*) want=$work/want-lines parts='%s' ;;
    twice* | stream*) want=$work/want-${name%%.*} parts='%s' ;;
    bcj2*) want=$work/want-bcj2 parts='%s' ;;
    # Discs keep other permissions, and without Rock Ridge no links and names in capitals.
    ridge*) parts='%s %TY-%Tm-%Td %TH:%TM' ;;
    joliet*) want=$work/want-disc parts='%s' ;;
    plain.iso) want=$work/want-capitals parts='%s' ;;
    *) folder=$folder/tree ;;
  esac
  if [ "$code" != 0 ] || ! diff <(state "$want" "$parts") <(state "$folder" "$parts") || ! diff -r --no-dereference "$want" "$folder"; then
    echo "$name: exit $code: $(cat "$target.err")" >&2
    status=1
  elif ! "$twinecut" test --quiet "$archive"; then
    echo "$name: test says that it is not whole" >&2
    status=1
  else
    echo "$name"
  fi
done

# A disk of one megabyte that is almost full. Nothing may stay behind on it.
if [ -d /small ]; then
  head -c 2000000 /dev/urandom > "$work/noise"
  tar -C "$work" -czf "$work/noise.tar.gz" noise
  if "$twinecut" unpack --to /small "$work/noise.tar.gz" 2> "$work/full.err" || ! grep -q 'no room' "$work/full.err" || [ -n "$(ls -A /small)" ]; then
    echo "full disk: $(cat "$work/full.err") $(ls -A /small)" >&2
    status=1
  fi
fi
exit "$status"
