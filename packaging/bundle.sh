#!/usr/bin/env bash
set -euo pipefail

# Builds the packages with the application for the system it runs on, into dist.
# usage: packaging/bundle.sh <version>
version=$1
cd "$(dirname "$0")/.."
root=$PWD
told=$(sed -n 's/^version = "\(.*\)"/\1/p' app/Cargo.toml | head -n 1)
if [ "$told" != "$version" ]; then
  echo "app/Cargo.toml has version $told instead of $version" >&2
  exit 1
fi
mkdir -p dist
rm -rf target/bundle
mkdir -p target/bundle
(cd window && npm ci --ignore-scripts --no-audit --no-fund && npx --no -- vite build)
{
  .github/shipped.sh
  (cd app && ../.github/shipped.sh)
} | LC_ALL=C sort -u > target/bundle/shipped
.github/notices.sh target/bundle/NOTICES < target/bundle/shipped
rm target/bundle/shipped
cat window/dist/licenses.md >> target/bundle/NOTICES

build() {
  rustup target add "$1"
  cargo build --release --locked --package twinecut --target "$1"
  (cd app && cargo build --release --locked --target "$1")
}

case "$(uname -s)" in
  Darwin)
    export MACOSX_DEPLOYMENT_TARGET=11.0
    build aarch64-apple-darwin
    build x86_64-apple-darwin
    mkdir target/bundle/image
    contents=target/bundle/image/twinecut.app/Contents
    mkdir -p "$contents/MacOS" "$contents/Resources"
    lipo -create -output "$contents/MacOS/twinecut" target/{aarch64,x86_64}-apple-darwin/release/twinecut
    lipo -create -output "$contents/MacOS/twinecut-window" app/target/{aarch64,x86_64}-apple-darwin/release/twinecut-window
    cp packaging/Info.plist "$contents/Info.plist"
    cp app/icons/icon.icns LICENSE target/bundle/NOTICES "$contents/Resources/"
    plutil -replace CFBundleShortVersionString -string "$version" "$contents/Info.plist"
    plutil -replace CFBundleVersion -string "$version" "$contents/Info.plist"
    plutil -lint "$contents/Info.plist"
    codesign --force --options runtime --sign - "$contents/MacOS/twinecut"
    codesign --force --options runtime --sign - target/bundle/image/twinecut.app
    codesign --verify --strict --deep target/bundle/image/twinecut.app
    ln -s /Applications target/bundle/image/Applications
    hdiutil create -quiet -ov -volname twinecut -srcfolder target/bundle/image -format ULFO "dist/twinecut-v$version-macos-universal.dmg"
    # Otherwise the system finds it here and offers it for archives.
    rm -r target/bundle/image
    ;;
  Linux)
    image=rust:1.100.1-slim-bookworm@sha256:47145dcd375f5f2a29b245a79009b5a341c6001cf42e9bff5f5e5ab9f4abf16a
    docker run --rm --cpus "${CPUS:-4}" --volume "$root:/source:ro" --volume "$root/dist:/dist" \
      --env "OWNER=$(id -u):$(id -g)" "$image" /source/packaging/linux.sh "$version"
    ;;
  *)
    export RUSTFLAGS="-C target-feature=+crt-static"
    for target in x86_64-pc-windows-msvc aarch64-pc-windows-msvc; do
      build "$target"
      name=twinecut-app-v$version-windows-${target%%-*}
      mkdir "target/bundle/$name"
      cp "target/$target/release/twinecut.exe" "app/target/$target/release/twinecut-window.exe" README.md LICENSE target/bundle/NOTICES "target/bundle/$name/"
      (cd target/bundle && 7z a "$root/dist/$name.zip" "$name" > /dev/null)
    done
    ;;
esac
