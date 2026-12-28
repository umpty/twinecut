#!/usr/bin/env bash
set -euo pipefail

# Makes archives of an invented tree with the programs that people use. Runs in a container or on a
# worker, never on somebody's computer: compare/run.sh says how.
out=$1
work=$2
mkdir -p "$out" "$work"
cd "$work"
mkdir -p tree/docs tree/bin tree/empty
printf 'hello\n' > tree/docs/a.txt
awk 'BEGIN { for (i = 0; i < 3000; i++) print "line", i * 7919 % 10007 }' > tree/docs/lines.txt
awk 'BEGIN { for (i = 0; i < 4000; i++) printf "%c", (i * i * 31 + i * 7) % 255 + 1 }' > tree/noise.bin
: > tree/none
printf '#!/bin/sh\necho run\n' > tree/bin/run
chmod 755 tree/bin/run
chmod 640 tree/docs/a.txt
ln -s docs/a.txt tree/link
ln tree/docs/a.txt tree/hard
find tree -exec touch -h -d '2021-03-04 05:06:08 UTC' {} +
export TZ=UTC
seven=$(command -v 7z || command -v 7zz)

zip -qryX "$out/deflate.zip" tree
zip -qryX0 "$out/store.zip" tree
zip -qryX -Z bzip2 "$out/bzip2.zip" tree
zip -qryX -P secret "$out/old-password.zip" tree
for method in LZMA Deflate64 PPMd; do "$seven" a -bso0 -snl -tzip -mm=$method "$out/$method.zip" tree; done
for bits in 128 192 256; do "$seven" a -bso0 -snl -tzip -psecret -mem=AES$bits "$out/aes$bits.zip" tree; done
zip -qryX -fz "$out/zip64.zip" tree
zip -qryX0 -s 64k "$out/split.zip" tree
"$seven" a -bso0 -snl -tzip -mx0 -v16k "$out/cut.zip" tree
printf 'zip in a pipe\n' > pipe.txt; cat pipe.txt | zip -q - - > "$out/stream.zip"

"$seven" a -bso0 -snl "$out/lzma2.7z" tree
"$seven" a -bso0 -snl -psecret "$out/password.7z" tree
"$seven" a -bso0 -snl -psecret -mhe=on "$out/names.7z" tree
"$seven" a -bso0 -snl -ms=off -m0=PPMd "$out/blocks.7z" tree
"$seven" a -bso0 -snl -m0=BCJ2 -m1=LZMA -m2=LZMA -m3=LZMA -mb0:1 -mb0s1:2 -mb0s2:3 "$out/bcj2.7z" /bin/true tree/docs
"$seven" a -bso0 -snl -mx0 -v16k "$out/cut.7z" tree

tar --format=gnu -cf "$out/plain.tar" tree
tar --format=posix -czf "$out/pax.tar.gz" tree
tar --format=v7 -cf "$out/old.tar" tree
for kind in "bz2 bzip2" "xz xz" "zst zstd" "lz lzip" "lz4 lz4" "Z compress"; do set -- $kind; tar -c tree | $2 -c > "$out/one.tar.$1"; done
tar -c tree | xz --format=lzma -c > "$out/one.tar.lzma"
gzip -c tree/docs/lines.txt > "$out/lines.txt.gz"
{ gzip -c tree/docs/a.txt; gzip -c tree/docs/a.txt; } > "$out/twice.gz"
{ zstd -qc tree/docs/a.txt; zstd -qc tree/docs/a.txt; } > "$out/twice.zst"
compress -c tree/docs/lines.txt > "$out/lines.txt.Z"
truncate -s 3M holes; printf start | dd of=holes conv=notrunc status=none; printf end | dd of=holes bs=1 seek=2000000 conv=notrunc status=none
touch -d '2021-03-04 05:06:08 UTC' holes
tar -S --format=gnu -cf "$out/holes-gnu.tar" holes
tar -S --format=posix -cf "$out/holes-pax.tar" holes
# Nine gigabytes of nothing, which fit in a few bytes.
truncate -s 9G bomb; tar -S --format=posix -czf "$out/bomb.tar.gz" bomb; rm bomb
long=$(printf 'long%.0s' $(seq 45)); mkdir -p "deep/$long"; printf x > "deep/$long/$long.txt"
tar --format=gnu -czf "$out/long-gnu.tar.gz" deep
tar --format=posix -czf "$out/long-pax.tar.gz" deep

xorriso -as mkisofs -quiet -no-pad -R -o "$out/ridge.iso" tree 2>/dev/null
genisoimage -quiet -no-pad -J -o "$out/joliet.iso" tree 2>/dev/null
genisoimage -quiet -no-pad -o "$out/plain.iso" tree 2>/dev/null

# What has to come out of the archives that do not hold the tree.
mkdir -p want-holes want-long want-lines want-twice want-stream want-bcj2/tree
cp -p holes want-holes/holes
cp -R deep want-long/deep
cp tree/docs/lines.txt want-lines/lines.txt
cat tree/docs/a.txt tree/docs/a.txt > want-twice/twice
cp pipe.txt want-stream/-
cp "$(readlink -f /bin/true)" want-bcj2/true
cp -R tree/docs want-bcj2/tree/docs
cp -R tree want-disc && rm want-disc/link
mkdir -p want-capitals && (cd want-disc && tar -c .) | tar -x -C want-capitals --transform 's/.*/\U&/'

failed=0
log=$PWD/rar.log
pack() {
  local program=$1
  shift
  if ! "$program" a -r -ol "$@" > "$log" 2>&1; then
    echo "$program $*"
    cat "$log"
    failed=1
  fi
}
if ! command -v rar > /dev/null; then
  echo "without rar, which only exists for x86-64" >&2
  exit 0
fi
pack rar "$out/rar5.rar" tree
pack rar -s -htb "$out/rar5-solid.rar" tree
pack rar -oh "$out/rar5-links.rar" tree
pack rar -psecret "$out/rar5-password.rar" tree
pack rar -hpsecret "$out/rar5-names.rar" tree
pack rar -m0 -v16k "$out/volumes.rar" tree
pack rar6 -ma4 "$out/rar4.rar" tree
pack rar6 -ma4 -m5 -mct+ "$out/rar4-text.rar" tree
pack rar6 -ma4 -s "$out/rar4-solid.rar" tree
pack rar6 -ma4 -psecret "$out/rar4-password.rar" tree
pack rar6 -ma4 -m0 -v16k -vn "$out/oldvolumes.rar" tree
# Text that fills the memory of its model again and again.
mkdir -p want-text/text
awk 'BEGIN { for (i = 0; i < 400000; i++) { a = (a * 1103515245 + 12345) % 2147483648; printf "%s%s", substr("abcdefghijklmnopqrstuvwxyz", a % 23 + 1, a % 5 + 2), (i % 11 ? " " : ".\n") } }' > want-text/text/words.txt
awk 'BEGIN { for (i = 0; i < 60000; i++) print "number", i * 7919 % 100003, "of", i }' > want-text/text/numbers.txt
cd want-text
pack rar6 -ma4 -s -m5 -mc16:1t+ "$out/text-full.rar" text
pack rar6 -ma4 -s -m5 -mc63:2t+ "$out/text-long.rar" text
cd ..
# Programs, for which RAR turns the targets of calls into other numbers.
mkdir -p want-program/program
cp "$(command -v bash)" "$(command -v tar)" want-program/program
cd want-program
pack rar "$out/program-5.rar" program
pack rar6 -ma4 -m5 "$out/program-4.rar" program
cd ..
exit "$failed"
