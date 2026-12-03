"""Release checks run by .github/workflows/reader-kobo-release.yml (Python stdlib, binutils).

  release_check.py version <version> <latest-or-empty>
      exit 0 iff <version> is YYYY.M.N and greater than <latest> (a kobo-* tag or a bare version).
  release_check.py dist <dist-dir> <version>
      exit 0 iff dist/plato and dist/libs/* run on the Kobo (ARM hard-float, GLIBC <= 2.18,
      no kernel ABI note, every needed library shipped or in the Kobo's system), plato carries
      <version>, and dist/MANIFEST matches the files.
"""

import hashlib
import re
import subprocess
import sys
from pathlib import Path

VERSION_RE = re.compile(r"[0-9]{4}\.(?:[1-9]|1[0-2])\.[1-9][0-9]*", re.ASCII)
MAX_GLIBC = (2, 18)
# Libraries the Kobo's own system provides (glibc 2.19 sysroot of koxtoolchain kobov4).
SYSTEM_LIBS = {"libc.so.6", "libm.so.6", "libdl.so.2", "libpthread.so.0", "librt.so.1",
               "libgcc_s.so.1", "ld-linux-armhf.so.3", "libstdc++.so.6"}


def check_version(version, latest):
    if not VERSION_RE.fullmatch(version):
        print(f"version {version!r} is not YYYY.M.N", file=sys.stderr)
        return False
    latest = latest.removeprefix("kobo-")
    if latest and tuple(map(int, version.split("."))) <= tuple(map(int, latest.split("."))):
        print(f"version {version} is not greater than the latest release {latest}", file=sys.stderr)
        return False
    return True


def readelf(*args):
    # Not check=True: some binutils exit 1 on `-n` when the file has no notes, the expected case.
    # A file readelf cannot read fails the ARM header check instead.
    return subprocess.run(["readelf", "-W", *args], capture_output=True, text=True).stdout


def elf_problems(path, shipped):
    problems = []
    header = readelf("-h", str(path))
    if "Machine:                           ARM" not in header or "hard-float ABI" not in header:
        problems.append("not an ARM hard-float ELF")
    if "NT_GNU_ABI_TAG" in readelf("-n", str(path)):
        problems.append("still has the .note.ABI-tag")
    glibc = [tuple(map(int, v.split("."))) for v in re.findall(r"GLIBC_([0-9.]+)", readelf("-V", str(path)))]
    if glibc and max(glibc) > MAX_GLIBC:
        problems.append(f"needs GLIBC_{'.'.join(map(str, max(glibc)))}")
    for lib in re.findall(r"\(NEEDED\)\s+Shared library: \[([^\]]+)\]", readelf("-d", str(path))):
        if lib not in shipped and lib not in SYSTEM_LIBS:
            problems.append(f"needs {lib}, neither shipped nor a system library")
    return problems


def check_dist(dist, version):
    dist = Path(dist)
    ok = True
    shipped = {p.name for p in (dist / "libs").iterdir()}
    for path in [dist / "plato", *sorted((dist / "libs").iterdir())]:
        for problem in elf_problems(path, shipped):
            print(f"{path.relative_to(dist)}: {problem}", file=sys.stderr)
            ok = False
    # READER_KOBO_VERSION reached the build: the literal is in the binary.
    if version.encode() not in (dist / "plato").read_bytes():
        print(f"plato does not carry version {version}", file=sys.stderr)
        ok = False
    listed = {}
    for line in (dist / "MANIFEST").read_text().splitlines():
        digest, name = line.split("  ", 1)
        listed[name] = digest
    files = {str(p.relative_to(dist)) for p in dist.rglob("*") if p.is_file() and p.name != "MANIFEST"}
    if set(listed) != files:
        print(f"MANIFEST differs from the files: {sorted(set(listed) ^ files)}", file=sys.stderr)
        ok = False
    for name in files & set(listed):
        if hashlib.sha256((dist / name).read_bytes()).hexdigest() != listed[name]:
            print(f"MANIFEST: wrong sha256 for {name}", file=sys.stderr)
            ok = False
    if ok:
        print(f"dist ok: {len(files)} files, version {version}")
    return ok


if __name__ == "__main__":
    args = sys.argv[1:]
    if len(args) == 3 and args[0] == "version":
        sys.exit(0 if check_version(args[1], args[2]) else 1)
    if len(args) == 3 and args[0] == "dist":
        sys.exit(0 if check_dist(args[1], args[2]) else 1)
    sys.exit(__doc__)
