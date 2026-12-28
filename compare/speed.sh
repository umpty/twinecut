#!/usr/bin/env bash
set -euo pipefail

# Measures the budgets of docs/brief.md against the programs that people use, in a container. Every
# number is the best of five.
# usage: compare/speed.sh <twinecut for Linux>
if [ ! -f /.dockerenv ]; then
  image=debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c
  here=$(cd "$(dirname "$0")" && pwd)
  exec docker run --rm --cpus 4 --memory 4g --volume "$here:/compare:ro" \
    --volume "$(cd "$(dirname "$1")" && pwd)/$(basename "$1"):/usr/local/bin/twinecut:ro" "$image" /compare/speed.sh twinecut
fi
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends zip unzip 7zip unar zstd xz-utils gcc libc6-dev > /dev/null 2>&1
work=$(mktemp -d)
cd "$work"
status=0

mkdir source
cp -R /usr/include /usr/lib/gcc /usr/share/perl /usr/lib/x86_64-linux-gnu source/ 2> /dev/null || cp -R /usr/include /usr/share source/
find source -xtype l -delete
size=$(du -sm source | cut -f 1)
echo "input: $size MB in $(find source -type f | wc -l) files, $(nproc) processors"
mkdir one
echo hello > one/a.txt
zip -qr one.zip one
zip -qr source.zip source
tar -czf source.tar.gz source
tar -c source | zstd -q > source.tar.zst
tar -c source | xz -T0 > source.tar.xz
7zz a -bso0 -bsp0 source.7z source

# Milliseconds of the fastest run. The result is thrown away outside of the measurement.
best() {
  local least=999999 start took
  for _ in 1 2 3 4 5; do
    rm -rf out made.*
    mkdir out
    start=$(date +%s%N)
    "$@" > /dev/null 2>&1
    took=$((($(date +%s%N) - start) / 1000000))
    if [ "$took" -lt "$least" ]; then least=$took; fi
  done
  echo "$least"
}

# Name, ours, theirs, and how many percent of theirs ours may take.
row() {
  local percent=$(($2 * 100 / ($3 > 0 ? $3 : 1))) verdict=
  if [ "$4" != - ] && [ "$percent" -gt "$4" ]; then
    verdict="over the budget of $4%"
    status=1
  fi
  printf '%-34s %7s ms %7s ms %5s%% %s\n' "$1" "$2" "$3" "$percent" "$verdict"
}

printf '%-34s %10s %10s\n' '' twinecut other
ours=$(best twinecut unpack --quiet --to out one.zip)
row 'one small file, unzip' "$ours" "$(best unzip -q one.zip -d out)" -
if [ "$ours" -gt 60 ]; then
  echo "over the budget of 60 ms"
  status=1
fi
row 'zip, unzip' "$(best twinecut unpack --quiet --to out source.zip)" "$(best unzip -q source.zip -d out)" 100
row 'zip, unar' "$(best twinecut unpack --quiet --to out source.zip)" "$(best unar -q -o out source.zip)" -
row 'tar.gz, tar' "$(best twinecut unpack --quiet --to out source.tar.gz)" "$(best tar -xzf source.tar.gz -C out)" 150
row 'tar.zst, tar' "$(best twinecut unpack --quiet --to out source.tar.zst)" "$(best tar --zstd -xf source.tar.zst -C out)" -
row 'tar.xz, tar' "$(best twinecut unpack --quiet --to out source.tar.xz)" "$(best tar -xJf source.tar.xz -C out)" -
row '7z, 7z' "$(best twinecut unpack --quiet --to out source.7z)" "$(best 7zz x -bso0 -bsp0 -o./out source.7z)" -
row 'making a zip, zip' "$(best twinecut pack --quiet -o made.zip source)" "$(best zip -qr made.zip source)" -
row 'making a 7z, 7z' "$(best twinecut pack --quiet -o made.7z source)" "$(best 7zz a -bso0 -bsp0 made.7z source)" -

twinecut pack --quiet -o ours.zip source
twinecut pack --quiet -o ours.7z source
echo "size in KB: zip $(($(stat -c %s ours.zip) / 1024)), with zip $(($(stat -c %s source.zip) / 1024)), 7z $(($(stat -c %s ours.7z) / 1024)), with 7z $(($(stat -c %s source.7z) / 1024))"

cat > most.c <<'C'
#include <stdio.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <unistd.h>
int main(int count, char **words) {
  if (fork() == 0) return execvp(words[1], words + 1);
  int state;
  wait(&state);
  struct rusage used;
  getrusage(RUSAGE_CHILDREN, &used);
  printf("%ld", used.ru_maxrss);
  return 0;
}
C
gcc -O1 most.c -o most
rm -rf out
mkdir out
most=$(./most twinecut unpack --quiet --to out source.tar.gz)
echo "most memory, tar.gz: $most KB in the larger of the two processes"
if [ "$((most * 2))" -gt 30000 ]; then
  echo "over the budget of 30 MB"
  status=1
fi
bytes=$(stat -c %s "$(command -v twinecut)")
echo "size of the command: $((bytes / 1024)) KB"
if [ "$bytes" -gt 6291456 ]; then
  echo "over the budget of 6 MB"
  status=1
fi
exit "$status"
