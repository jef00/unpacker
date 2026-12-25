# Changelog

The release workflow publishes the section matching the pushed tag as the
release notes, so keep one `## [x.y.z]` heading per version.

## [Unreleased]

## [0.1.5] - 2026-12-25

### Changed

- Updated the libraries: `rars` 0.13.6, `sevenz-rust2` 0.29, `zip` 9.10.1,
  `zstd` 0.14.6 and `tar` 0.4.47, plus smaller updates.
- `zip` now uses the same `lzma-rust2` as the rest, so that library is
  compiled once instead of twice.

### Fixed

- Password-protected ZIPs are always checked for tampering, also when a
  file is read exactly to its end (fixed in `zip`).
- 7z archives with hidden file names: a wrong password is recognised as
  one in more cases (fixed in `sevenz-rust2`).
- RAR: several fixes in `rars` for damaged archives, wrong passwords and
  links that point outside the output folder.

## [0.1.4] - 2026-12-08

### Changed

- Updated the libraries: `sevenz-rust2` 0.27 (fixes crafted 7z archives that
  could make reading the header hang), `lzma-rust2` 0.26 (stricter LZMA2
  checks), `windows-sys` 0.101, `zip` 9.9 and `zstd` 1.6.0, plus smaller
  updates.
- `rars` 0.13.3: RAR files packed in RAR5's "RAR 4 compatible" mode now
  unpack correctly, and RAR5 sets unpack faster on multi-core PCs.

### Fixed

- The 🗑 icon is back before "Deleted the archive files.", now drawn at
  full width so it no longer covers the first letter.

## [0.1.3] - 2026-12-02

### Changed

- **RAR is now unpacked in pure Rust** (`rars`) instead of RarLab's UnRAR
  (C++). Tested on RAR5 and RAR4 sets, `.partN.rar` and `.rar`/`.r00`
  names, passwords and hidden file names. No C++ compiler needed to build.
- File sizes are labelled `MiB`, matching the progress bar.
- "Deleted the archive files." no longer starts with a 🗑 icon, which
  Windows Terminal drew over the first letter.

## [0.1.2] - 2026-11-18

### Added

- **Windows' "downloaded from the internet" warning is kept.** Files
  unpacked from a downloaded archive now get the archive's Mark of the Web,
  like WinRAR and 7-Zip do. A fake `movie.mkv.exe` gets the SmartScreen
  warning before it runs, and Word/Excel files open in Protected View.
  On macOS the quarantine tag is copied the same way. Videos play exactly
  as before.

## [0.1.1] - 2026-11-18

### Fixed

- **Progress bar for RAR archives on Windows.** For large files it jumped
  to 100% straight away ("0s left") and then sat there until the file was
  done, because Windows reserves a file's full size before it's written.
  It now follows the data actually unpacked, so speed and time left are
  real.

### Changed

- **RAR engine updated to UnRAR 7.23** (was 7.01 from 2024), the same
  version as WinRAR 7.23. It brings two years of RARLAB fixes, including
  the 2025 security fixes for crafted archives.

Same downloads as before: `unpacker-windows-x64.exe`, `unpacker-macos-arm64`,
`unpacker-linux-x64`.

## [0.1.0] - 2026-11-18

First release. Drag any part of an archive onto the program and get your
files out: it finds the other parts, asks for a password if needed, and
unpacks next to the archive. Or put it next to your downloads and
double-click it to unpack everything in that folder.

### Downloads

| You have | Download |
|----------|----------|
| Windows (64-bit) | `unpacker-windows-x64.exe` |
| Mac with Apple silicon (M1 or newer) | `unpacker-macos-arm64` |
| Linux (64-bit, any distribution) | `unpacker-linux-x64` |

No installation needed. On Windows, SmartScreen may say "Windows protected
your PC" because the program isn't signed yet: click **More info → Run
anyway**. On Mac and Linux, make the file executable first
(`chmod +x unpacker-…`). `SHA256SUMS` lets you verify a download.

### Formats

- **RAR** (RAR4 and RAR5): `.part1.rar` sets, old-style `.rar` + `.r00`
  sets, and `.rar.001` splits. Passwords, also with encrypted file lists.
- **7z**: single files and `.7z.001` splits. Passwords, also with encrypted
  file lists.
- **ZIP**: single files, `.zip.001` splits and spanned `.z01` sets.
  AES and classic ZIP passwords.
- **tar**: `.tar`, `.tar.gz`/`.tgz`, `.tar.bz2`, `.tar.xz`, `.tar.zst`, also
  split into `.001` parts.

### What you can count on

- Drop any part; missing parts are named: `Part "movie.part3.rar" is missing`.
- No pointless folders: one file comes out next to the archive, and one
  top-level folder isn't nested twice.
- Nothing is ever written outside the target folder, existing files are
  never overwritten, and a failed file never stays behind half-written.
- When everything came out fine, it offers to delete the archive files
  (permanently; Enter means yes). If anything was skipped, they're kept.
- A progress bar with speed and time left. `--help` lists the options for
  scripts (`--keep`, `--delete`).
