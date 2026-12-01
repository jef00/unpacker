//! The program as users run it: double-click (no files), and what happens to
//! the archive files afterwards.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::fs;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use common::*;

const RAR_VOLS: &[&str] = &[
    "rar/rar5-vols.part1.rar",
    "rar/rar5-vols.part2.rar",
    "rar/rar5-vols.part3.rar",
];
const SEVENZ_SPLIT: &[&str] = &["7z/archive.7z.001", "7z/archive.7z.002"];

/// Runs the program in `dir` with `args`, with no console to answer on.
fn run_in(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_unpacker"))
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn exists(dir: &Path, names: &[&str]) -> Vec<bool> {
    names
        .iter()
        .map(|n| dir.join(Path::new(n).file_name().unwrap()).exists())
        .collect()
}

#[test]
fn no_files_unpacks_every_archive_in_the_folder() {
    let all: Vec<&str> = RAR_VOLS.iter().chain(SEVENZ_SPLIT).copied().collect();
    let tmp = copy_fixtures(&all);
    fs::write(tmp.path().join("movie.mkv"), "not an archive").unwrap();

    let output = run_in(tmp.path(), &["--keep"]);
    let out = stdout(&output);
    assert!(output.status.success(), "{out}");
    assert!(out.contains("Found 2 archive(s)"), "{out}");
    assert_eq!(out.matches("✓ Extracted").count(), 2, "{out}");
    assert!(tmp.path().join("rar5-vols/bigfile.txt").exists(), "{out}");
    assert!(tmp.path().join("archive").is_dir(), "{out}");
    // --keep: everything is still there.
    assert!(exists(tmp.path(), &all).iter().all(|&e| e));
}

#[test]
fn no_archives_says_how_to_use_it() {
    let tmp = tempfile::TempDir::new().unwrap();
    fs::write(tmp.path().join("movie.mkv"), "x").unwrap();
    let output = run_in(tmp.path(), &[]);
    assert!(output.status.success());
    assert!(stdout(&output).contains("No archives found"));
}

#[test]
fn delete_removes_all_parts_permanently() {
    let tmp = copy_fixtures(RAR_VOLS);
    let output = run_in(tmp.path(), &["--delete", "rar5-vols.part2.rar"]);
    let out = stdout(&output);
    assert!(output.status.success(), "{out}");
    assert!(out.contains("Deleted the 3 archive files"), "{out}");
    assert_eq!(exists(tmp.path(), RAR_VOLS), [false; 3]);
    assert!(tmp.path().join("rar5-vols/bigfile.txt").exists());
}

#[test]
fn archives_are_kept_when_a_file_was_skipped() {
    let tmp = copy_fixtures(RAR_VOLS);
    // A file of ours is in the way, so not everything gets unpacked.
    fs::create_dir(tmp.path().join("rar5-vols")).unwrap();
    fs::write(tmp.path().join("rar5-vols/smallfile.txt"), "mine").unwrap();

    let output = run_in(tmp.path(), &["--delete", "rar5-vols.part1.rar"]);
    let out = stdout(&output);
    assert!(output.status.success(), "{out}");
    assert!(out.contains("archive files are kept"), "{out}");
    assert_eq!(exists(tmp.path(), RAR_VOLS), [true; 3]);
    assert_eq!(read(tmp.path().join("rar5-vols/smallfile.txt")), "mine");
}

#[test]
fn without_a_console_nobody_is_asked_and_archives_stay() {
    let tmp = copy_fixtures(SEVENZ_SPLIT);
    let output = run_in(tmp.path(), &["archive.7z.001"]);
    let out = stdout(&output);
    assert!(output.status.success(), "{out}");
    assert!(
        !out.contains("Delete"),
        "nobody to ask, so no question:\n{out}"
    );
    assert_eq!(exists(tmp.path(), SEVENZ_SPLIT), [true; 2]);
}

// ---------------------------------------------------------------------------
// Honest output and argument checking
// ---------------------------------------------------------------------------

#[test]
fn nothing_extracted_is_not_reported_as_extracted() {
    // A single-file archive whose file already sits next to it (here: the
    // user's own, different file).
    let tmp = copy_fixtures(&["7z/umlaut-non_solid.7z"]);
    fs::write(tmp.path().join("täst.txt"), "MINE").unwrap();

    let output = run_in(tmp.path(), &["--delete", "umlaut-non_solid.7z"]);
    let out = stdout(&output);
    assert!(output.status.success(), "{out}");
    assert!(!out.contains("✓ Extracted"), "claims success:\n{out}");
    assert!(out.contains("Nothing extracted: 1 file skipped"), "{out}");
    assert_eq!(read(tmp.path().join("täst.txt")), "MINE");
    assert!(
        tmp.path().join("umlaut-non_solid.7z").exists(),
        "archive kept"
    );
}

#[test]
fn unknown_option_stops_before_doing_anything() {
    let tmp = copy_fixtures(RAR_VOLS);
    // A typo for --delete: must not run as if it weren't there.
    let output = run_in(tmp.path(), &["rar5-vols.part1.rar", "--delet"]);
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        err.contains("unknown option --delet") && err.contains("Usage:"),
        "{err}"
    );
    assert!(!tmp.path().join("rar5-vols").exists(), "nothing unpacked");
}

