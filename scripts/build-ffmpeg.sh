#!/usr/bin/env bash
# Builds a small FFmpeg for Mac (one file for Apple and Intel chips) or Linux.
# yt-dlp only joins video and audio with it, so there are no encoders in it,
# and no GPL parts.
#   build-ffmpeg.sh <output folder>
set -euo pipefail

VERSION=8.1.4
# Checked against the signature of the FFmpeg release key
# (FCF9 86EA 15E6 E293 A564 4F10 B432 2F04 D676 58D8) when it was pinned.
SHA256=8155bdaf6640bfcec206d543a152832d1737a225eb64edf7d9e4f912f0f04bac

mkdir -p "$1"
out="$(cd "$1" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cd "$work"

curl -fsSL --retry 4 -o ffmpeg.tar.xz "https://ffmpeg.org/releases/ffmpeg-$VERSION.tar.xz"
if [ "$(uname)" = Darwin ]; then sums="shasum -a 256"; else sums=sha256sum; fi
echo "$SHA256  ffmpeg.tar.xz" | $sums -c -
tar -xf ffmpeg.tar.xz

# build <folder> <extra configure options>
build() {
  mkdir "$1"
  (
    cd "$1"
    shift
    "../ffmpeg-$VERSION/configure" "$@" \
      --disable-autodetect --disable-x86asm --disable-doc --disable-debug \
      --disable-ffplay --disable-network --disable-avdevice --disable-encoders \
      --disable-decoders --enable-decoder=h264,hevc,vp8,vp9,av1,aac,opus,vorbis,mp3 \
      --disable-muxers --enable-muxer=mp4,mov,ipod,matroska,webm,adts,null \
      --disable-filters > configure.log || { tail -40 configure.log ffbuild/config.log; exit 1; }
    make -j"$(getconf _NPROCESSORS_ONLN)" ffmpeg ffprobe > make.log 2>&1 || { tail -40 make.log; exit 1; }
  )
}

if [ "$(uname)" = Darwin ]; then
  for arch in arm64 x86_64; do
    build "$arch" --enable-cross-compile --target-os=darwin --arch="$arch" --cc="clang -arch $arch -mmacosx-version-min=13.0"
  done
  for program in ffmpeg ffprobe; do
    lipo -create "arm64/$program" "x86_64/$program" -output "$out/$program"
    strip "$out/$program"
    codesign --force --sign - "$out/$program"
  done
else
  build linux
  for program in ffmpeg ffprobe; do
    strip -o "$out/$program" "linux/$program"
  done
fi
cp "ffmpeg-$VERSION/COPYING.LGPLv2.1" "$out/LICENSE.txt"
ls -l "$out"
