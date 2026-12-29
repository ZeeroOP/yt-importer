#!/usr/bin/env bash
# Builds a small FFmpeg for Apple and Intel chips. There is no trusted ready
# build for Macs. yt-dlp only joins video and audio with it, so there are no
# encoders in it, and no GPL parts.
#   build-ffmpeg-mac.sh <output folder>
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
echo "$SHA256  ffmpeg.tar.xz" | shasum -a 256 -c -
tar -xf ffmpeg.tar.xz

for arch in arm64 x86_64; do
  mkdir "$arch"
  (
    cd "$arch"
    "../ffmpeg-$VERSION/configure" \
      --enable-cross-compile --target-os=darwin --arch="$arch" \
      --cc="clang -arch $arch -mmacosx-version-min=13.0" \
      --disable-autodetect --disable-x86asm --disable-doc --disable-debug \
      --disable-ffplay --disable-network --disable-avdevice --disable-encoders \
      --disable-decoders --enable-decoder=h264,hevc,vp8,vp9,av1,aac,opus,vorbis,mp3 \
      --disable-muxers --enable-muxer=mp4,mov,ipod,matroska,webm,adts,null \
      --disable-filters > configure.log || { tail -40 configure.log ffbuild/config.log; exit 1; }
    make -j"$(sysctl -n hw.ncpu)" ffmpeg ffprobe > make.log 2>&1 || { tail -40 make.log; exit 1; }
  )
done

for program in ffmpeg ffprobe; do
  lipo -create "arm64/$program" "x86_64/$program" -output "$out/$program"
  strip "$out/$program"
  codesign --force --sign - "$out/$program"
done
cp "ffmpeg-$VERSION/COPYING.LGPLv2.1" "$out/LICENSE.txt"
ls -l "$out"
