# SPDX-License-Identifier: AGPL-3.0-or-later
# Sourced by start.sh for the framework-free Voyage mode.
LUA=/mnt/us/koreader/luajit
KAF=
USB_LISTENER=
RESTORE_GUI=0
KEYS="fsrkeypadEnable fsrkeypadPrevEnable fsrkeypadNextEnable"
LED=/sys/class/backlight/max77696-bl/brightness

hide_usb_screen() {
    modules=$(run_for 4 lipc-get-prop com.lab126.blanket load) || modules=
    case " $modules " in
        *" usb "*)
            # Record ownership before the call so watch_owner can undo it.
            : > "$LOCK/usb-screen"
            run_for 4 lipc-set-prop com.lab126.blanket unload usb ||
                echo 'USB screen unload failed.'
            ;;
    esac
}

set_usb_light() {
    # Only blank the LED if we have a valid reading to restore on eject.
    case "$saved_led" in ''|*[!0-9]*) return 0 ;; esac
    target_led=$1
    current_led=$(cat "$LED" 2>/dev/null) || return 0
    if [ "$current_led" != "$target_led" ]; then
        printf '%s\n' "$target_led" > "$LED" || echo 'USB brightness change failed.'
    fi
}

framework_running() {
    run_for 4 initctl status framework > "$LOCK/gui-status" &&
        grep -q 'start/running' "$LOCK/gui-status"
}

restore_framework() {
    stop_usb_listener
    echo 'Restoring Kindle services.'
    failed=0
    # Keep powerd awake until the stock GUI owns the display again.
    run_for 4 lipc-set-prop -i com.lab126.powerd preventScreenSaver 1 || failed=1
    if [ -n "$KAF" ]; then
        kill -KILL "$KAF" 2>/dev/null || :
        wait "$KAF" 2>/dev/null || :
        KAF=
    fi
    if [ -f "$LOCK/usb-screen" ]; then
        modules=$(run_for 4 lipc-get-prop com.lab126.blanket load) || modules=
        case " $modules " in
            *" usb "*) ;;
            *) run_for 4 lipc-set-prop com.lab126.blanket load usb || failed=1 ;;
        esac
    fi
    if [ -f "$LOCK/blanket" ]; then
        run_for 4 lipc-set-prop com.lab126.blanket load screensaver || failed=1
    fi
    for prop in $KEYS; do
        run_for 4 lipc-set-prop -i com.lab126.deviced "$prop" "$(cat "$LOCK/$prop")" || failed=1
    done
    # KUAL can receive TERM from Upstart. Restart from outside user storage.
    cd /
    if ! framework_running; then
        run_for 35 initctl start lab126_gui || echo 'GUI start returned an error, checking state.'
    fi
    attempt=0
    until framework_running; do
        attempt=$((attempt + 1))
        if [ "$attempt" = 6 ]; then
            run_for 30 initctl start lab126_gui || :
        elif [ "$attempt" -ge 15 ]; then
            echo 'ERROR: Kindle framework restart not confirmed.'
            failed=1
            break
        fi
        sleep 1
    done
    return "$failed"
}

clear_session_files() {
    rm -f "$LOCK/usb-screen" "$LOCK/usb-listener" "$LOCK/usb-events"
    rm -f "$LOCK/luajit" "$LOCK/framework.lua" "$LOCK/ready" "$LOCK/blanket" "$LOCK/gui-status" "$LOCK/reader-pid" \
        "$LOCK/kaf-pid" "$LOCK/fsrkeypadEnable" "$LOCK/fsrkeypadPrevEnable" "$LOCK/fsrkeypadNextEnable"
}

