#! /bin/sh
# Prepares a Linux host for `cargo test` and `./run-emulator.sh`:
# builds MuPDF 1.27.0 (the version Plato pins) as static libs in
# thirdparty/mupdf/build/host and links them where crates/core/build.rs
# already looks (target/mupdf_wrapper/Linux). Everything stays in
# gitignored paths. Needs the Arch packages listed at the end.
set -e
cd "$(dirname "$0")/.."

[ -e thirdparty/mupdf/include ] || (cd thirdparty && ./download.sh mupdf)

OUT=build/host
if ! [ -e "thirdparty/mupdf/$OUT/libmupdf.a" ]; then
	# System libs for everything Arch ships; lcms2mt, mujs, extract and brotli
	# are bundled into libmupdf-third.a (build.rs doesn't link -lbrotli*).
	make -C thirdparty/mupdf -j"$(nproc)" build=release OUT=$OUT \
		USE_SYSTEM_LIBS=yes USE_SYSTEM_BROTLI=no USE_TESSERACT=no USE_ZXINGCPP=no \
		HAVE_X11=no HAVE_GLUT=no HAVE_WAYLAND=no XCFLAGS=-fPIC libs
fi

(cd mupdf_wrapper && ./build.sh)
for lib in libmupdf.a libmupdf-third.a; do
	ln -sf "../../../thirdparty/mupdf/$OUT/$lib" "target/mupdf_wrapper/Linux/$lib"
done

# Arch packages: sdl2-compat djvulibre freetype2 harfbuzz gumbo-parser jbig2dec
#                openjpeg2 libjpeg-turbo libpng zlib bzip2
