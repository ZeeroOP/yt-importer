#!/bin/sh
# Turns a bare Linux container into something like a desktop, for tests.
set -e
if command -v apt-get > /dev/null; then
  apt-get update -q
  DEBIAN_FRONTEND=noninteractive apt-get install -yq --no-install-recommends \
    ca-certificates xz-utils xvfb xauth dbus imagemagick procps fuse3 libgtk-3-0 libegl1 libgl1 libgles2 libgbm1 fonts-dejavu-core xdg-utils
elif command -v dnf > /dev/null; then
  dnf install -yq xorg-x11-server-Xvfb xorg-x11-xauth dbus-daemon ImageMagick procps-ng fuse3 gtk3 mesa-libEGL mesa-libGL mesa-libgbm dejavu-sans-fonts xdg-utils tar xz
else
  pacman -Syu --noconfirm --needed xorg-server-xvfb xorg-xauth dbus imagemagick procps-ng fuse3 gtk3 mesa ttf-dejavu xdg-utils
fi
