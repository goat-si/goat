//! L1 prompt slots inject a repeated fact once (Memory v2 dedupe quality).

use std::fs;
use std::path::Path;

use goat2_memory::context::{L1ContextV2Options, build_l1_context_v2, shared_l1_slot_occupancy};
use tempfile::TempDir;

fn write(root: &Path, rel: &str, content: &str) {
    fs::write(root.join(rel), content).expect("write test file");
}

#[test]
fn repeated_slot_lines_are_injected_once_and_free_their_budget() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let filler = "- Prefers Rust for host code and concise answers in Korean.";
    let mut user = String::from("# User\n\n## Current\n");
    for _ in 0..60 {
        user.push_str(filler);
        user.push('\n');
        user.push_str("-   Prefers Rust for host code and   concise answers in Korean.\n");
    }
    user.push_str("- TAIL_FACT: lives in Seoul.\n");
    user.push_str("\n| a | b |\n|---|---|\n| 1 | 2 |\n\n| c | d |\n|---|---|\n| 3 | 4 |\n");
    user.push_str("\n## History\n");
    user.push_str(filler);
    user.push_str("\n- Older history fact.\n");
    write(root, "USER.md", &user);

    let res = build_l1_context_v2(root, &L1ContextV2Options::default())
        .unwrap()
        .unwrap();
    assert_eq!(
        res.rendered.matches("Prefers Rust for host code").count(),
        1
    );
    assert!(res.rendered.contains("TAIL_FACT: lives in Seoul."));
    assert!(res.rendered.contains("- Older history fact."));
    assert_eq!(res.rendered.matches("|---|---|").count(), 2);
    let user_slot = res.slots.iter().find(|s| s.slot == "user").unwrap();
    assert_eq!(user_slot.truncated_chars, 0);

    let occupancy = shared_l1_slot_occupancy(root);
    let user_occ = occupancy.iter().find(|o| o.path == "USER.md").unwrap();
    assert!(
        user_occ.filtered_chars > user_occ.chars_budget,
        "on-disk duplicates still count as pressure so a dream cleans them"
    );
}

#[test]
fn a_line_repeated_in_history_and_current_is_kept_under_current() {
    let dir = TempDir::new().unwrap();
    write(
        dir.path(),
        "USER.md",
        "# User\n\n## History\n- Works from Seoul.\n- Older fact.\n\n## Current\n- Works from Seoul.\n",
    );
    let res = build_l1_context_v2(dir.path(), &L1ContextV2Options::default())
        .unwrap()
        .unwrap();
    assert_eq!(res.rendered.matches("Works from Seoul.").count(), 1);
    let current = res.rendered.rsplit("\n## Current\n").next().unwrap();
    assert!(current.contains("- Works from Seoul."));
    assert!(res.rendered.contains("- Older fact."));
}
