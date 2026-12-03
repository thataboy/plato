#!/usr/bin/env python3
"""End-to-end scenarios: Readeck, reader-hub and reader-kobo (the emulator), all real.

tools/e2e/run.py [--keep] [SCENARIO...]   (all scenarios, in order, by default; see README.md)

Starts reader-hub's dev stack ($READER_HUB_DIR/dev/stack/up.sh), points a fresh Settings.toml
and library under target/e2e/ at it, starts the emulator from this working tree, runs the
scenarios, saves a screenshot after each step under target/e2e/shots/<scenario>/, then stops
everything (--keep leaves the stack, the emulator and the Settings.toml link in place). Exits non-zero on the first
failed assertion. Assertions read `tools/emu state`, the client's state file and Readeck's API.
"""
import json, os, pathlib, signal, subprocess, sys, time, urllib.parse

ROOT = pathlib.Path(__file__).resolve().parents[2]
E2E = ROOT / "target/e2e"
LIBRARY = E2E / "library"
SETTINGS = ROOT / "Settings.toml"
SETTINGS_SAVED = E2E / "Settings.toml.orig"
STACK = pathlib.Path(os.environ.get("READER_HUB_DIR", "~/Projects/github.com/Crocmagnon/reader-hub")).expanduser() / "dev/stack"
sys.path.insert(0, str(STACK))
import stack  # noqa: E402  (reader-hub's dev/stack/stack.py)

# The stack's articles: Orchard is 2 pages long, Keeper and Clockmaker 3 (Kobo Libra, defaults).
ORCHARD = "Notes from an Abandoned Orchard"
KEEPER = "The Keeper of the Northern Light"
CLOCKMAKER = "The Clockmaker's Apprentice"

# Framebuffer coordinates on the home view (1264×1680, thumbnail view).
ROW_Y, ROW_H = 290, 170       # first shelf row, row height
STATUS_LINE = (370, 1620)     # bottom bar: opens the library menu
SYNC_ENTRY = (340, 1515)      # "Synchroniser" in that menu
MARK_AS_DY = 280              # "Mark As" below a long-pressed row; its "New" entry is to the right
NEW_X = 830

shots_dir, shot_n = None, 0


# --- Driving the emulator.

def emu(*args):
    out = subprocess.run([ROOT / "tools/emu", *map(str, args)], capture_output=True, text=True).stdout.strip()
    if not out.startswith("ok"):
        raise RuntimeError(f"tools/emu {' '.join(map(str, args))}: {out}")
    return out[3:]


def state():
    return json.loads(emu("state"))


def shot(name):
    global shot_n
    shot_n += 1
    emu("shot", shots_dir / f"{shot_n:02}-{name}.png")


def pause():
    """Lets a menu open or close: the control socket can't see menus."""
    time.sleep(0.5)


def wait(check, what, timeout=20):
    return stack.wait(check, timeout, 0.2, what)


def row_y(title):
    """The first row titled `title`. Miniflux serves Keeper and Clockmaker too, under the same
    titles: home lists libraries in the stack's order (`readeck` first) and in rank order, so the
    first one is Readeck's."""
    titles = state()["titles"]
    assert title in titles, f"{title!r} not listed: {titles}"
    return ROW_Y + ROW_H * titles.index(title)


def last_sync():
    """The client's last sync, from its state file: (time, result)."""
    try:
        s = json.loads((LIBRARY / ".reader-hub-state.json").read_text())["last_sync"]
        return s["at"], s["result"]
    except (OSError, ValueError, KeyError, TypeError):
        return None


def sync_from_menu():
    """Status line, then "Synchroniser"; returns once the client has recorded a new sync."""
    before = last_sync()
    emu("tap", *STATUS_LINE)
    pause()
    shot("menu")
    emu("tap", *SYNC_ENTRY)
    wait(lambda: last_sync() not in (None, before), "a new sync")
    pause()  # the menu closes a moment after the tap
    shot("synced")


def open_book(title):
    emu("tap", 500, row_y(title))
    wait(lambda: state()["view"] == "reader", f"{title!r} to open")
    shot("opened")


