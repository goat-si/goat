use super::*;
use std::cell::RefCell;

const SECRET: &str = "SECRET-0123456789-abcdefghijklmnop";

fn redact(text: &str) -> String {
    text.replace(SECRET, "[redacted]")
}

fn fit(frame: &mut Value, reads: Vec<(String, String)>) -> (Vec<Value>, Vec<String>) {
    let files = RefCell::new(Vec::new());
    let cut = fit_screen_frame(frame, reads, 2 * INLINE_TEXT_BYTES, &redact, &|text| {
        files.borrow_mut().push(text.to_owned());
        Some(SavedOutput {
            path: format!("{}.txt", files.borrow().len()).into(),
            bytes: text.len(),
            lines: text.lines().count(),
        })
    });
    (cut, files.into_inner())
}

#[test]
fn a_secret_across_either_cut_reaches_neither_the_answer_nor_the_file() {
    let head_cut = INLINE_TEXT_BYTES / 4 * 3;
    let tail_cut = INLINE_TEXT_BYTES - head_cut;
    // Every position of the secret around both cuts, in a text without line ends.
    for step in 0..=SECRET.len() {
        let mut text = "x".repeat(head_cut - step);
        text.push_str(SECRET);
        text.push_str(&"y".repeat(20_000));
        text.push_str(SECRET);
        text.push_str(&"z".repeat(tail_cut - step));
        let mut frame = json!({"value": {"log": text}});
        let (cut, files) = fit(&mut frame, Vec::new());
        let shown = frame["value"]["log"].as_str().unwrap();
        for piece in [shown, files[0].as_str()] {
            assert!(
                !piece.contains("SECRET") && !piece.contains("mnop"),
                "{step}"
            );
        }
        assert!(shown.len() < INLINE_TEXT_BYTES + 100);
        assert_eq!(cut[0]["at"], "value.log");
        assert_eq!(cut[0]["path"], "1.txt");
        assert_eq!(cut[0]["bytes"], files[0].len());
    }
}

#[test]
fn short_values_stay_and_only_named_reads_are_saved() {
    let long = "a row\n".repeat(5_000);
    let mut frame = json!({
        "value": {"text": "short", "observationId": "obs_1", "n": 3},
        "console": ["first", "last"],
        "consoleAll": ["first", SECRET, "last"],
    });
    let (cut, files) = fit(
        &mut frame,
        vec![
            ("obs_1".into(), long.clone()),
            ("obs_2".into(), "never returned".into()),
        ],
    );
    assert_eq!(
        frame,
        json!({"value": {"text": "short", "observationId": "obs_1", "n": 3}, "console": ["first", "last"]})
    );
    assert_eq!(files, vec!["first\n[redacted]\nlast".to_owned(), long]);
    assert_eq!(cut[0]["at"], "console");
    assert_eq!(cut[1]["at"], "observation obs_1");
    assert_eq!(cut[1]["lines"], 5_000);
}

#[test]
fn a_console_kept_in_part_says_so() {
    let mut frame = json!({"console": ["a"], "consoleAll": ["a", "b"], "consoleAllCut": true});
    let (cut, _) = fit(&mut frame, Vec::new());
    assert!(cut[0]["at"].as_str().unwrap().contains("first part"));
    assert_eq!(frame, json!({"console": ["a"]}));
}
