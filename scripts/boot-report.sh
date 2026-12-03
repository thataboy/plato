#! /bin/sh

# Once per boot, what the kernel kept from before it. A saved kernel log (pstore, last_kmsg) may
# hold the previous boot's log even after a clean restart: its crash markers tell. New logs are
# copied to crash/<date>/ in the current directory, their last lines printed.

MARKER=/tmp/plato-boot-reported
[ -e "$MARKER" ] && exit 0
touch "$MARKER"

echo "boot: $(date "+%Y-%m-%d %H:%M:%S") uptime $(cut -d " " -f 1 /proc/uptime) s"
echo "boot: cmdline: $(cat /proc/cmdline)"
# Lines from the kernel's start may have left the buffer by the time Plato is launched.
lines=$(dmesg | grep -i -E "boot.?reason|reboot|wdt|watchdog|pstore|ramoops" | head -n 10)
if [ "$lines" ]; then
	echo "$lines" | sed "s/^/boot: dmesg: /"
else
	echo "boot: dmesg: no reset-related line left"
fi

PSTORE=/sys/fs/pstore
if [ -d "$PSTORE" ] && [ -z "$(ls -A "$PSTORE")" ] && grep -q pstore /proc/filesystems; then
	mount -t pstore pstore "$PSTORE" 2>/dev/null
fi

DEST=crash/$(date +%Y%m%d-%H%M%S)
# Checksums of the logs already copied: a pstore entry stays until erased.
SEEN=crash/seen
found=
for log in "$PSTORE"/* /proc/last_kmsg; do
	[ -f "$log" ] || continue
	mkdir -p "$DEST"
	copy="$DEST/$(basename "$log")"
	# Files in /proc report a size of 0: copy, then check.
	if ! cat "$log" > "$copy" 2>/dev/null || [ ! -s "$copy" ]; then
		rm -f "$copy"
		continue
	fi
	found=1
	sum=$(cksum < "$copy")
	if grep -qxF "$sum" "$SEEN" 2>/dev/null; then
		echo "boot: saved kernel log $log: already copied at a previous boot"
		rm -f "$copy"
		continue
	fi
	echo "$sum" >> "$SEEN"
	echo "boot: saved kernel log $log -> $copy"
	markers=$(grep -E "Kernel panic|Oops|BUG:|Unable to handle|watchdog|WDT|hung_task|blocked for more than" "$copy" | head -n 10)
	if [ "$markers" ]; then
		echo "$markers" | sed "s/^/boot:   crash marker: /"
	else
		echo "boot:   no crash marker (panic, oops, watchdog) in it"
	fi
	echo "boot:   last lines:"
	tail -n 30 "$copy" | sed "s/^/boot:   /"
done
rmdir "$DEST" 2>/dev/null
[ "$found" ] || echo "boot: no saved kernel log (pstore, last_kmsg)"
