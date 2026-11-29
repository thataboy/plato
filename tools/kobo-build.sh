#! /bin/sh
# Cross-builds reader-kobo for the Kobo and assembles dist/.
# Needs a koxtoolchain (kobov4: GCC 14, glibc 2.19 sysroot), the Rust target
# arm-unknown-linux-gnueabihf and patchelf. Override with env vars:
#   KOBO_TC_BIN   directory holding arm-linux-gnueabihf-* (default: $SCRATCH/tcbin if present)
#   PATCHELF_BIN  directory holding patchelf             (default: $SCRATCH/pbin if present)
set -e
cd "$(dirname "$0")/.."

SCRATCH=${KOBO_SCRATCH:-/tmp/claude-1000/-home-gaugendre-Projects-github-com/e037cf49-912f-4860-81f6-cbb8ef163c13/scratchpad}
: "${KOBO_TC_BIN:=$SCRATCH/tcbin}"
: "${PATCHELF_BIN:=$SCRATCH/pbin}"
for d in "$KOBO_TC_BIN" "$PATCHELF_BIN"; do
	[ -d "$d" ] && PATH="$d:$PATH"
done
export PATH

command -v arm-linux-gnueabihf-gcc >/dev/null || { echo "arm-linux-gnueabihf-gcc not found: set KOBO_TC_BIN" >&2; exit 1; }
command -v patchelf >/dev/null || { echo "patchelf not found: set PATCHELF_BIN" >&2; exit 1; }

./build.sh
./dist.sh
echo "dist ready: $(pwd)/dist"
