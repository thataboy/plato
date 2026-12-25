#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
set -eu
umask 077
LOCK=/var/tmp/plato-voyage-reader.lock
USB_PENDING=/var/tmp/plato-voyage-usb-pending

# Execute from internal storage so no launcher descriptor pins /mnt/us.
if [ "$0" != "$LOCK/launcher" ] && [ "${3:-}" != wait-usb ]; then
    HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
    mode=${1:-stock}
    case "$mode" in stock|direct-usb) ;; *) exit 2 ;; esac
    if ! mkdir "$LOCK" 2>/dev/null; then
        # A previous USB worker may have been killed by KUAL. An active
        # session always has a live owner. Leave recent locks alone while
        # the owner file is being written.
        owner=$(cat "$LOCK/owner" 2>/dev/null || :)
        case "$owner" in
            ''|*[!0-9]*)
                stale=$(find "$LOCK" -maxdepth 0 -mmin +1 -print 2>/dev/null || :)
                [ -n "$stale" ] || exit 1
                ;;
            *) if kill -0 "$owner" 2>/dev/null; then exit 1; fi ;;
        esac
        rm -f "$LOCK/launcher" "$LOCK/owner"
        rmdir "$LOCK" 2>/dev/null || exit 1
        mkdir "$LOCK" || exit 1
    fi
    echo "$$" > "$LOCK/owner"
    rm -f "$USB_PENDING"
    if ! cp "$HERE/start.sh" "$LOCK/launcher"; then
        rm -f "$LOCK/launcher" "$LOCK/owner"
        rmdir "$LOCK"
        exit 1
    fi
    cd /
    exec /bin/sh "$LOCK/launcher" "$HERE" "$mode"
fi

HERE=$1
# Preserve the selected launcher mode across a GUI-assisted transfer.
LAUNCH_MODE=$2
DIRECT_OFFLINE=0
case "$LAUNCH_MODE" in
    direct-usb) NO_FRAMEWORK=1; export PLATO_VOYAGE_POWER=plato-sleep ;;
    stock) NO_FRAMEWORK=0; export PLATO_VOYAGE_POWER=stock ;;
    *) exit 2 ;;
esac
export PLATO_VOYAGE_SESSION=1
export PLATO_VOYAGE_USB_REQUEST="$LOCK/connect-usb"

mounted() {
    awk -v path="$1" '$2 == path { found = 1 } END { exit !found }' /proc/mounts
}

storage_ready() {
    mounted /mnt/us && { [ "$BASE_MOUNT" = 0 ] || mounted /mnt/base-us; }
}

# Some firmware keeps the public mount visible while removing the backing
# mount. A populated mass-storage LUN also means stock still owns the volume.
storage_exported() {
    # Lab126 names the child gadget-lun0. The platform device can be
    # nested under a bus, so look through its driver symlink first.
    lun_state=unknown
    lun_path=
    lun_online=unknown
    for lun in /sys/bus/platform/drivers/fsl-usb2-udc/*/gadget/*lun*/file \
               /sys/devices/platform/*/gadget/*lun*/file \
               /sys/class/android_usb/android0/f_mass_storage/lun*/file; do
        [ -r "$lun" ] || continue
        # An empty read is significant only if the read itself succeeded.
        backing=$(cat "$lun" 2>/dev/null) || continue
        if [ -z "$lun_path" ] || [ -n "$backing" ]; then
            lun_path=$lun
            lun_online=$(cat "${lun%/*}/online" 2>/dev/null) || lun_online=unknown
        fi
        if [ -n "$backing" ]; then
            lun_state=attached
            return 0
        fi
        lun_state=empty
    done
    return 1
}

release_lock() {
    rm -f "$LOCK/launcher" "$LOCK/owner"
    rmdir "$LOCK"
}

active_pid() {
    pid=$(pidof "$1") || return 1
    case "$pid" in ''|*[!0-9]*) return 1 ;; esac
    state=$(awk '/^State:/ { print $2 }' "/proc/$pid/status") || return 1
    case "$state" in R|S|D) printf '%s\n' "$pid" ;; *) return 1 ;; esac
}