# A second process can recover even if the launcher itself dies. It inherits
# the preflight snapshots and exits when the normal cleanup disarms it.
watch_owner() {
    trap - EXIT
    trap '' INT HUP TERM
    cd /
    while kill -0 "$1" 2>/dev/null; do
        [ "$(cat "$LOCK/owner" 2>/dev/null)" = "$1" ] || exit 0
        sleep 2 </dev/null >/dev/null 2>&1
    done
    [ "$(cat "$LOCK/owner" 2>/dev/null)" = "$1" ] || exit 0
    echo 'Launcher disappeared, recovering Kindle UI.'
    for file in reader-pid kaf-pid usb-listener; do
        if [ -s "$LOCK/$file" ]; then
            pid=$(cat "$LOCK/$file")
            case "$pid" in ''|*[!0-9]*|0|1) continue ;; esac
            if [ "$(awk '/^PPid:/ { print $2 }' "/proc/$pid/status" 2>/dev/null)" = 1 ]; then
                case "$(cat "/proc/$pid/comm" 2>/dev/null)" in
                    plato|luajit|lipc-wait-event) kill -KILL "$pid" 2>/dev/null || : ;;
                esac
            fi
        fi
    done
    restore_framework || :
    run_for 4 lipc-set-prop -i com.lab126.powerd preventScreenSaver "$PREVENT" || :
    clear_session_files
    rm -f "$LOCK/prevent" "$LOCK/session.log" "$PLATO_VOYAGE_USB_REQUEST"
    release_lock || :
    exec >/dev/null 2>&1
    kill -CONT "$VOLUMD" 2>/dev/null || :
    exit 1
}

run_standalone() {
    # Do not change any services until all prerequisites have passed.
    [ -x "$LUA" ] || { echo "Missing LuaJIT: $LUA"; return 1; }
    # Keep the readiness service off the volume exported to the host.
    cp "$LUA" "$LOCK/luajit"
    cp "$HERE/framework.lua" "$LOCK/framework.lua"
    LUA="$LOCK/luajit"
    helper="$LOCK/framework.lua"
    chmod 700 "$LUA"
    run_for 8 "$LUA" "$helper" check
    framework_running || { echo 'Stock framework is not running.'; return 1; }
    run_for 4 initctl status lab126_gui
    active_pid awesome >/dev/null
    volume_pid=$(active_pid volumd)
    run_for 4 lipc-get-prop com.lab126.powerd preventScreenSaver > "$LOCK/prevent"
    PREVENT=$(cat "$LOCK/prevent")
    case "$PREVENT" in 0|1) ;; *) PREVENT=; return 1 ;; esac
    if [ "$PREVENT" != 0 ]; then
        echo 'Another service is preventing sleep. Leaving the Kindle UI running.'
        PREVENT=
        return 1
    fi
    for prop in $KEYS; do
        run_for 4 lipc-get-prop com.lab126.deviced "$prop" > "$LOCK/$prop"
        case "$(cat "$LOCK/$prop")" in 0|1) ;; *) echo "Unexpected $prop"; return 1 ;; esac
    done
    VOLUMD=$volume_pid
    watch_owner "$$" </dev/null &
    GUARD=$!
    run_for 4 lipc-set-prop -i com.lab126.powerd preventScreenSaver 1
    # Stopping the GUI can send TERM to the KUAL launch group.
    trap '' HUP TERM
    RESTORE_GUI=1
    run_for 35 initctl stop lab126_gui
    sleep 2
    trap 'exit 143' HUP TERM
    if framework_running; then echo 'Framework still running.'; return 1; fi
    [ "$(active_pid volumd)" = "$VOLUMD" ] || return 1
    kill -STOP "$VOLUMD"
    : > "$LOCK/blanket"
    "$LUA" "$helper" "$LOCK/ready" &
    KAF=$!
    echo "$KAF" > "$LOCK/kaf-pid"
    attempt=0
    until [ -e "$LOCK/ready" ]; do
        kill -0 "$KAF" 2>/dev/null || { echo 'Readiness helper exited.'; return 1; }
        attempt=$((attempt + 1))
        [ "$attempt" -le 8 ] || { echo 'Readiness helper timed out.'; return 1; }
        sleep 1
    done
    run_for 4 lipc-get-prop com.lab126.kaf frameworkStarted > "$LOCK/gui-status"
    [ "$(cat "$LOCK/gui-status")" = 1 ] || return 1
    for prop in $KEYS; do
        run_for 4 lipc-set-prop -i com.lab126.deviced "$prop" 1
    done
    run_for 4 lipc-set-prop -i com.lab126.powerd preventScreenSaver 1
    hide_usb_screen
    while :; do
        run_reader
        rm -f "$LOCK/reader-pid"
        [ -f "$PLATO_VOYAGE_USB_REQUEST" ] || return 0
        direct_transfer
        # A timeout leaves a request for the existing GUI-based handoff.
        [ ! -f "$PLATO_VOYAGE_USB_REQUEST" ] || return 0
    done
}

