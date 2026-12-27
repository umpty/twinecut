#!/usr/bin/env bash
set -euo pipefail

# Compares twinecut with the programs that made the archives, in a container.
# usage: compare/run.sh <twinecut for Linux> [folder for the archives]
image=debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c
here=$(cd "$(dirname "$0")" && pwd)
container=$(docker create --cpus 3 --memory 2g --tmpfs /small:size=1m "$image" sleep 3600)
trap 'docker rm --force "$container" > /dev/null' EXIT
docker start "$container" > /dev/null
docker cp --quiet "$here" "$container:/compare"
docker cp --quiet "$1" "$container:/usr/local/bin/twinecut"
docker exec "$container" bash -c '
  set -euo pipefail
  sed -i "s/Components: main/Components: main contrib non-free/" /etc/apt/sources.list.d/debian.sources
  apt-get update -qq
  packages="zip 7zip xz-utils bzip2 zstd lzip lz4 ncompress xorriso genisoimage"
  if [ "$(dpkg --print-architecture)" = amd64 ]; then packages="$packages rar"; fi
  DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends $packages > /tmp/apt.log 2>&1 || { cat /tmp/apt.log; exit 1; }
  /compare/make.sh /archives /work
'
if [ $# -gt 1 ]; then
  docker cp --quiet "$container:/archives/." "$2"
fi
docker exec "$container" /compare/check.sh twinecut /archives /work
