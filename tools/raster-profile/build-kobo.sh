#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
mkdir -p target/raster-profile

cargo build --release --offline --target arm-unknown-linux-gnueabihf \
    -p plato --bin plato --features prefetch-profiling
cp target/arm-unknown-linux-gnueabihf/release/plato target/raster-profile/cached

cargo build --release --offline --target arm-unknown-linux-gnueabihf \
    -p plato --bin plato --features prefetch-profiling,uncached-glyphs
cp target/arm-unknown-linux-gnueabihf/release/plato target/raster-profile/uncached