# Only menu re-entry needs a plug-out witness. Keep the event stream
# local to this transfer and bound it in case of a faulty cable.
start_usb_listener() {
    (
        ulimit -f 32 || exit 1
        exec lipc-wait-event -m -s 0 com.lab126.hal usbPlugIn,usbConfigured,usbPlugOut
    ) > "$LOCK/usb-events" &
    USB_LISTENER=$!
    echo "$USB_LISTENER" > "$LOCK/usb-listener"
}

stop_usb_listener() {
    [ -n "$USB_LISTENER" ] || return 0
    kill -KILL "$USB_LISTENER" 2>/dev/null || :
    wait "$USB_LISTENER" 2>/dev/null || :
    USB_LISTENER=
    rm -f "$LOCK/usb-listener" "$LOCK/usb-events"
}

usb_sample() {
    public=0; base=0
    mounted /mnt/us && public=1
    mounted /mnt/base-us && base=1
    storage_exported || :
}

drive_mode() {
    run_for 2 lipc-get-prop com.lab126.volumd driveModeState || echo unknown
}

# Replaying usbConfigured can put volumd in drive mode without setting the
# gadget driver's ONLINE bit. In that case a real host eject can close the
# backing file without producing the offline notification (file_storage.c).
usb_release_evidence() {
    evidence=
    if [ "$lun_state" = empty ] && [ "$lun_online" = 0 ] &&
       [ "$lun_path" = "$attached_path" ]; then
        evidence=ejected
    fi
    # The backing file can stay open on a physical disconnect. Require
    # both loss of bus voltage and a matching HAL event for this transfer.
    read_vbus
    if [ "$vbus" = 0 ] && [ -s "$LOCK/usb-events" ] &&
       awk '$1 == "usbPlugOut" {out=1} $1 == "usbPlugIn" || $1 == "usbConfigured" {out=0}
            END {exit !out}' "$LOCK/usb-events"; then
        evidence=unplugged
    fi
}

recover_menu_eject() {
    if [ "$lun_state" = attached ]; then attached_path=$lun_path; fi
    usb_release_evidence
    if [ "$evidence" != "$last_evidence" ]; then
        last_evidence=$evidence
        return 0
    fi
    case "$evidence" in
        ejected) [ "$eject_sent" = 0 ] || return 0 ;;
        unplugged) [ "$unplug_sent" = 0 ] || return 0 ;;
        *) return 0 ;;
    esac
    # Let a normal remount win. Recheck after the LIPC queries, which
    # can block. Never infer release from elapsed time or a missing file.
    [ "$(drive_mode)" = 1 ] || return 0
    usb_sample
    usb_release_evidence
    [ "$base" = 0 ] && [ "$evidence" = "$last_evidence" ] || return 0
    if [ "$evidence" = unplugged ]; then unplug_sent=1; else eject_sent=1; fi
    run_for 4 lipc-send-event com.lab126.hal usbUnconfigured ||
        echo 'Could not notify the Kindle of USB disconnect.'
}

volume_stopped() {
    grep -q '^State:[[:space:]]*T' "/proc/$VOLUMD/status"
}

