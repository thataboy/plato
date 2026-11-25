#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
mkdir -p target/epub-layout-profile

cargo build --release --target=arm-unknown-linux-gnueabihf -p plato-core \
    --example epub-layout-profile --features layout-profiling
cp target/arm-unknown-linux-gnueabihf/release/examples/epub-layout-profile \
    target/epub-layout-profile/cached

cargo build --release --target=arm-unknown-linux-gnueabihf -p plato-core \
    --example epub-layout-profile --features layout-profiling,uncached-shaping
cp target/arm-unknown-linux-gnueabihf/release/examples/epub-layout-profile \
    target/epub-layout-profile/uncached