#[test]
fn help_and_version() {
    let tmp = tempfile::TempDir::new().unwrap();
    let help = run_in(tmp.path(), &["--help"]);
    assert!(help.status.success());
    assert!(stdout(&help).contains("--delete"));
    let version = run_in(tmp.path(), &["--version"]);
    assert!(stdout(&version).starts_with("unpacker "));
}

#[test]
fn missing_file_is_named_without_pretending_to_start() {
    let tmp = tempfile::TempDir::new().unwrap();
    let output = run_in(tmp.path(), &["nope.rar"]);
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1));
    assert!(err.contains("nope.rar: file not found"), "{err}");
    assert!(!stdout(&output).contains("→"), "{}", stdout(&output));
}

// ---------------------------------------------------------------------------
// --pack
// ---------------------------------------------------------------------------

/// 3 MiB of varied bytes, so a 1 MiB part size makes a real multi-part set.
fn video_bytes() -> Vec<u8> {
    let mut x: u32 = 12345;
    (0..3 * 1024 * 1024)
        .map(|_| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (x >> 16) as u8
        })
        .collect()
}

#[test]
fn pack_then_unpack_gives_the_same_files_back() {
    let tmp = tempfile::TempDir::new().unwrap();
    let video = video_bytes();
    fs::write(tmp.path().join("Movie (2024).mkv"), &video).unwrap();
    fs::create_dir_all(tmp.path().join("Show/S01")).unwrap();
    fs::create_dir_all(tmp.path().join("Show/empty")).unwrap();
    fs::write(tmp.path().join("Show/S01/e01.srt"), "hello").unwrap();

    let output = run_in(
        tmp.path(),
        &[
            "--pack",
            "--size",
            "1",
            "--delete",
            "Movie (2024).mkv",
            "Show",
        ],
    );
    let out = stdout(&output);
    assert!(output.status.success(), "{out}");
    // Split: no extension in the name, like WinRAR. Small: one .rar.
    assert!(tmp.path().join("Movie (2024).part01.rar").exists(), "{out}");
    assert!(tmp.path().join("Movie (2024).part04.rar").exists(), "{out}");
    assert!(tmp.path().join("Show.rar").exists(), "{out}");
    // --delete: the originals are gone.
    assert!(!tmp.path().join("Movie (2024).mkv").exists());
    assert!(!tmp.path().join("Show").exists());

    let output = run_in(
        tmp.path(),
        &["--keep", "Movie (2024).part02.rar", "Show.rar"],
    );
    assert!(output.status.success(), "{}", stdout(&output));
    assert_eq!(
        fs::read(tmp.path().join("Movie (2024).mkv")).unwrap(),
        video
    );
    assert_eq!(read(tmp.path().join("Show/S01/e01.srt")), "hello");
    assert!(tmp.path().join("Show/empty").is_dir());
}

#[test]
fn pack_never_overwrites_an_archive() {
    let tmp = tempfile::TempDir::new().unwrap();
    fs::write(tmp.path().join("a.mkv"), "new").unwrap();
    fs::write(tmp.path().join("a.rar"), "old").unwrap();

    let output = run_in(tmp.path(), &["--pack", "--delete", "a.mkv"]);
    assert!(!output.status.success());
    assert_eq!(read(tmp.path().join("a.rar")), "old");
    assert!(tmp.path().join("a.mkv").exists(), "deleted despite failing");
}

#[test]
fn pack_with_every_option_then_list_test_and_unpack() {
    let tmp = tempfile::TempDir::new().unwrap();
    fs::create_dir_all(tmp.path().join("Docs/sub")).unwrap();
    let text = "alpha beta gamma delta ".repeat(20_000);
    fs::write(tmp.path().join("Docs/a.txt"), &text).unwrap();
    fs::write(tmp.path().join("Docs/sub/b.txt"), "hello").unwrap();

    let output = run_in(
        tmp.path(),
        &[
            "--pack",
            "--level",
            "3",
            "--solid",
            "--password=geheim",
            "--hide-names",
            "--recovery",
            "5",
            "--comment",
            "test",
            "--delete",
            "Docs",
        ],
    );
    assert!(output.status.success(), "{}", stdout(&output));
    let packed = fs::metadata(tmp.path().join("Docs.rar")).unwrap().len();
    assert!(packed < text.len() as u64 / 10, "not compressed: {packed}");

    // Hidden names: even listing needs the password (none can be typed here).
    let output = run_in(tmp.path(), &["--list", "Docs.rar"]);
    assert!(!output.status.success());

    let output = run_in(tmp.path(), &["--list", "--password=geheim", "Docs.rar"]);
    let out = stdout(&output);
    assert!(output.status.success(), "{out}");
    assert!(
        out.contains("Docs/a.txt") && out.contains("2 files"),
        "{out}"
    );

    let output = run_in(tmp.path(), &["--test", "--password=geheim", "Docs.rar"]);
    assert!(
        stdout(&output).contains("All files are intact"),
        "{}",
        stdout(&output)
    );

    let output = run_in(tmp.path(), &["--keep", "--password=geheim", "Docs.rar"]);
    assert!(output.status.success(), "{}", stdout(&output));
    assert_eq!(read(tmp.path().join("Docs/a.txt")), text);
    assert_eq!(read(tmp.path().join("Docs/sub/b.txt")), "hello");
}