def forward():
    page = state()["page"]
    emu("button", "forward")
    wait(lambda: (s := state())["view"] != "reader" or s["page"] != page, "the next page")


def back_home():
    emu("button", "home")
    wait(lambda: state()["view"] == "home", "the home view")
    shot("home")


def synced_status():
    return "Synchronisé à " in (state()["status"] or "")  # after "màj · " when an update is offered


# --- Readeck.

def readeck():
    return stack.readeck_from_env()


def bookmark(title):
    """The unarchived Readeck bookmark with this title."""
    marks = readeck()._call("GET", "?" + urllib.parse.urlencode({"is_archived": "false"}))[2]
    found = [b for b in marks if b["title"] == title]
    assert found, f"no unarchived bookmark titled {title!r}"
    return found[0]


def unarchived_titles():
    return sorted(b["title"] for b in readeck()._call("GET", "?is_archived=false")[2])


# --- Scenarios.

def first_sync():
    wait(synced_status, "the first sync")
    s = state()
    shot("home")
    # The stack's other libraries (Flux, Livres) are listed too.
    assert "Readeck" in s["dirs"], s
    assert all(t in s["titles"] for t in unarchived_titles()), s


def read_a_bit(title, pages):
    open_book(title)
    for _ in range(pages):
        forward()
        assert state()["view"] == "reader", f"{title!r} ended before {pages} pages"
        shot("page")
    back_home()
    bid = bookmark(title)["id"]
    return wait(lambda: readeck().get(bid)["read_progress"] > 0, "Readeck's read_progress > 0")


def read_then_close():
    # Orchard, listed first, is two pages long: paging twice would finish it.
    read_a_bit(KEEPER, 2)


def finish_archives():
    bid = bookmark(ORCHARD)["id"]
    count = state()["titles"].count(ORCHARD)
    open_book(ORCHARD)
    for _ in range(10):
        if state()["view"] != "reader":
            break
        forward()
    assert state()["view"] == "home", "still reading after 10 pages"
    shot("finished")
    wait(lambda: readeck().get(bid)["is_archived"], "Readeck to archive it")
    sync_from_menu()
    assert state()["titles"].count(ORCHARD) == count - 1, state()


def mark_new_from_menu():
    bid = bookmark(KEEPER)["id"]
    if readeck().get(bid)["read_progress"] == 0:
        read_a_bit(KEEPER, 1)
    before = last_sync()
    y = row_y(KEEPER)
    emu("hold", 500, y)
    pause()
    shot("book-menu")
    emu("tap", 450, y + MARK_AS_DY)
    pause()
    shot("mark-as")
    emu("tap", NEW_X, y + MARK_AS_DY)
    wait(lambda: last_sync() not in (None, before), "the sync after Mark As")
    wait(lambda: readeck().get(bid)["read_progress"] == 0, "Readeck's read_progress back to 0")
    shot("marked-new")
    assert last_sync()[1] == "Ok", last_sync()
    assert synced_status(), state()
    assert KEEPER in state()["titles"], state()


def archived_elsewhere():
    count = state()["titles"].count(CLOCKMAKER)
    readeck().archive(bookmark(CLOCKMAKER)["id"])
    # reader-hub polls Readeck every 2 s: sync until the client hears of it. Miniflux's copy stays.
    for _ in range(10):
        sync_from_menu()
        if state()["titles"].count(CLOCKMAKER) == count - 1:
            return
    raise AssertionError(f"Readeck's {CLOCKMAKER!r} still listed: {state()}")


def added_elsewhere():
    count = state()["titles"].count(ORCHARD)
    readeck().add(f"{stack.read_env()['ARTICLES_URL']}/orchard.html?copy={time.time_ns()}")
    for _ in range(10):
        sync_from_menu()
        if state()["titles"].count(ORCHARD) == count + 1:
            return
    raise AssertionError(f"the new bookmark is not listed: {state()}")


