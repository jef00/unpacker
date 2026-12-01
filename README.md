# unpacker

Drop archive parts on it, get your files out. One `.exe`, no install.

Made for people who download multi-part video archives (e.g. from Telegram)
and just want the video: drag *any* part onto the program, and it finds the
rest, asks for a password if needed, and unpacks next to the archive.

## Download

Always the newest version (links you can share):

- **Windows:** [unpacker-windows-x64.exe](https://github.com/jef00/unpacker/releases/latest/download/unpacker-windows-x64.exe)
- **Mac (Apple silicon):** [unpacker-macos-arm64](https://github.com/jef00/unpacker/releases/latest/download/unpacker-macos-arm64)
- **Linux (64-bit):** [unpacker-linux-x64](https://github.com/jef00/unpacker/releases/latest/download/unpacker-linux-x64)

Or pick a version on the [releases page](https://github.com/jef00/unpacker/releases).
Releases are built by CI: bump the version in `Cargo.toml`, add a
`CHANGELOG.md` section, then **Actions → CI → Run workflow** (or push a
`v<version>` tag).

## Using it

Drag any part of an archive onto the program. Or don't drag anything: put
the program next to the archives and double-click it. It unpacks every
archive in its own folder. (From a terminal, `unpacker` with no arguments
uses the folder you're in.)

While it works you see a progress bar with speed and time left. When every
file came out fine, it asks `Delete the 12 archive files permanently? [Y/n]`;
Enter means yes. Deleting is **permanent** (no Recycle Bin / Trash), so
answer `n` if you want to keep them. If anything was skipped, the archives
are always kept and you aren't asked. Without a console to answer on,
they're kept too.

For scripts: `--delete` deletes the archive files permanently without
asking; `--keep` keeps them. `--help` lists all
options; an unknown option (say, a typo like `--delet`) stops with an error
instead of being taken for a file name.

The last line per archive says what really happened: `✓ Extracted to …`,
with the number of skipped files if any, or `• Nothing extracted` when
everything was skipped (for example because it was already there).

## What it handles

| Format | Single | Multi-part                                        | Passwords                 |
|--------|--------|---------------------------------------------------|---------------------------|
| RAR    | ✅ RAR4/RAR5 | `.part1.rar`… · `.rar`+`.r00`… · `.rar.001`… | ✅ incl. encrypted headers |
| 7z     | ✅      | `.7z.001`, `.7z.002`, …                           | ✅ incl. encrypted headers |
| ZIP    | ✅      | `.zip.001`… · spanned `.z01`, `.z02`, …, `.zip`   | ✅ AES and ZipCrypto       |
| tar    | ✅ `.tar`, `.tar.gz`/`.tgz`, `.tar.bz2`, `.tar.xz`, `.tar.zst` | `.tar.001`, `.tar.gz.001`, … | — (tar has none) |

Tar archives: regular files and folders are extracted; symbolic links, hard
links and device files are skipped (with a warning, so the archive is kept).
Tar has no checksums on its contents, so a cut-off archive is caught by its
missing end marker instead: a split `.tar` with its last part missing is an
error, not a silently incomplete result. A lone `.gz`/`.xz` that isn't a tar
(say `notes.txt.gz`) is refused, and double-click mode leaves such files
alone.

Drop any part; the first one is found automatically. Missing parts are
reported by name: `Part "movie.part3.rar" is missing.`

No pointless folders:

- **One file** in the archive (even inside folders): it goes straight next
  to the archive. `movie.part1.rar` → `movie.mkv`.
- **One folder** holding everything: you get `movie/…`, not `movie/Movie/…`.
- **Anything else**: a folder named after the archive, `movie/`, with the
  archive's own structure inside.

An existing file is never overwritten, also not next to the archive.

On Windows, a drag-and-drop or double-click launch ends with "Press Enter
to close…" so you can read the result. Run from cmd, PowerShell or a script,
it exits straight away (no hanging batch jobs).

## Guarantees

- **Never writes outside the output folder.** Entry names are sanitised
  (`../`, absolute paths, drive letters, Windows-reserved names) and
  symbolic links are never extracted. Tested against a real malicious RAR.
- **Never leaves a half-written file.** Data goes to `*.unpacker-tmp` and
  is renamed only after it's complete and checksum-verified.
- **Never overwrites your files** unless asked (`Overwrite::Replace`).
- **Keeps Windows' download warning.** Files from a downloaded archive get
  its Mark of the Web (macOS: quarantine tag), like WinRAR and 7-Zip do.
  A fake `movie.mkv.exe` still triggers SmartScreen, and Office documents
  open in Protected View.
- **Retrying with another password is always safe.** See the password
  contract on `Extractor::extract` for exactly when each error can occur.

## Architecture

```
main.rs          thin UI: args → discover → open → extract → report
discovery.rs     filenames → VolumeSet               (pure, heavily tested)
detect.rs        magic bytes → Format
multi_reader.rs  many files → one Read + Seek        (splits)
safety.rs        untrusted entry name → safe relative path
origin.rs        Mark of the Web / quarantine tag, copied to unpacked files
pack.rs          --pack: files/folders → RAR parts (rars writer)
backend/
  mod.rs         Extractor trait, open(), password contract
  output.rs      plan_entry → TempPath → commit      (the only writer)
  zip.rs         `zip` crate, via MultiReader
  zip_spanned.rs spanned .z01 sets → rewritten single-disk view (ZIP64-aware)
  sevenz.rs      `sevenz-rust2`, via MultiReader
  rar.rs         `rars` (pure Rust): extract, test, repair from recovery record
  tar.rs         `tar` + gzip/bzip2/xz/zstd decoders, via MultiReader
```

Rules of the road:

- Discovery stays pure. New naming quirk? Add a test first.
- Every file written goes through `backend/output.rs`. Never write directly.
- No `unwrap`/`expect`/`panic` outside tests (enforced by clippy).
- Errors are user-facing: say what's wrong and what to do.

## Testing

```sh
cargo test             # 162 tests on Linux, a few more on Windows/macOS
cargo test --release   # same suite, optimised (what ships)
```

Most backend tests run against **real archives made by WinRAR, 7-Zip,
Info-ZIP and GNU tar** (`tests/fixtures/`, sources and licences in its README), with
expected checksums from independent tools (`rarfile`, `py7zr`). Several
tests run the actual binary, including typing passwords on stdin.

## Build

```sh
cargo build --release   # → target/release/unpacker(.exe), ~6 MB
```

- Needs Rust 1.93+ and nothing else: all formats, RAR included, are pure
  Rust (`rars`), so no C++ compiler.
- The Windows build links the C/C++ runtime statically
  (`.cargo/config.toml`), so the `.exe` runs on a clean Windows install.
- The Linux release binary is fully static (musl), so it runs on any 64-bit
  Linux, old distros and NAS boxes included. CI builds it in Alpine; to do
  the same locally:

  ```sh
  docker run --rm -v "$PWD":/src -w /src rust:1-alpine \
    sh -c 'apk add --no-cache musl-dev && cargo build --release'
  ```

CI uploads each binary as a plain file, no zip: `unpacker-windows-x64.exe`,
`unpacker-macos-arm64` and `unpacker-linux-x64`. (On macOS and Linux, run
`chmod +x` on it after downloading.)

## Packing, listing, testing, repairing

Besides unpacking, `unpacker` does everything `rars` can:

```sh
unpacker --pack [OPTIONS] <file or folder>...   # make RAR archives
unpacker --list   <any part>...                 # what's inside
unpacker --test   <any part>...                 # check every file (RAR only)
unpacker --repair <any part>...                 # fix damage from the recovery record
```

Packing defaults to what Telegram uploads need: store-only RAR 5 next to
the input, split into `name.part01.rar`, `name.part02.rar`, … of 3995 MiB
(just under Telegram's 4000 MiB); smaller than one part gives one
`name.rar`. A file's archive drops its extension, like WinRAR. Options:

| Option | |
|---|---|
| `--size MB` | part size in MiB |
| `--level N` | compression 0–5 (0 = none, the default) |
| `--solid` | compress files together (needs a level) |
| `--password[=PW]` | encrypt; asks twice unless given |
| `--hide-names` | with a password: hide the file names too |
| `--recovery N` | N% recovery record, for `--repair` |
| `--comment TEXT` | archive comment |
| `--format F` | `rar5` (default), `rar7` (WinRAR 7+), `rar4` (old; ≤ 1 GB when split) |
| `--exclude NAME` | leave out files/folders with this name, at any depth; `*` and `?` wildcards, case-insensitive; repeatable (our own addition: rars has no exclude) |
| `--delete` | delete what was packed once its archive is complete; excluded files stay |

It never overwrites an existing archive. `--repair` writes each repaired
part to a temporary file and only then replaces the damaged one.
`--password=PW` also works for unpacking, `--list`, `--test` and `--repair`.
Drag-and-drop packing works through a shortcut to `unpacker.exe --pack`.

## Licences

Own code: MIT. RAR support comes from `rars` (Apache-2.0), an independent
Rust implementation; no RarLab UnRAR source is included.

## Ideas / not done yet

- GUI window instead of a console.