direct_transfer() {
    usb_request=$(cat "$PLATO_VOYAGE_USB_REQUEST")
    case "$usb_request" in connect|reenter) ;; *) return 1 ;; esac
    if [ "$usb_request" = reenter ]; then start_usb_listener; fi
    rm -f "$PLATO_VOYAGE_USB_REQUEST"
    saved_led=$(cat "$LED" 2>/dev/null) || saved_led=
    run_for 4 lipc-set-prop -i com.lab126.powerd preventScreenSaver 1
    flush_supervisor
    run_for 8 sync
    DIRECT_OFFLINE=1
    kill -CONT "$VOLUMD"
    if [ "$usb_request" = reenter ]; then
        request_reentry || echo 'HAL re-entry failed'
    fi

    # Never time out a host-owned volume. Even on a slow eject both
    # mounts must return and the mass-storage LUN must be empty.
    attempts=0
    exported=0
    settle=0
    attached_path=
    last_evidence=
    eject_sent=0
    unplug_sent=0
    while :; do
        usb_sample
        if [ "$public" = 0 ] || { [ "$BASE_MOUNT" = 1 ] && [ "$base" = 0 ]; } ||
           [ "$lun_state" = attached ]; then
            settle=0
            if [ "$exported" = 0 ]; then
                exported=1
                set_usb_light 0
            elif [ "$exported" = 1 ]; then
                set_usb_light 0
                exported=2
            fi
            if [ "$usb_request" = reenter ] && [ "$BASE_MOUNT" = 1 ] && [ "$base" = 0 ]; then
                recover_menu_eject
            else
                last_evidence=
            fi
        elif [ "$exported" != 0 ] || [ "$attempts" -ge 12 ]; then
            last_evidence=
            # Wait for the stock service to leave drive mode before pausing it.
            if [ "$settle" -gt 0 ] && [ "$(drive_mode)" != 1 ]; then
                if storage_ready && ! storage_exported; then break; fi
                continue
            fi
            settle=$((settle + 1))
        fi
        attempts=$((attempts + 1))
        sleep 1
    done
    stop_usb_listener
    [ "$(active_pid volumd)" = "$VOLUMD" ] || return 1
    kill -STOP "$VOLUMD"
    # SIGSTOP is asynchronous. Check ownership again after it takes effect.
    if ! volume_stopped; then sleep 1; volume_stopped || return 1; fi
    storage_ready && ! storage_exported || return 1
    DIRECT_OFFLINE=0
    if [ "$exported" = 0 ]; then
        echo 'No direct export observed. Retrying via the Kindle GUI.'
        echo reenter > "$PLATO_VOYAGE_USB_REQUEST"
        return 0
    fi
    kill -0 "$KAF" || return 1
    attempts=0
    until [ "$(run_for 4 lipc-get-prop com.lab126.powerd state)" = active ]; do
        attempts=$((attempts + 1))
        [ "$attempts" -lt 15 ] || return 1
        sleep 1
    done
    for prop in $KEYS; do
        run_for 4 lipc-set-prop -i com.lab126.deviced "$prop" 1
    done
    set_usb_light "$saved_led"
    export PLATO_USB_RESULT=done
}

run_reader() {
    flush_supervisor
    (cd "$HERE/.." && exec "$HERE/plato") >> "$REPORT" 2>&1 &
    CHILD=$!
    echo "$CHILD" > "$LOCK/reader-pid"
    (
        trap - EXIT
        cd /
        while kill -0 "$KAF" 2>/dev/null; do
            sleep 5 </dev/null >/dev/null 2>&1
        done
        echo 'Framework readiness helper lost.'
        kill -KILL "$CHILD" 2>/dev/null || :
    ) &
    WATCH=$!
    reader_status=0
    wait "$CHILD" || reader_status=$?
    CHILD=
    kill -KILL "$WATCH" 2>/dev/null || :
    wait "$WATCH" 2>/dev/null || :
    WATCH=
    echo "Plato process exit status: $reader_status"
    return "$reader_status"
}