run_for() {
    seconds=$1
    shift
    "$@" &
    CHILD=$!
    (
        # A watchdog sleep can briefly outlive its shell. It must never
        # keep a directory or the diagnostics log on the USB volume open.
        cd /
        sleep "$seconds" </dev/null >/dev/null 2>&1
        if kill -KILL "$CHILD" 2>/dev/null; then
            printf 'Watchdog stopped %s after %s seconds.\n' "$1" "$seconds"
        fi
    ) &
    WATCH=$!
    status=0
    wait "$CHILD" || status=$?
    CHILD=
    kill -KILL "$WATCH" 2>/dev/null || :
    wait "$WATCH" 2>/dev/null || :
    WATCH=
    return "$status"
}

read_vbus() {
    vbus=unknown
    for path in /sys/bus/platform/drivers/max77696-uic/*/vbvolt \
                /sys/bus/platform/devices/max77696-uic/vbvolt \
                /sys/class/power_supply/max77696-uic/device/vbvolt; do
        [ -r "$path" ] || continue
        if read -r voltage < "$path"; then
            case "$voltage" in 0|1) vbus=$voltage; return 0 ;; esac
        fi
    done
    return 0
}

request_reentry() {
    # Ask stock to re-enter USB storage after a host eject. All
    # reader files and report descriptors are already closed.
    read_vbus
    if [ "$vbus" = 0 ]; then usb_request=; fi
    if [ "$usb_request" = reenter ]; then
        run_for 4 lipc-send-event com.lab126.hal usbPlugIn &&
            run_for 4 lipc-send-event com.lab126.hal usbConfigured || return 1
    fi
}

ready_after_usb() {
    storage_ready && ! storage_exported || return 1
    [ "$(run_for 3 lipc-get-prop com.lab126.powerd state)" = active ] || return 1
    if [ "$NO_FRAMEWORK" = 1 ]; then
        # The GUI was restarted for USB. Don't tear it down mid-startup.
        active_pid awesome >/dev/null && active_pid volumd >/dev/null &&
            run_for 4 initctl status framework | grep -q 'start/running' &&
            [ "$(run_for 3 lipc-get-prop com.lab126.powerd preventScreenSaver)" = 0 ] || return 1
    fi
}

if [ "${3:-}" = wait-usb ]; then
    BASE_MOUNT=$4
    wait_dir=${0%/*}
    trap 'rm -f "$wait_dir/launcher"; rmdir "$wait_dir"' EXIT
    trap 'exit 1' INT TERM
    still_pending() {
        [ "$(cat "$USB_PENDING" 2>/dev/null)" = "$wait_dir" ]
    }
    # Require evidence of export before accepting a subsequent mount. This
    # prevents restarting during the interval before stock unmounts storage.
    attempts=0
    while storage_ready && ! storage_exported; do
        still_pending && [ "$attempts" -lt 30 ] || exit 0
        attempts=$((attempts + 1))
        sleep 1
    done
    while ! storage_ready || storage_exported; do
        still_pending || exit 0
        sleep 1
    done
    # Let stock finish restoring the UI and wait for the active power state.
    sleep 2
    attempts=0
    until ready_after_usb; do
        still_pending && [ "$attempts" -lt 30 ] || exit 0
        attempts=$((attempts + 1))
        sleep 1
    done
    still_pending || exit 0
    mkdir "$LOCK" 2>/dev/null || exit 0
    # The same lock arbitrates manual and automatic launches. Recheck the
    # marker in case a manual session started and finished during the wait.
    if ! still_pending || ! storage_ready || storage_exported; then
        rmdir "$LOCK"
        exit 0
    fi
    echo "$$" > "$LOCK/owner"
    if ! mv "$wait_dir/launcher" "$LOCK/launcher"; then
        release_lock
        exit 1
    fi
    rm -f "$USB_PENDING"
    rmdir "$wait_dir"
    trap - EXIT INT TERM
    export PLATO_USB_RESULT=done
    exec /bin/sh "$LOCK/launcher" "$HERE" "$LAUNCH_MODE"
fi

trap 'release_lock' EXIT
cd "$HERE/.."
OUT=${PLATO_DIAG_OUT:-/mnt/us/plato-diagnostics}
mkdir -p "$OUT"
BASE_MOUNT=0
if mounted /mnt/base-us; then BASE_MOUNT=1; fi
REPORT="$OUT/reader-$(date -u '+%Y%m%dT%H%M%SZ')-$$.txt"
PART="$REPORT.partial"
if [ "$NO_FRAMEWORK" = 1 ]; then
    # Only the reader may keep the external log open. The supervisor,
    # recovery guard and KAF helper survive the USB unmount.
    cd /
    exec </dev/null >> "$LOCK/session.log" 2>&1
else
    exec > "$PART" 2>&1
fi

flush_supervisor() {
    cat "$LOCK/session.log" >> "$REPORT" && : > "$LOCK/session.log"
}

CHILD=
WATCH=
AWESOME=
VOLUMD=
PREVENT=
STOCK_SAVED=0

cleanup() {
    result=$?
    trap - EXIT
    trap '' HUP INT TERM
    [ -z "$WATCH" ] || kill -KILL "$WATCH" 2>/dev/null || :
    if [ -n "$CHILD" ]; then
        kill -KILL "$CHILD" 2>/dev/null || :
        wait "$CHILD" 2>/dev/null || :
    fi
    if [ "$NO_FRAMEWORK" = 1 ] && [ "${RESTORE_GUI:-0}" = 1 ]; then
        restore_framework || result=1
    fi
    restore_screen=$STOCK_SAVED
    if [ "$restore_screen" = 1 ]; then
        if ! run_for 4 lipc-get-prop com.lab126.powerd state > "$LOCK/state" ||
            [ "$(cat "$LOCK/state")" != active ]; then
            restore_screen=0
            echo 'Leaving the stock screensaver on the panel.'
        fi
    fi
    if [ "$restore_screen" = 1 ]; then
        if run_for 15 "$HERE/plato" --restore-stock-screen "$LOCK/screen"; then
            echo 'Stock screen restored.'
        else
            echo 'Stock screen refresh failed. Resuming Kindle UI.'
            result=1
        fi
    fi
    if [ -n "$AWESOME" ]; then
        if kill -CONT "$AWESOME"; then echo 'Kindle window manager resumed.'; else result=1; fi
    fi
    if [ -n "$PREVENT" ]; then
        if ! run_for 4 lipc-set-prop -i com.lab126.powerd preventScreenSaver "$PREVENT"; then
            echo 'Could not restore the stock screensaver setting.'
            result=1
        fi
    fi
    if [ "$NO_FRAMEWORK" = 1 ] && command -v clear_session_files >/dev/null; then
        if [ -n "${GUARD:-}" ]; then
            kill -KILL "$GUARD" 2>/dev/null || :
            wait "$GUARD" 2>/dev/null || :
        fi
        clear_session_files || result=1
    fi
    usb_request=
    if [ -f "$PLATO_VOYAGE_USB_REQUEST" ]; then
        usb_request=$(cat "$PLATO_VOYAGE_USB_REQUEST")
        echo "Stock USB handoff requested: $usb_request"
    fi
    rm -f "$LOCK/screen" "$LOCK/prevent" "$LOCK/state" "$PLATO_VOYAGE_USB_REQUEST" || result=1
    if [ -n "$VOLUMD" ]; then
        if ! run_for 8 sync; then
            echo 'Sync did not complete before handing storage back to stock.'
            result=1
        fi
        echo 'Reader files closed. Releasing Kindle USB storage service.'
    fi
    printf 'Reader session exit status: %s\nEND OF VOYAGE READER SESSION\n' "$result"
    if [ "$NO_FRAMEWORK" = 1 ]; then
        if [ "$DIRECT_OFFLINE" = 0 ]; then flush_supervisor || result=1; fi
        rm -f "$LOCK/session.log"
    elif ! mv "$PART" "$REPORT"; then
        result=1
    fi
    # Close the log and leave the exported filesystem before resuming volumd.
    cd /
    exec >/dev/null 2>&1
    if [ -n "$VOLUMD" ]; then
        kill -CONT "$VOLUMD" || result=1
    fi
    if [ "$usb_request" = reenter ] && [ "$result" = 0 ] && [ -n "$VOLUMD" ]; then
        request_reentry || result=1
    fi
    wait_dir=
    if [ "$result" = 0 ] && [ -n "$VOLUMD" ] &&
        { [ "$usb_request" = connect ] || [ "$usb_request" = reenter ]; }; then
        wait_dir=$(mktemp -d /var/tmp/plato-voyage-usb.XXXXXX) || wait_dir=
        if [ -n "$wait_dir" ]; then
            if cp "$LOCK/launcher" "$wait_dir/launcher" &&
                printf '%s\n' "$wait_dir" > "$USB_PENDING"; then
                :
            else
                rm -f "$wait_dir/launcher" "$USB_PENDING"
                rmdir "$wait_dir"
                wait_dir=
            fi
        fi
    fi
    release_lock
    if [ -n "$wait_dir" ]; then
        (
            trap '' HUP
            exec /bin/sh "$wait_dir/launcher" "$HERE" "$LAUNCH_MODE" wait-usb "$BASE_MOUNT"
        ) </dev/null &
    fi
    exit "$result"
}

trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' HUP TERM

echo "Plato Voyage ($LAUNCH_MODE)."
if [ "${PLATO_USB_RESULT:-}" = done ]; then
    echo 'USB storage returned. Resuming Plato after eject.'
fi
# Validate hardware identity and firmware before pausing any stock service.
run_for 10 "$HERE/plato" --check-device

# Kindle firmware can supply either a TZif file or a POSIX timezone string.
# Set it before launching the reader so every local-time display uses it.
for tz_file in /var/local/system/tz /etc/localtime; do
    [ -s "$tz_file" ] || continue
    if [ "$(head -c 4 "$tz_file")" = TZif ]; then
        TZ=":$tz_file"
    else
        zone=$(cat "$tz_file")
        [ -n "$zone" ] || continue
        TZ=$zone
    fi
    export TZ
    break
done
echo "Timezone source: ${TZ:-system default}. Stock date: $(date +%Y-%m-%dT%H:%M:%S%z)"

if [ "$NO_FRAMEWORK" = 1 ]; then
    . "$HERE/standalone.sh"
    run_standalone
    exit 0
fi

awesome=$(active_pid awesome) || { echo 'Could not identify an active Kindle window manager.'; exit 1; }
volumd=$(active_pid volumd) || { echo 'Could not identify the active USB storage service.'; exit 1; }
run_for 4 lipc-get-prop com.lab126.powerd preventScreenSaver > "$LOCK/prevent"
prevent=$(cat "$LOCK/prevent")
case "$prevent" in 0|1) ;; *) echo 'Unexpected screensaver property.'; exit 1 ;; esac
if [ "$prevent" != 0 ]; then
    echo 'Another service is preventing sleep. Leaving the Kindle UI running.'
    exit 1
fi
PLATO_VOYAGE_WM_PID=$awesome
export PLATO_VOYAGE_WM_PID
AWESOME=$awesome
kill -STOP "$AWESOME"
VOLUMD=$volumd
kill -STOP "$VOLUMD"

run_for 10 "$HERE/plato" --save-stock-screen "$LOCK/screen"
STOCK_SAVED=1
echo 'Stock screen saved. Starting reader.'
result=0
"$HERE/plato" &
CHILD=$!
wait "$CHILD" || result=$?
CHILD=
printf 'Plato process exit status: %s\n' "$result"
exit "$result"
