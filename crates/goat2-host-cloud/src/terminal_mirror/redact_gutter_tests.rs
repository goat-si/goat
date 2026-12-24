//! Secrets behind what a program puts before every row: quotes, comments, lists, diffs, line numbers.

use super::redact::*;
use super::redact_tests::*;

#[test]
fn a_secret_under_a_prefix_that_every_row_repeats_is_hidden() {
    let token = [
        "eyJ",
        "bHB8zwZruma5fhbGciOiJIUzI1NiJ9",
        ".eyJ",
        &"FiTLtwHmChZdq7".repeat(9),
        ".9f4Ilud6dOStcpInq3kW8vB2xR5",
    ]
    .concat();
    let known = "Tm9-harbor-Violet-0042-meadow-Copper-9981-stone-Bridge-winter-kettle";
    let redactor = MirrorRedactor::new([known]);
    for prefix in ["> ", "> > ", "# ", "+ ", "- ", "// ", "• ", "│ > "] {
        for secret in [&token, &key(), known] {
            for width in [18, 40, 78] {
                let text = format!("the key is {secret} and so on");
                let rows: Vec<String> = text
                    .as_bytes()
                    .chunks(width)
                    .map(|row| format!("{prefix}{}", String::from_utf8_lossy(row)))
                    .collect();
                let text = format!("{prefix}From the notes:\n{}\n", rows.join("\n"));
                for shown in [redactor.screen(&text), redactor.growing(&text)] {
                    let shown = shown
                        .text
                        .replace(['\n', ' ', '>', '#', '+', '-', '/', '•', '│'], "");
                    assert_hidden(&shown, &secret.replace('-', ""), 10);
                }
            }
        }
    }
    let quote = "> some words\n>\n> - and more\n# of them";
    assert_eq!(screen(quote).text, quote);
}

#[test]
fn a_key_with_an_empty_row_before_its_data_is_hidden_without_its_end() {
    let rows = key_rows(3);
    for (label, header) in [
        ("PGP PRIVATE KEY BLOCK", ""),
        ("PGP PRIVATE KEY BLOCK", "Version: Example 1\n"),
        (
            "RSA PRIVATE KEY",
            "Proc-Type: 4,ENCRYPTED\nDEK-Info: AES-256-CBC,00FF\n",
        ),
    ] {
        for count in 1..=3 {
            let begin = ["-----BEGIN ", label, "-----"].concat();
            let data = rows[..count].join("\n");
            let text = format!("$ head key\n{begin}\n{header}\n{data}\n\nand more");
            let shown = screen(&text);
            assert_eq!(shown.text, format!("$ head key\n{HIDDEN}\n\nand more"));
        }
    }
}

#[test]
fn key_rows_with_two_line_numbers_are_hidden() {
    let rows: Vec<String> = key_rows(6)
        .iter()
        .enumerate()
        .map(|(n, row)| format!("  {}  {} + {row}", n + 11, n + 12))
        .collect();
    let text = rows.join("\n") + "\n";
    assert_eq!(screen(&text).text.trim_end(), HIDDEN);
    assert_eq!(MirrorRedactor::default().growing(&text).text, "");
}

#[test]
fn a_second_shape_inside_a_long_token_does_not_show_its_start() {
    // The part after the hyphen looks like a token of its own, and it is broken as well.
    let token = [
        "eyJ",
        "aK6hcqfCUG8ftsrA6sOa963eFgAJDSUr",
        ".eyJ",
        &"IH0oP3FGBa".repeat(48),
        "-hf",
        "_glmXzApQO3dXFwYLBOp9wRrkDlyvX3",
        &"AMEeWK0P54".repeat(8),
        ".agxJ3eRefO5vRmfbh6NMNv8C1",
    ]
    .concat();
    for width in 40..60 {
        for prefix in ["", "- "] {
            let rows = broken(&token, width, prefix, "");
            let shown = screen(&format!("{prefix}to a cargo\n{rows}\n"));
            assert_hidden(&shown.text, &token, 10);
        }
    }
}