#[test]
fn recovery_record_repairs_a_damaged_part() {
    let tmp = tempfile::TempDir::new().unwrap();
    let video = video_bytes();
    fs::write(tmp.path().join("video.mkv"), &video).unwrap();
    let output = run_in(
        tmp.path(),
        &[
            "--pack",
            "--recovery",
            "10",
            "--size",
            "1",
            "--delete",
            "video.mkv",
        ],
    );
    assert!(output.status.success(), "{}", stdout(&output));

    // Damage the middle of part 2.
    let part2 = tmp.path().join("video.part02.rar");
    let mut bytes = fs::read(&part2).unwrap();
    bytes[400_000..402_000].fill(0);
    fs::write(&part2, &bytes).unwrap();

    let output = run_in(tmp.path(), &["--test", "video.part01.rar"]);
    assert!(!output.status.success(), "damage not noticed");

    let output = run_in(tmp.path(), &["--repair", "video.part03.rar"]);
    let out = stdout(&output);
    assert!(output.status.success(), "{out}");
    assert!(out.contains("Repaired video.part02.rar"), "{out}");
    assert!(
        !tree(tmp.path()).iter().any(|f| f.contains("unpacker-tmp")),
        "{:?}",
        tree(tmp.path())
    );

    let output = run_in(tmp.path(), &["--keep", "video.part01.rar"]);
    assert!(output.status.success(), "{}", stdout(&output));
    assert_eq!(fs::read(tmp.path().join("video.mkv")).unwrap(), video);
}

#[test]
fn repair_says_when_there_is_no_recovery_record() {
    let tmp = copy_fixtures(&["rar/rar5-subdirs.rar"]);
    let output = run_in(tmp.path(), &["--repair", "rar5-subdirs.rar"]);
    assert!(!output.status.success());
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(err.contains("no recovery record"), "{err}");
}

#[test]
fn test_is_rar_only_for_now() {
    let tmp = copy_fixtures(&["7z/archive.7z.001", "7z/archive.7z.002"]);
    let output = run_in(tmp.path(), &["--test", "archive.7z.001"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("RAR archives only"));
}

#[test]
fn exclude_leaves_things_out_and_delete_keeps_them() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path().join("backup");
    for sub in ["Downloads/Show", "app/data", "Settings", "empty"] {
        fs::create_dir_all(dir.join(sub)).unwrap();
    }
    fs::write(dir.join("app/config.yaml"), "cfg").unwrap();
    fs::write(dir.join("app/data/state.bin"), "state").unwrap();
    fs::write(dir.join("Settings/site.txt"), "settings").unwrap();
    fs::write(dir.join("Downloads/Show/e01.mkv"), "video").unwrap();
    fs::write(dir.join("Settings/stray.MKV"), "video").unwrap();

    let output = run_in(
        tmp.path(),
        &[
            "--pack",
            "--level",
            "5",
            "--exclude",
            "downloads",
            "--exclude=*.mkv",
            "--delete",
            "backup",
        ],
    );
    assert!(output.status.success(), "{}", stdout(&output));

    // --delete removed what was packed, and only that.
    assert_eq!(tree(&dir), ["Downloads/Show/e01.mkv", "Settings/stray.MKV"]);
    assert!(!dir.join("empty").exists());

    let output = run_in(tmp.path(), &["--list", "backup.rar"]);
    let out = stdout(&output);
    assert!(
        !out.contains("Downloads") && !out.to_lowercase().contains(".mkv"),
        "{out}"
    );

    // Unpack next to the leftovers: the packed files come back.
    fs::rename(&dir, tmp.path().join("leftovers")).unwrap();
    let output = run_in(tmp.path(), &["--keep", "backup.rar"]);
    assert!(output.status.success(), "{}", stdout(&output));
    assert_eq!(
        tree(&dir),
        ["Settings/site.txt", "app/config.yaml", "app/data/state.bin",]
    );
    assert!(dir.join("empty").is_dir());
}
