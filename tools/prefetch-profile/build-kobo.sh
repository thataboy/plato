#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
mkdir -p target/prefetch-profile

cargo build --release --target=arm-unknown-linux-gnueabihf -p plato --bin plato \
    --features prefetch-profiling
cp target/arm-unknown-linux-gnueabihf/release/plato target/prefetch-profile/deferred

cargo build --release --target=arm-unknown-linux-gnueabihf -p plato --bin plato \
    --features legacy-prefetch
cp target/arm-unknown-linux-gnueabihf/release/plato target/prefetch-profile/legacy
