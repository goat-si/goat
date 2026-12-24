use super::*;

fn check(text: &str, head: usize, tail: usize) -> MiddleCut<'_> {
    let cut = cut_middle(text, head, tail).expect("cut");
    assert!(cut.head.len() <= head && cut.tail.len() <= tail);
    assert!(text.starts_with(cut.head) && text.ends_with(cut.tail));
    assert_eq!(cut.original_bytes, text.len());
    assert_eq!(
        cut.head.len() + cut.omitted_bytes + cut.tail.len(),
        text.len(),
        "every byte is kept or counted"
    );
    cut
}

#[test]
fn text_that_fits_is_left_alone() {
    assert_eq!(cut_middle("", 0, 0), None);
    assert_eq!(cut_middle("abcdef", 3, 3), None);
    assert!(cut_middle("abcdefg", 3, 3).is_some());
}

#[test]
fn ascii_keeps_start_and_end() {
    let text = format!("START{}error: exit code 101", "x".repeat(10_000));
    let cut = check(&text, 64, 64);
    assert!(cut.head.starts_with("START"));
    assert!(cut.tail.ends_with("error: exit code 101"));
}

#[test]
fn multibyte_text_is_cut_between_characters_at_every_offset() {
    for text in [
        "한국어 출력".repeat(40),
        "漢字かな".repeat(40),
        "🚀👩‍👩‍👧é".repeat(40),
    ] {
        for size in 0..48 {
            check(&text, size, 47 - size);
        }
    }
}

#[test]
fn lines_stay_whole_when_a_break_is_near() {
    let text: String = (0..1000).map(|n| format!("line {n:04}\n")).collect();
    let cut = check(&text, 400, 400);
    assert!(cut.head.ends_with('\n'));
    assert!(cut.tail.starts_with("line "));
    let kept = cut.head.lines().count() + cut.tail.lines().count();
    assert_eq!(kept + cut.omitted_lines, 1000);
    assert_eq!(cut.original_lines, 1000);
}

#[test]
fn carriage_returns_nul_and_a_last_newline_survive() {
    let text = format!("a\r\n\0{}\r\nlast\n", "z".repeat(500));
    let cut = check(&text, 16, 16);
    assert!(cut.tail.ends_with("\r\nlast\n") || cut.tail.ends_with("last\n"));
}

#[test]
fn the_marker_states_counts_and_the_note() {
    let text = "x".repeat(1000);
    let cut = check(&text, 100, 100);
    let shown = cut.render("Full output: /t/out.log");
    assert!(
        shown.contains("800 bytes (1 lines) omitted of 1000 bytes (1 lines, about 250 tokens)")
    );
    assert!(shown.contains("Full output: /t/out.log"));
}

#[test]
fn a_spill_file_holds_the_exact_bytes_in_private() {
    let thread = tempfile::tempdir().expect("tempdir");
    let payload = "처음\n🚀\r\n\0끝\n".repeat(5000);
    let path = write_spill(thread.path(), "mcp-1.json", payload.as_bytes()).expect("written");
    assert_eq!(path, thread.path().join("scratch/tool-output/mcp-1.json"));
    assert_eq!(fs::read(&path).expect("read"), payload.as_bytes());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &Path| fs::metadata(p).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().expect("folder")), 0o700);
    }
}

#[test]
fn a_removed_thread_folder_is_not_made_again() {
    let root = tempfile::tempdir().expect("tempdir");
    let gone = root.path().join("thr_gone");
    assert!(write_spill(&gone, "a.log", b"x").is_err());
    assert!(!gone.exists());
}

#[test]
fn bad_names_and_oversized_output_are_refused() {
    let thread = tempfile::tempdir().expect("tempdir");
    for name in ["", "../a", "a/b", ".hidden", "a b", "a\\b"] {
        assert!(write_spill(thread.path(), name, b"x").is_err(), "{name:?}");
    }
    let big = vec![b'x'; MAX_SPILL_FILE_BYTES + 1];
    assert!(write_spill(thread.path(), "big.log", &big).is_err());
}

#[cfg(unix)]
#[test]
fn a_symlink_on_the_way_is_refused() {
    let thread = tempfile::tempdir().expect("tempdir");
    let elsewhere = tempfile::tempdir().expect("tempdir");
    std::os::unix::fs::symlink(elsewhere.path(), thread.path().join("scratch")).expect("link");
    assert!(write_spill(thread.path(), "a.log", b"x").is_err());
    assert_eq!(fs::read_dir(elsewhere.path()).expect("list").count(), 0);
}

fn aged(dir: &Path, name: &str, len: u64, age_secs: u64) {
    let file = fs::File::create(dir.join(name)).expect("file");
    file.set_len(len).expect("length");
    let at = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 - age_secs);
    file.set_modified(at).expect("time");
}

#[test]
fn the_oldest_files_go_first_and_the_new_one_stays() {
    let thread = tempfile::tempdir().expect("tempdir");
    let dir = thread.path().join("scratch/tool-output");
    fs::create_dir_all(&dir).expect("folder");
    for n in 0..40u64 {
        aged(&dir, &format!("old-{n:02}.log"), 1, n);
    }
    aged(&dir, ".spill-crashed", 1, 0);
    write_spill(thread.path(), "new.log", b"new").expect("written");
    let count = fs::read_dir(&dir).expect("list").count();
    assert_eq!(count, MAX_SPILL_FILES);
    assert!(dir.join("new.log").exists() && dir.join("old-00.log").exists());
    assert!(!dir.join("old-39.log").exists() && !dir.join(".spill-crashed").exists());

    aged(&dir, "huge.log", MAX_SPILL_TOTAL_BYTES, 9_999);
    write_spill(thread.path(), "newer.log", b"newer").expect("written");
    assert!(!dir.join("huge.log").exists() && dir.join("newer.log").exists());
}