#[test]
fn a_secret_in_a_diff_whose_marks_touch_the_text_is_hidden() {
    let token = [
        "eyJ",
        "t220sbHB8zwZruma5fhbGciOiJIUzI1NiJ9",
        ".eyJ",
        &"stS2JzgeFiTLtwHmChZd".repeat(7),
        ".n7yLm56Dx3A69f4Ilud6dOStcpInq",
    ]
    .concat();
    let known = "Tm9-harbor-Violet-0042-meadow-Copper-9981-stone-Bridge";
    let redactor = MirrorRedactor::new([known]);
    for (first, below) in [
        ("  2 +", "    +"),
        ("  2 -", "    -"),
        (">", ">"),
        ("-", "-"),
        ("+", "+"),
        (">>", ">>"),
    ] {
        for name in [
            "",
            "SERVICE_LINK=",
            "const db = createClient(url, \"",
            "token: ",
        ] {
            for secret in [&token, &key(), known] {
                for width in [26, 40, 75, 400] {
                    let text = format!("{name}{secret}");
                    let rows: Vec<&str> = text
                        .as_bytes()
                        .chunks(width)
                        .map(|row| std::str::from_utf8(row).unwrap())
                        .collect();
                    let text = format!("{first}{}\n", rows.join(&format!("\n{below}")));
                    for shown in [redactor.screen(&text), redactor.growing(&text)] {
                        let shown = shown.text.replace(['\n', ' ', '>', '+', '-'], "");
                        assert_hidden(&shown, &secret.replace('-', ""), 10);
                    }
                }
            }
        }
    }
    let diff = "  2 -let a = 1;\n  2 +let a = 2;\n    +let b = 3;\n-p\n-x --token";
    assert_eq!(screen(diff).text, diff);
    // The mark belongs to the flag that names the value.
    assert!(
        !screen("-token plumorchard\n-x")
            .text
            .contains("plumorchard")
    );
}

#[test]
fn a_known_value_with_marks_in_it_is_hidden_in_every_layout() {
    let value = "tulip + Zx9 + h77 + ab1";
    let shown = MirrorRedactor::new([value]).screen("say tulip + Zx9 \n+ h77 + ab1 now");
    assert_eq!(shown.text, format!("say {HIDDEN} now"));
    let value = "- plum one\n- kiwi two\n- fig three";
    let shown =
        MirrorRedactor::new([value]).screen("│ - plum one  │\n│ - kiwi two  │\n│ - fig three │\n");
    for part in ["plum", "kiwi", "three"] {
        assert!(!shown.text.contains(part), "{}", shown.text);
    }
}

#[test]
fn rows_that_start_with_a_hyphen_of_the_secret_are_not_a_gutter() {
    let tail = "Sl33LA2XiSIEtWNvq19nVo7g7BiJ8lgxyRjobYKTKiL3IkDj";
    let shown = screen(&format!("the key is {}\n-ant-api03-MH\n-{tail} and", "sk"));
    assert_hidden(&shown.text, tail, 8);
    let shown = screen(&format!(
        "2 +the key is {}\n  +-ant-api03-MH\n  +-{tail} and",
        "sk"
    ));
    assert_hidden(&shown.text, tail, 8);
    // A shell goes on after a backslash.
    let value = "plum-Zx9-orchard-h77-violet";
    let shown = MirrorRedactor::new([value]).screen("say plum-Zx9-or\\\nchard-h7\\\n7-violet now");
    assert_eq!(shown.text, format!("say {HIDDEN} now"));
}

#[test]
fn a_flag_between_other_flags_still_names_its_value() {
    for flag in ["--api-key", "-token", "--password"] {
        for gutter in ["", "│ ", "> ", "# ", "+", "  "] {
            let command = [
                "deploy --service web",
                "--region eu-central-1",
                flag,
                "plumorchardvioletmeadowhar",
                "--yes",
            ]
            .map(|row| format!("{gutter}{row}"))
            .join("\n");
            let shown = view(&approval(Some(&command)));
            assert!(!shown.command.unwrap().contains("plumorchard"));
            assert_eq!(shown.approve_hidden, Some(ApproveHidden::Redacted));
        }
    }
}

