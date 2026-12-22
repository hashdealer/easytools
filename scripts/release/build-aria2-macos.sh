#!/bin/sh
# Build aria2c for macOS from the official source tarball, linked only against libraries
# that ship with macOS (AppleTLS, libxml2, zlib), so it runs on any Mac >= 12 without
# Homebrew. No prebuilt macOS aria2c exists upstream.
#   build-aria2-macos.sh <aria2-x.y.z.tar.xz> <arm64|x86_64> <output file>
set -eu
src=$1 arch=$2 out=$3
case "$arch" in arm64 | x86_64) ;; *) echo "arch must be arm64 or x86_64" >&2; exit 2 ;; esac
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
tar -xJf "$src" -C "$work"
cd "$work"/aria2-*
sdk=${SDKROOT:-$(xcrun --show-sdk-path)}
host=$([ "$arch" = arm64 ] && echo aarch64-apple-darwin || echo x86_64-apple-darwin)
# A clean environment keeps Homebrew/MacPorts libraries out of the link.
env -i PATH=/usr/bin:/bin:/usr/sbin:/sbin HOME="$HOME" SDKROOT="$sdk" MACOSX_DEPLOYMENT_TARGET=12.0 \
	CC="clang -arch $arch" CXX="clang++ -arch $arch" \
	LIBXML2_CFLAGS="-I$sdk/usr/include/libxml2" LIBXML2_LIBS="-lxml2" ZLIB_CFLAGS="" ZLIB_LIBS="-lz" \
	./configure --quiet --host="$host" --with-appletls --with-libxml2 --with-libz \
	--without-gnutls --without-openssl --without-libssh2 --without-libcares --without-libgmp \
	--without-libnettle --without-libgcrypt --without-sqlite3 --without-libexpat \
	--disable-nls --disable-dependency-tracking
if ! env -i PATH=/usr/bin:/bin:/usr/sbin:/sbin HOME="$HOME" SDKROOT="$sdk" MACOSX_DEPLOYMENT_TARGET=12.0 \
	make -s -j"$(sysctl -n hw.ncpu)" >build.log 2>&1; then
	tail -50 build.log >&2
	exit 1
fi
strip src/aria2c
# Refuse anything outside the OS: /usr/lib and /System only.
if otool -L src/aria2c | tail -n +2 | grep -vqE '^\s+(/usr/lib/|/System/Library/)'; then
	otool -L src/aria2c >&2
	echo "aria2c links against non-system libraries" >&2
	exit 1
fi
lipo -archs src/aria2c | grep -qx "$arch" || { echo "wrong architecture: $(lipo -archs src/aria2c)" >&2; exit 1; }
cp src/aria2c "$out"