def offline():
    env = stack.read_env()
    titles = state()["titles"]
    os.kill(int(env["READER_HUB_PID"]), signal.SIGTERM)
    wait(lambda: not answers(env["READER_HUB_URL"]), "reader-hub to stop")
    sync_from_menu()
    s = state()
    assert s["status"] == "Serveur injoignable", s
    assert s["titles"] == titles, s
    run = STACK / "run"
    with open(run / "reader_hub.log", "a") as log:
        hub = subprocess.Popen([run / "reader-hub", "serve"], stdin=subprocess.DEVNULL, stdout=log, stderr=log,
                               env={**os.environ, "READER_HUB_CONFIG": str(run / "config.json")})
    with open(run / "env", "a") as f:  # for down.sh
        f.write(f"READER_HUB_PID={hub.pid}\n")
    wait(lambda: answers(env["READER_HUB_URL"]), "reader-hub to restart")
    sync_from_menu()
    assert synced_status(), state()
    assert state()["titles"] == titles, state()


def answers(url):
    try:
        return stack.answers(url)
    except OSError:
        return False


SCENARIOS = [first_sync, read_then_close, finish_archives, mark_new_from_menu,
             archived_elsewhere, added_elsewhere, offline]


# --- Setup and teardown.

def write_settings():
    env = stack.read_env()
    if SETTINGS.is_symlink():
        SETTINGS.unlink()  # left over by an interrupted run
    elif SETTINGS.exists():
        SETTINGS.rename(SETTINGS_SAVED)
    (E2E / "Settings.toml").write_text(
        "selected-library = 0\nlibraries = []\n\n[reader-hub]\n"
        f"url = {json.dumps(env['READER_HUB_URL'])}\ntoken = {json.dumps(env['READER_HUB_TOKEN'])}\n"
        f"library-path = {json.dumps(str(LIBRARY))}\n")
    SETTINGS.symlink_to(E2E / "Settings.toml")


def restore_settings():
    if SETTINGS.is_symlink():
        SETTINGS.unlink()
    if SETTINGS_SAVED.exists():
        SETTINGS_SAVED.rename(SETTINGS)


def stop_emulator():
    """Stops it and waits: on exit it saves Settings.toml, which must still be ours then."""
    try:
        pid = int((ROOT / "target/emu.pid").read_text())
        os.kill(pid, signal.SIGTERM)
        wait(lambda: not pathlib.Path(f"/proc/{pid}").exists(), "the emulator to exit", timeout=10)
    except (OSError, ValueError):
        pass


def main(args):
    global shots_dir, shot_n
    keep = "--keep" in args
    names = [a for a in args if a != "--keep"]
    by_name = {f.__name__: f for f in SCENARIOS}
    unknown = [n for n in names if n not in by_name]
    if unknown:
        sys.exit(f"unknown scenario(s) {unknown}; known: {list(by_name)}")
    chosen = [by_name[n] for n in names] or SCENARIOS

    subprocess.run(["rm", "-rf", LIBRARY, E2E / "shots"], check=True)
    E2E.mkdir(parents=True, exist_ok=True)
    started = time.monotonic()
    subprocess.run([STACK / "up.sh"], check=True, stdout=subprocess.DEVNULL)
    try:
        write_settings()
        subprocess.run([ROOT / "tools/emu-start.sh"], check=True, stderr=subprocess.DEVNULL)
        wait(last_sync, "the client's first sync")  # every scenario starts from a synced list
        for scenario in chosen:
            shots_dir, shot_n = E2E / "shots" / scenario.__name__, 0
            shots_dir.mkdir(parents=True)
            t = time.monotonic()
            print(f"{scenario.__name__} ...", end=" ", flush=True)
            try:
                scenario()
            except Exception:
                print("FAILED", flush=True)
                try:
                    shot("failure")
                except Exception:
                    pass
                raise
            print(f"ok ({time.monotonic() - t:.1f} s)", flush=True)
        print(f"all {len(chosen)} scenario(s) passed in {time.monotonic() - started:.0f} s; shots in {E2E / 'shots'}")
    finally:
        if keep:
            print(f"kept running; to clean up: tools/emu stop, {STACK / 'down.sh'}, then "
                  f"rm Settings.toml and move {SETTINGS_SAVED} back if it exists (or run once without --keep)")
        else:
            stop_emulator()
            subprocess.run([STACK / "down.sh"])
            restore_settings()


if __name__ == "__main__":
    main(sys.argv[1:])
