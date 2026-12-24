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
            for width in (30..100).step_by(3) {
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

#[test]
fn a_hidden_value_does_not_take_away_the_name_of_the_next_one() {
    let (a, b) = ("Zt4Rb8WnKq7Lm2Vx9", "Pf5Jv0XeHs3Dq6Yc1");
    for text in [
        format!("deploy --token {a} \\\n  --password {b} \\\n  --yes"),
        format!(
            "deploy --token {a}\n  --password {}\n{} --yes",
            &b[..6],
            &b[6..]
        ),
        format!("api_key = \"{a}\"\nclient_secret = \"{b}\"\nport = 5"),
        format!("-  \"client_secret\": \"{a}\"\n+  \"client_secret\": \"{b}\"\n   }}"),
        format!("--auth-token {a}\n--pty-auth-token {b}"),
        format!("Bearer {a}\nBearer {b}"),
        format!("const KEYS = [\"ask:\", \"token:\"]\npassword = \"{b}\""),
        format!("--token {a}\n--access_token {}\n{} --yes", &b[..2], &b[2..]),
        format!("--token {a}\nAuthorization: Bear\ner {b}"),
        format!("--token {a}\n--DB_PASS\nWORD {b}"),
        format!("password=\"{a}\ntwo\" --token {b}\nsecret = \"{b}\""),
    ] {
        for shown in [
            screen(&text),
            MirrorRedactor::default().growing(&format!("{text}\n")),
        ] {
            assert!(!shown.text.contains(&a[7..]), "{}", shown.text);
            assert!(!shown.text.contains(&b[7..]), "{}", shown.text);
        }
    }
}

#[test]
fn a_name_inside_quotes_opens_no_value() {
    let text = "const KEYS = [\"ask:\", \"session:\"] as const;\nlet next = 1;\nsay(\"x\")";
    assert_eq!(screen(text).text, text);
}

#[test]
fn different_marks_in_a_run_are_no_gutter() {
    let token = ["gl", "pat-H1K7dJ6cOTaXdETGu_2-"].concat();
    let shown = screen(&format!(
        "│ {} │\n│ {} │\n│ -; and more           │",
        &token[..5],
        &token[5..25]
    ));
    assert!(!shown.text.contains("H1K7dJ6"), "{}", shown.text);
}

#[test]
fn an_address_with_a_password_is_hidden_beside_another_secret_and_wherever_it_breaks() {
    let (a, b) = ("Zt4Rb8WnKq7Lm2Vx9", "Pf5Jv0XeHs3Dq6Yc1");
    let line = format!("postgres://admin:{b}@db.example/app");
    for at in 1..line.len() - 1 {
        for above in ["", "Bearer Zt4Rb8WnKq7Lm2Vx9\n"] {
            let shown = screen(&format!("{above}> {}\n> {} now", &line[..at], &line[at..])).text;
            assert!(
                !shown.contains(&b[10..]) && !shown.contains(&b[..8]),
                "{shown}"
            );
            assert!(!shown.contains(a));
        }
    }
}

#[test]
fn a_json_key_that_is_broken_names_its_value() {
    let line = "{\"api_key\": \"1vCmSDlyClErR1rFjonS81oU\"} and more";
    for at in 1..20 {
        for below in [at + 10, at + 17] {
            let text = format!("{}\n{}\n{}", &line[..at], &line[at..below], &line[below..]);
            let shown = screen(&text).text.replace('\n', "");
            assert!(!shown.contains("SDlyClEr"), "{text}\n--\n{shown}");
        }
    }
    let text = "[\"ask:\", \"client\n_secret:\"]\napi-key = \"bA\nWq91mm3JXI4lQrt3\n\" and more";
    assert!(!screen(text).text.contains("Wq91mm"));
}

#[test]
fn a_part_of_a_key_that_looks_like_a_name_does_not_end_it() {
    let shown = screen(&["+good\nAK", "IAPS9RI4RXSM\nHUOTPW now"].concat());
    assert!(!shown.text.contains("PS9RI4"), "{}", shown.text);
    let b = "MBSemE0LEUxMCaNzkJ";
    for name in [
        "\"client_secret\n\": ",
        "private_key = ",
        "passphrase: ",
        "accessKey=",
    ] {
        let text = format!(
            "Bearer 7sABdE1NxlhWJ62cO\n-- {name}\"{}\n{}\" \\",
            &b[..8],
            &b[8..]
        );
        let shown = screen(&text);
        assert!(!shown.text.contains(&b[8..]), "{}", shown.text);
    }
}

#[test]
fn a_value_in_a_row_that_was_joined_is_looked_at_again() {
    let text = ">>- password=YaDhgvrklZOg3o\n>>cXsG9XH5KcSXuuaoZS9y6ERBw\n>>jh,\n>>- export CLIENT_SECRET=l0\n>>7rvXl8HrWysZ8D0r73rmMduUB\n>>JTjJpT6fcw2ew,";
    let shown = screen(text).text;
    assert!(
        !shown.contains("7rvXl8") && !shown.contains("JTjJpT") && !shown.contains("cXsG9"),
        "{shown}"
    );
}

#[test]
fn a_joined_row_does_not_look_wider_to_the_rows_below() {
    let token = ["sk", "-ant-api03-WcCTn"].concat();
    for (text, hidden) in [
        (
            "12 # password=BJ2B\nr64dzWXCDYqNp6tu5y\n12 export CLIENT_S\nECRET=urwW5nIQCFjR\ngvzs56OoSBq1zNtE7o\nYoF0OU4TFolItmA9bA\n5m \\".to_owned(),
            "YoF0OU",
        ),
        ("[REDACTED] export CLIENT_S\nECRET=urwW5nIQC\ngvzs56OoSBq1zNt\nYoF0OU4TFolItmA\n5m".to_owned(), "YoF0OU"),
        (
            format!("DB_PASSWORD=bzHeuj\nxFRLZn1Gn8nuSM7DiH\n0T0EZSl0 \\\n{token}\n7e06ApsJZNZwiNNBDL\nPf7XIB8FzlpGhz6Sju\nend it"),
            "Pf7XIB",
        ),
    ] {
        let shown = screen(&text).text;
        assert!(!shown.contains(hidden), "{shown}");
    }
}

#[test]
fn marks_alone_are_not_the_first_word_of_a_row() {
    let text = ">>- # DB_PASSWORD=SyOf8\n>>XM0bNMITq3,\n>>- password=2f98UvbxNT\n>>4I54EezoMVyzMz,\n>>- Authorization: Bear\n>>er 9dp6UUP8bwIlLq9Pd1\n>>EPCJvLXX5TwYbDdLyPLsM\n>>Iig,";
    let shown = screen(text).text;
    assert!(
        !shown.contains("9dp6UU") && !shown.contains("EPCJvL"),
        "{shown}"
    );
}

#[test]
fn a_secret_goes_on_into_a_row_that_looks_like_a_new_one() {
    let value = "Zt4Rb8WnKq7Lm2Vx9Pf5Jv0XeHs3Dq6Yc1";
    for text in [
        format!("Cookie: theme=dark; lang=en;\nsession={value}; ok=1"),
        format!("> Cookie: theme=dark; lang=en;\n> session={value}; ok=1"),
        format!("< Set-Cookie: theme=dark; auth_session={value}; Path=/"),
        format!("< Set-Cookie: theme=dark;\n< auth_session={value}; Path=/"),
        format!("Authorization: Custom id=1,\nauth={value}"),
        format!("  12 Cookie: theme=dark; session={value}; ok=1"),
        format!("12 13 Authorization: Custom id=1,\n      auth={value}"),
        format!("deploy --region eu --aut\nh-token {value}"),
        format!("deploy --region eu --a\nuth-token {value}"),
        format!("deploy --region eu --acc\ness-token {value}"),
        format!("curl https://api.example/cli?client=9f2&\nsession={value}"),
    ] {
        for shown in [
            screen(&text),
            MirrorRedactor::default().growing(&format!("{text}\n")),
        ] {
            assert!(!shown.text.contains(&value[12..]), "{}", shown.text);
        }
        let shown = view(&approval(Some(&text)));
        assert_eq!(shown.approve_hidden, Some(ApproveHidden::Redacted));
    }
    for text in [
        "docker run -e POSTGRES_PASSWORD=my\nsecretpassword -d postgres",
        "DB_PASSWORD=My\nSuperSecretPassword",
        "{\"password\":\"My\nSecretPassword\"}",
        "password = \"correct horse\nsecret battery staple\"",
    ] {
        let shown = screen(text).text.to_lowercase();
        assert!(!shown.contains("secret"), "{shown}");
    }
}

#[test]
fn the_last_digit_of_a_secret_is_not_a_line_number() {
    let aws = ["AK", "IAZHVUPSURMJKPOCC9"].concat();
    let google = ["AI", "zavVP9YHAXJYE4Bg8l53XQvvNSe4wUA6ch050"].concat();
    for secret in [aws, google] {
        let (head, digit) = secret.split_at(secret.len() - 1);
        for text in [
            format!("it is {head}\n{digit}"),
            format!("  2 +it is {head}\n    +{digit} \n"),
        ] {
            assert_hidden(&screen(&text).text, head, 8);
        }
    }
}

#[test]
fn every_row_of_a_header_is_hidden() {
    let value = "Zt4Rb8WnKq7Lm2Vx9Pf5Jv0XeHs3Dq6Yc1";
    let shown = screen(&format!(
        "> GET / HTTP/1.1\n> Cookie: theme=dark; lang=en; tz=utc;\n> region=eu; plan=free; beta=1; ab=2\n> connect.sid={value}; ok=1\n> Accept: */*\n>\n> body"
    ));
    assert!(!shown.text.contains(&value[..8]), "{}", shown.text);
    assert!(shown.text.starts_with("> GET / HTTP/1.1\n> Cookie: "));
    assert!(shown.text.ends_with("*/*\n>\n> body"), "{}", shown.text);
}

#[test]
fn a_gutter_on_the_first_row_only_does_not_take_marks_from_the_next_one() {
    let google = ["AI", "zaLejNsWSp1lBmIavsS\n-IpOYBjfiOT7r1tcY9"].concat();
    for gutter in ["-", "12 -", "12 13 -", "> + "] {
        let shown = screen(&format!("{gutter}{google} src/main."));
        assert!(!shown.text.contains("LejNsW"), "{}", shown.text);
        let shown = screen(&format!(
            "{gutter}postgres:\n//admin:ZYg7Ty5c\nDwnf7WwWIhoPpd4a\n@db.example/app"
        ));
        assert!(!shown.text.contains("ZYg7Ty"), "{}", shown.text);
    }
}

#[test]
fn a_last_mark_alone_on_its_row_belongs_to_the_secret() {
    let token = ["gl", "pat-H1K7dJ6cOTaXdETGu_2"].concat();
    for text in [
        format!("it is {token}\n-"),
        format!("│ it is {token} │\n│ -                          │"),
    ] {
        assert!(!screen(&text).text.contains("H1K7dJ6"));
    }
}

#[test]
fn credentials_next_to_each_other_are_hidden_at_every_width() {
    let forms: [&dyn Fn(&str) -> String; 12] = [
        &|v| format!("--token {v}"),
        &|v| format!("DB_PASSWORD={v}"),
        &|v| format!("client_secret = \"{v}\""),
        &|v| format!("\"api_key\": \"{v}\","),
        &|v| format!("Bearer {v}"),
        &|v| format!("Authorization: Custom id=1, auth={v}"),
        &|v| format!("Cookie: theme=dark; lang=en; session={v}; ok=1"),
        &|v| ["the key is gh", "p_", v, " and"].concat(),
        &|v| ["sk", "-ant-api03-", v].concat(),
        &|v| format!("postgres://admin:{v}@db.example/app"),
        &|v| format!("curl https://api.example/cli?client=9f2&session={v}"),
        &|v| format!("docker run -e POSTGRES_PASSWORD={v} -d postgres"),
    ];
    let (a, b) = ("Zt4Rb8WnKq7Lm2Vx9Hc3Ty6", "Pf5Jv0XeHs3Dq6Yc1Gk8Nw2");
    for first in forms {
        for second in forms {
            for width in [16, 19, 24, 31, 47, 90] {
                for prefix in ["", "> ", "+"] {
                    let rows: Vec<String> = [first(a), second(b)]
                        .iter()
                        .map(|line| broken(line, width, prefix, ""))
                        .collect();
                    let text = rows.join("\n");
                    let shown = screen(&text).text;
                    let joined = shown.replace(['\n', ' ', '>', '+'], "");
                    for secret in [a, b] {
                        assert!(
                            (0..secret.len() - 10).all(|at| !joined.contains(&secret[at..at + 10])),
                            "{text}\n--\n{shown}"
                        );
                    }
                }
            }
        }
    }
}
