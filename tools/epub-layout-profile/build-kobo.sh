#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
mkdir -p target/epub-layout-profile

cargo build --release --target=arm-unknown-linux-gnueabihf -p plato \
    --bin plato --features layout-profiling
cp target/arm-unknown-linux-gnueabihf/release/plato \
    target/epub-layout-profile/plato-cached

cargo build --release --target=arm-unknown-linux-gnueabihf -p plato \
    --bin plato --features layout-profiling,uncached-shaping
cp target/arm-unknown-linux-gnueabihf/release/plato \
    target/epub-layout-profile/plato-uncached
