#! /bin/sh

# De-activate the touch screen.
echo 1 > /sys/power/state-extended

# Prevent the following error on the last line:
# *write error: Operation not permitted*.
sleep 2

# Synchronize the file system.
sync

# Suspend to RAM.
if ! echo mem > /sys/power/state; then
	echo "suspend.sh: the kernel refused to suspend"
	# The driver that refused shows in the kernel log (on MediaTek, often hwtcon). Once per
	# boot: refusals can repeat every 17 s all night.
	if [ ! -e /tmp/plato-suspend-refusal-logged ]; then
		touch /tmp/plato-suspend-refusal-logged
		dmesg | tail -n 20
	fi
fi