#[test]
fn a_secret_on_one_line_of_a_diff_is_hidden_when_the_terminal_wraps_it() {
    let token = [
        "eyJ",
        &"t220sbHB8z".repeat(4),
        ".eyJ",
        &"stS2JzgeFi".repeat(9),
        ".n7yLm56Dx3A69f4Il",
    ]
    .concat();
    let google = ["AI", "za", &"Sy4tR9yL2c".repeat(4)].concat();
    for mark in ["-", "+", ">", "> -", "2 -"] {
        for secret in [&token, &key(), &google] {
            for width in [12, 20, 33, 80] {
                let line = format!("{mark}{secret}");
                let rows: Vec<&str> = line
                    .as_bytes()
                    .chunks(width)
                    .map(|row| std::str::from_utf8(row).unwrap())
                    .collect();
                let text = format!("@@ -1 +1 @@\n{}\n+x\n", rows.join("\n"));
                assert_hidden(&screen(&text).text, secret, 10);
                assert_hidden(&MirrorRedactor::default().growing(&text).text, secret, 10);
            }
        }
    }
}

#[test]
fn a_flag_on_a_line_of_a_diff_names_its_value() {
    for mark in ["-", "+", "> -", "12 -", "12 13 +"] {
        let shown = screen(&format!("{mark}--token plumorchardviolet\n"));
        assert!(!shown.text.contains("plum"), "{}", shown.text);
    }
}

#[test]
fn a_name_that_is_broken_itself_names_the_value_below_it() {
    for (name, rest) in [
        ("--t", "oken"),
        ("path/to/file:12:--tok", "en"),
        ("Beare", "r"),
        ("--pass", "word"),
    ] {
        let shown = screen(&format!(
            "{name}\n{rest}\nelVbiaGlw2FgJg1B65n\ns3Lport9xQ and more"
        ));
        assert!(
            !shown.text.contains("elVbia") && !shown.text.contains("s3Lport"),
            "{}",
            shown.text
        );
        assert!(shown.text.ends_with("and more"));
    }
}

#[test]
fn a_key_in_json_is_hidden_wherever_the_terminal_wraps_it() {
    let rows = key_rows(8);
    let begin = ["{\"private_key\": \"-----BEGIN ", "PRIVATE KEY-----"].concat();
    let end = ["-----END ", "PRIVATE KEY-----\\n\", \"id\": 1}"].concat();
    let data = rows.join("\\n");
    for line in [
        format!("{begin}\\n{data}\\n{end}"),
        format!("{data}\\n{end}"),
        format!("{begin}\\n{data}"),
        data.clone(),
    ] {
        for gutter in ["", "> ", ">>", "│ "] {
            for width in 30..100 {
                let wrapped = broken(&line, width, gutter, "");
                let shown = screen(&wrapped).text.replace(['\n', '>', '│', ' '], "");
                for row in &rows {
                    assert_hidden(&shown, row, 12);
                }
            }
        }
    }
}

#[test]
fn marks_of_a_secret_after_a_gutter_stay_a_part_of_it() {
    let shown =
        screen(">>go to postgres:\n>>//admin:pmucXk2Yi4QfO\n>>RWhRDWEtymr@db.exa\n>>mple/app now");
    assert!(!shown.text.contains("pmucXk") && !shown.text.contains("RWhRDW"));
    let key = ["AI", "zaU8sJyri2MBoCe7oJolfzSf7ISCBzHVZf8n12"].concat();
    let shown = screen(&format!(
        "12 {}\n   {}\n   - and more",
        &key[..19],
        &key[19..38]
    ));
    assert_hidden(&shown.text, &key[..38], 10);
}

#[test]
fn a_number_under_a_secret_name_after_a_mark_is_no_problem() {
    for mark in ["+ ", "- ", "+", "• "] {
        assert!(
            screen(&format!("{mark}\"max_tokens\": 5,"))
                .text
                .starts_with(mark)
        );
    }
}

#[test]
fn the_quote_after_a_hidden_value_does_not_open_another_one() {
    let slack = ["xo", "xb-1234567890-abcdefghij"].concat();
    let text =
        format!("- a\n+    v == \"Bearer {slack}\")\n     }};\n     log.push(api, \"x\");\n-b");
    assert_eq!(screen(&text).text, text.replace(&slack, HIDDEN));
}
