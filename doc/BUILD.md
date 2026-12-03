# Build

Start by cloning the repository:

```sh
git clone https://github.com/baskerville/plato.git
cd plato
```

## Plato

#### Preliminary

Install the appropriate [compiler toolchain](https://drive.google.com/drive/folders/1YT6x2X070-cg_E8iWvNUUrWg5-t_YcV0) (the binaries of the `bin` directory need to be in your path).

Install the required dependencies: `wget`, `curl`, `git`, `pkg-config`, `unzip`, `jq`, `patchelf`.

Install *rustup*:
```sh
curl https://sh.rustup.rs -sSf | sh
```

Install the appropriate target:
```sh
rustup target add arm-unknown-linux-gnueabihf
```

#### Notes for MacOS

Install [homebrew](https://brew.sh/) if you haven't already and follow on screen instruction to add brew to your `PATH`. Then `brew install` the dependencies above (`curl` and `git` are usually already installed).

The compiler toolchain for Intel Macs can be found [here](https://www.dropbox.com/s/u4wtdik36f6mbqq/gcc-linaro-4.9.4-2017.01-20170615_darwin.tar.bz2?dl=1). MD5 checksum: `17f56603c9ceb8d6fc0bab87645fe430`

The above toolchain will also run on Apple Silicon Macs (M1/M2) using Rosetta, but you may want to get the native build [here](https://github.com/messense/homebrew-macos-cross-toolchains). Direct download link [here](https://github.com/messense/homebrew-macos-cross-toolchains/releases/download/v11.2.0/arm-unknown-linux-gnueabihf-aarch64-darwin.tar.gz).

For Catalina and later versions, sign the binaries to (hopefully) keep MacOS from blocking execution.

```sh
cd /full/path/to/extracted/toolchain/
find ./ -type f -perm +111 | xargs -n1 sudo codesign --force --deep --sign -
```

If you chose to install the Silicon Mac toolchain, create the following symlinks to compensate for a different naming scheme.

```sh
cd /full/path/to/extracted/toolchain/bin
ln -s arm-unknown-linux-gnueabihf-gcc arm-linux-gnueabihf-gcc
ln -s arm-unknown-linux-gnueabihf-ar arm-linux-gnueabihf-ar
ln -s arm-unknown-linux-gnueabihf-strip arm-linux-gnueabihf-strip
```

### Build Phase

```sh
./build.sh
```

If you are returning to an existing checkout, note that `build.sh` reuses
`libs/` when it already exists. It repairs missing linker symlinks, but does
not update the libraries themselves. The MuPDF headers in
`thirdparty/mupdf/include` and `libs/libmupdf.so` must match the `FZ_VERSION`
in `crates/core/src/document/mupdf_sys.rs` (currently 1.27.0). Older libraries
can cause undefined font-symbol errors at link time or fail at runtime.
Rebuild matching native dependencies with `./build.sh slow` after upgrading
them; keep a backup of any locally built libraries first.

MuPDF must also use the configured headers from `thirdparty/libjpeg` when
linking Plato's external JPEG library. Do not substitute MuPDF's bundled
`scripts/libjpeg/jconfig.h`: its boolean layout differs from the shipped IJG
library. This causes `JPEG parameter struct mismatch` errors and missing
JPEG images in EPUBs, even when the JPEG version numbers match. The Kobo
build script checks for these headers and recompiles JPEG consumers to avoid
reusing objects built with the wrong configuration.

### Distribution

```sh
./dist.sh
```

## Developer Tools

Install the required dependencies: *MuPDF 1.27.0*, *DjVuLibre*, *FreeType*, *HarfBuzz*.

### Emulator

Install one additional dependency: *SDL2*.

You can then run the emulator with:
```sh
./run-emulator.sh
```

### Importer

You can install the importer with:
```sh
./install-importer.sh
```


## Reproducible Kobo build (reader-kobo)

`tools/kobo-build.sh` sets up the environment and runs `./build.sh` then `./dist.sh`, producing `dist/`. It reads `KOBO_TC_BIN` (default `~/.cache/kobo-tc/tcbin`, the `arm-linux-gnueabihf-*` binaries) and `PATCHELF_BIN` (default `~/.cache/kobo-tc/pbin`, holding `patchelf`). `~/.cache/kobo-tc` was built by unpacking the koxtoolchain `kobov4` release into `tc4/`, symlinking its `arm-kobov4-linux-gnueabihf-*` binaries as `tcbin/arm-linux-gnueabihf-*`, and putting a `patchelf` binary in `pbin/`.

`READER_KOBO_VERSION=AAAA.M.N` sets the version shown in « À propos » and sent to reader-hub; without it the build is `dev`. `dist.sh` writes `dist/MANIFEST` (`sha256sum` format, every shipped file): the over-the-air update checks the files against it and keeps, as the user's, any file it does not list.

## Releases (reader-kobo)

`.github/workflows/reader-kobo-release.yml` builds the package on GitHub with the same toolchain (koxtoolchain `2026.08` `kobov4` and Plato's `0.9.45` release, pinned by SHA-256; Rust `1.99.1`; `patchelf` from Ubuntu; MuPDF's sources, used only for the wrapper's headers, fetched by `thirdparty/download.sh` as in a local build), checks it with `tools/release_check.py` (ARM hard-float, GLIBC ≤ 2.18, no `.note.ABI-tag`, needed libraries shipped, version in the binary, `MANIFEST` matching), and publishes `reader-kobo-<version>-kobo.zip` (the contents of `dist/`) and `SHA256SUMS`. reader-hub offers it to the e-readers (board `kobo`).

- Release: tag a commit of `main` with `kobo-AAAA.M.N` (greater than the latest release) and push the tag. The release is published once built. Push one tag at a time: GitHub keeps only one waiting run, and cancels the others.
- Dry run: run the workflow by hand with a version; it builds `main` and leaves a draft release, to delete by hand before tagging that version.
- A pull request touching the build scripts or the workflow builds the package without releasing it (artifact `release`).
- Releases are never edited: a bad release is replaced by the next version.

## Host development

- `tools/dev-env.sh`: builds MuPDF as host static libraries, for `cargo test` and the emulator.
- `tools/emu-start.sh`: starts the emulator; `tools/emu` drives it.
