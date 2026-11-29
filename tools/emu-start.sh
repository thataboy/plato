#!/bin/sh
# Start the emulator headless, as a Kobo Libra H2O (1264×1680), driven through tools/emu.
# Usage: tools/emu-start.sh [LIBRARY_DIR]   (writes Settings.toml if missing; log in target/emu.log)
set -e
cd "$(dirname "$0")/.."
export PLATO_CONTROL_SOCKET="${PLATO_CONTROL_SOCKET:-$PWD/target/emu.sock}"
if [ ! -e Settings.toml ]; then
	printf 'selected-library = 0\n[[libraries]]\nname = "Emulator"\npath = "%s"\nmode = "database"\n' \
		"$(realpath "${1:-.}")" > Settings.toml
fi
cargo build -q -p emulator
rm -f "$PLATO_CONTROL_SOCKET" # a stale one would end the wait below at once
PRODUCT="${PRODUCT:-storm}" MODEL_NUMBER="${MODEL_NUMBER:-384}" SDL_VIDEODRIVER="${SDL_VIDEODRIVER:-offscreen}" \
	nohup target/debug/plato-emulator > target/emu.log 2>&1 &
echo $! > target/emu.pid
while [ ! -S "$PLATO_CONTROL_SOCKET" ]; do sleep 0.2; done
echo "emulator pid $(cat target/emu.pid), socket $PLATO_CONTROL_SOCKET"
