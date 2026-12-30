"""Exercise the Voyage shell supervisor with isolated fake Kindle services."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

source = Path(__file__).resolve().parent / "reader"
actions = json.loads((source / "menu.json").read_text())["items"][0]["items"]
assert [item["action"].split()[-1] for item in actions] == ["direct-usb", "stock"]


def executable(path, body):
    path.write_text("#!/bin/sh\nset -eu\n" + body)
    path.chmod(0o700)


def exercise(case, mode="direct-usb", recovery=None, update=False):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        folder = root / "bin"
        shutil.copytree(source / "bin", folder)
        if update:
            (root / "Settings.toml").write_text("resume-reading = false\n")
            (root / "fonts").mkdir()
            (root / "fonts/test.ttf").write_text("original font")
        lock = root / "lock"
        script = folder / "start.sh"
        text = script.read_text().replace("/var/tmp/plato-voyage-reader.lock", str(lock))
        text = text.replace("/var/tmp/plato-voyage-usb-pending", str(root / "pending"))
        text = text.replace("active_pid() {", 'active_pid() { echo "$VOLUME"; }\nunused_pid() {')
        text = text.replace("exec /bin/sh", "exec /bin/dash")
        text = text.replace("/var/tmp/plato-voyage-usb.XXXXXX", str(root / "usb.XXXXXX"))
        # Exercise Lab126's actual gadget-lun0 naming, not just a flat mock.
        text = text.replace("/sys/", str(root / "sys") + "/")
        lun = root / "sys/bus/platform/drivers/fsl-usb2-udc/controller/gadget/gadget-lun0/file"
        lun.parent.mkdir(parents=True)
        online = lun.parent / "online"
        online.write_text("0")
        vbus = root / "sys/bus/platform/drivers/max77696-uic/charger/vbvolt"
        vbus.parent.mkdir(parents=True)
        vbus.write_text("1\n")
        text = text.replace("sleep 2", "sleep 0.08").replace("sleep 1", "sleep 0.05")
        mounts = root / "mounts"
        mounts.write_text("public /mnt/us fuse\nbase /mnt/base-us vfat\n")
        script.write_text(text.replace("/proc/mounts", str(mounts)))
        trial = folder / "standalone.sh"
        led = root / "brightness"
        target = "87"
        led.write_text(target)
        text = trial.read_text().replace("/mnt/us/koreader/luajit", str(folder / "luajit"))
        text = text.replace("/sys/class/backlight/max77696-bl/brightness", str(led))
        text = text.replace("sleep 2", "sleep 0.08").replace("sleep 1", "sleep 0.05")
        text = text.replace("sleep 5", "sleep 0.25")
        text = text.replace("volume_stopped() {", '''volume_stopped() {
    ps -o state= -p "$VOLUMD" | grep -q T
}
unused_stopped() {''')
        trial.write_text(text)
        executable(folder / "initctl", '''
echo "$*" >> "$ROOT/events"
case "$1" in
 status) if test -f "$ROOT/stopped"; then echo "framework stop/waiting"; else echo "framework start/running"; fi ;;
 stop) touch "$ROOT/stopped" ;;
 start)
    if [ "$CASE" = retry ] && [ ! -f "$ROOT/retry" ]; then touch "$ROOT/retry"; exit 1; fi
    rm -f "$ROOT/stopped" ;;
esac
''')
        executable(folder / "lipc-get-prop", '''
case "$2" in
    load) if [ "$CASE" = failed_usb ] || [ -f "$ROOT/hidden" ]; then echo usb_other; else echo "blankwindow usb splash"; fi ;;
    preventScreenSaver) if [ "$CASE" = inhibited ]; then echo 1; else echo 0; fi ;;
    state) if [ -f "$ROOT/asleep" ]; then echo screenSaver; else echo active; fi ;;
    driveModeState) if [ -s "$LUN" ] || [ -f "$ROOT/busy" ]; then echo 1; else echo 0; fi ;;
    fsrkeypadEnable) echo 0 ;;
    *) echo 1 ;;
esac
''')
        executable(folder / "lipc-set-prop", '''echo "$*" >> "$ROOT/events"
case "$*" in
    "com.lab126.blanket unload usb") touch "$ROOT/hidden" ;;
    "com.lab126.blanket load usb") rm -f "$ROOT/hidden" ;;
esac''')
        executable(folder / "lipc-wait-event", 'echo usbConfigured; exec /bin/sleep 6')
        executable(folder / "lipc-send-event", 'echo "$*" >> "$ROOT/events"')
        executable(folder / "sync", 'echo synced >> "$ROOT/events"')
        executable(folder / "luajit", '''
if [ "$PLATO_VOYAGE_POWER" = plato-sleep ]; then
    [ "$PWD" = / ] && [ "$0" = "$ROOT/lock/luajit" ] && [ "$1" = "$ROOT/lock/framework.lua" ] || exit 1
fi
if [ "$2" = check ]; then [ "$CASE" != missing ]; exit; fi
[ "$CASE" != helper_failure ] || exit 1
touch "$2"
if [ "$CASE" = lost_helper ]; then
    # Fail during reading even when startup is slow on a busy host.
    tries=0
    while ! grep -q '^launched ' "$ROOT/events"; do
        tries=$((tries + 1))
        [ "$tries" -lt 100 ] || exit 1
        sleep 0.03
    done
    exit 1
fi
exec /bin/sleep 6
''')
        executable(folder / "plato", '''
case "${1:-}" in
    --check-device) exit 0 ;;
    --save-stock-screen) touch "$2"; exit 0 ;;
    --restore-stock-screen) test -f "$2"; exit ;;
esac
if [ "$PLATO_VOYAGE_POWER" = plato-sleep ]; then [ "$PWD" = "$ROOT" ]; fi
echo "launched $PLATO_VOYAGE_POWER" >> "$ROOT/events"
if [ "$PLATO_VOYAGE_POWER" = plato-sleep ]; then
    lipc-set-prop -i com.lab126.powerd preventScreenSaver 0
fi
case "$CASE" in
    connect|reenter|no_export|failed_usb)
        if [ "$PLATO_USB_RESULT" = done ]; then
            echo resumed >> "$ROOT/events"
        elif [ "$CASE" = reenter ]; then
            echo reenter > "$PLATO_VOYAGE_USB_REQUEST"
        else
            echo connect > "$PLATO_VOYAGE_USB_REQUEST"
            if [ "$CASE" = failed_usb ]; then exit 42; fi
        fi ;;
    crash) exit 42 ;;
    lost_helper) exec /bin/sleep 6 ;;
    long) exec /bin/sleep 0.7 ;;
    lost) kill -KILL "$PPID" ;;
esac
''')
        pulse = root / "pulse"
        volume = subprocess.Popen(["/bin/sh", "-c", 'while :; do echo 1; sleep 0.05; done'],
                                  stdout=pulse.open("w"))
        try:
            env = dict(os.environ, ROOT=tmp, LUN=str(lun), CASE=case, PLATO_DIAG_OUT=tmp, PLATO_USB_RESULT="",
                       VOLUME=str(volume.pid), PATH=str(folder) + ":/usr/bin:/bin")
            resume = case in ("connect", "reenter")
            direct = mode == "direct-usb" and resume
            command = ["/bin/dash", str(script), mode]
            if direct:
                process = subprocess.Popen(command, env=env)
                for _ in range(100):
                    if (root / "events").exists() and "synced" in (root / "events").read_text():
                        break
                    time.sleep(.03)
                assert (root / "stopped").exists()
                assert not (lock / "reader-pid").exists()
                assert not (root / "pending").exists()
                size = pulse.stat().st_size
            else:
                process = subprocess.run(command, env=env, timeout=12)
            if resume or case == "no_export":
                assert (root / "pending").exists() != direct
                time.sleep(.2)
                assert "resumed" not in (root / "events").read_text()
                if resume:
                    if direct:
                        assert pulse.stat().st_size > size
                        assert "start lab126_gui" not in (root / "events").read_text()
                        assert (root / "hidden").exists()
                        assert led.read_text().strip() == target
                        if case == "reenter":
                            led.write_text("0")  # powerd blanks the LED on replay.
                    # Some firmware leaves the public mount visible throughout USB.
                    mounts.write_text("public /mnt/us fuse\n")
                    lun.write_text("/dev/mmcblk0p4\n")
                    time.sleep(.45)
                    if update:
                        # Only the new executable can produce the updated event.
                        # Read relative paths to exercise the launcher's cwd too.
                        (root / "Settings.toml").write_text("resume-reading = true\n")
                        (root / "fonts/test.ttf").write_text("replacement font")
                        executable(folder / "plato.new", '''
case "${1:-}" in
    --check-device|--save-stock-screen|--restore-stock-screen) exit 0 ;;
esac
[ "$PLATO_USB_RESULT" = done ]
[ "$(cat Settings.toml)" = "resume-reading = true" ]
[ "$(cat fonts/test.ttf)" = "replacement font" ]
echo "launched $PLATO_VOYAGE_POWER" >> "$ROOT/events"
echo updated >> "$ROOT/events"
echo resumed >> "$ROOT/events"
''')
                        (folder / "plato.new").replace(folder / "plato")
                    if direct:
                        assert led.read_text().strip() == "0"
                        assert "usbUnconfigured" not in (root / "events").read_text()
                    if recovery:
                        (root / "busy").touch()
                        if recovery == "ejected":
                            # Losing the node, or seeing an empty but online
                            # LUN, must never cause a synthetic disconnect.
                            lun.unlink()
                            time.sleep(.2)
                            online.write_text("1")
                            lun.write_text("")
                            time.sleep(.2)
                            assert "usbUnconfigured" not in (root / "events").read_text()
                            online.write_text("0")
                        elif recovery == "unplugged":
                            with (lock / "usb-events").open("a") as stream:
                                stream.write("usbPlugOut \n")
                            time.sleep(.2)
                            assert "usbUnconfigured" not in (root / "events").read_text()
                            vbus.write_text("0\n")
                        for _ in range(60):
                            if "usbUnconfigured" in (root / "events").read_text():
                                break
                            time.sleep(.025)
                        time.sleep(.2)
                        events = (root / "events").read_text()
                        assert events.count("usbUnconfigured") == 1, events
                        assert events.count("launched") == 1
                        assert (root / "stopped").exists()
                        (root / "busy").unlink()
                        (root / "asleep").touch()
                    mounts.write_text("public /mnt/us fuse\nbase /mnt/base-us vfat\n")
                    time.sleep(.15)
                    assert (root / "events").read_text().count("launched") == 1
                    if direct:
                        assert led.read_text().strip() == "0"
                        led.write_text("31")  # Firmware changes the LED on eject.
                    (root / "asleep").touch()
                    if direct:
                        (root / "busy").touch()
                    lun.unlink()
                    if direct:
                        time.sleep(.13)
                        (root / "busy").unlink()
                    time.sleep(.3)
                    assert (root / "events").read_text().count("launched") == 1
                    (root / "asleep").unlink()
                    if direct:
                        process.wait(timeout=8)
                for _ in range(150):
                    if not list(root.glob("usb.*")) and not lock.exists():
                        break
                    time.sleep(.05)
                assert not list(root.glob("usb.*"))
            if case == "failed_usb":
                assert not (root / "pending").exists()
            for _ in range(100):
                if not lock.exists():
                    break
                time.sleep(.05)
            events = (root / "events").read_text() if (root / "events").exists() else ""
            log = next(root.glob("reader-*")).read_text()
            assert not (root / "hidden").exists()
            if mode != "direct-usb" or case == "failed_usb":
                assert "blanket unload usb" not in events
            if direct:
                assert led.read_text().strip() == target
                assert events.index("blanket unload usb") < events.index("resumed") < events.index("blanket load usb")
            assert not lock.exists() and not (root / "stopped").exists(), (events, log)
            assert (process.returncode == 0) == (case in ("ok", "retry", "long", "connect", "reenter", "no_export")), (events, log)
            assert "VOYAGE_USB" not in log and "VOYAGE_RAM" not in log
            assert events.count("resumed") == int(resume), events
            assert events.count("updated") == int(update), events
            if mode == "stock":
                assert "lab126_gui" not in events
                assert events.count("launched stock") == 1 + int(resume)
                assert "preventScreenSaver" not in events
            elif case in ("missing", "inhibited"):
                assert "stop lab126_gui" not in events, events
            else:
                assert "start lab126_gui" in events, (events, log)
                assert "preventScreenSaver 0" in events and "fsrkeypadEnable 0" in events
                assert ("launched" in events) == (case != "helper_failure"), (events, log)
                if direct:
                    assert events.count("launched plato-sleep") == 2
                    assert events.count("stop lab126_gui") == events.count("start lab126_gui") == 1
                    assert events.index("synced") < events.index("resumed") < events.index("start lab126_gui")
                    assert events.count("usbUnconfigured") == int(bool(recovery))
                if case == "no_export":
                    assert "No direct export" in log
                    assert events.index("start lab126_gui") < events.index("usbPlugIn") < events.index("usbConfigured")
                assert events.rindex("preventScreenSaver 1") < events.rindex("start lab126_gui")
                assert events.rindex("start lab126_gui") < events.rindex("preventScreenSaver 0")
            if case == "reenter":
                assert events.index("synced") < events.index("usbPlugIn") < events.index("usbConfigured") < events.index("resumed")
            elif case != "no_export" or mode == "stock":
                assert "usbPlugIn" not in events and "usbConfigured" not in events
            if resume:
                assert not (root / "pending").exists()
            size = pulse.stat().st_size
            time.sleep(.25)
            assert pulse.stat().st_size > size, "USB service still suspended"
            print(mode, case, recovery or ("update" if update else ""), "passed")
        finally:
            volume.kill()
            volume.wait()


for scenario in ("ok", "missing", "helper_failure", "inhibited", "crash", "retry", "lost", "lost_helper",
                 "long", "connect", "reenter", "no_export", "failed_usb"):
    exercise(scenario)

for reason in ("ejected", "unplugged"):
    exercise("reenter", recovery=reason)

for scenario in ("ok", "crash", "connect", "reenter", "no_export", "failed_usb"):
    exercise(scenario, "stock")

for launch in ("direct-usb", "stock"):
    for connection in ("connect", "reenter"):
        exercise(connection, launch, update=True)
