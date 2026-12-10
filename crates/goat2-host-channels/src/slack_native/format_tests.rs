use super::*;
#[test]
fn regexes_compile() {
    for regex in [
        &*FENCE,
        &*FENCE_ANY,
        &*LINK,
        &*CODE,
        &*BOLDITALIC,
        &*BOLD,
        &*UNDER,
        &*STRIKE,
        &*HEADING,
        &*MARKER,
        &*LANG,
    ] {
        assert!(regex.is_some());
    }
}
#[test]
fn formats_markdown_and_protects_code() {
    assert_eq!(
        format_slack_mrkdwn("# Hello\n**bold** ~~old~~ `**code**` [link](https://x.test/a|b) & <"),
        "*Hello*\n*bold* ~old~ `**code**` <https://x.test/a%7Cb|link> &amp; &lt;"
    );
    assert_eq!(
        format_slack_mrkdwn("```rust\n**code**\n```"),
        "```\n**code**\n```"
    );
}
#[test]
fn chunks_escape_and_fences() {
    let opts = ChunkOptions {
        max_chars: 30,
        max_chunks: 10,
        ..Default::default()
    };
    let chunks = chunk_and_format_slack_message("a & b & c & d & e & f & g & h", &opts);
    assert!(chunks.iter().all(|c| utf16_len(c) <= 30));
    assert_eq!(
        chunks.join(""),
        format_slack_mrkdwn("a & b & c & d & e & f & g & h")
    );
    let chunks = chunk_slack_message(
        "```rust\none two three four five six seven eight nine ten\n```",
        24,
    );
    assert!(chunks.len() > 1);
    assert!(chunks.iter().all(|c| utf16_len(c) <= 24));
}
#[test]
fn utf16_and_truncation() {
    let chunks = chunk_slack_message("a😀b😀c😀d", 3);
    assert_eq!(chunks.concat(), "a😀b😀c😀d");
    let options = ChunkOptions {
        max_chars: 12,
        max_chunks: 1,
        ..Default::default()
    };
    let result = chunk_and_format_slack_message("abcdefghijklmnopqrstuvwxyz", &options);
    assert!(result[0].ends_with('…'));
    assert!(utf16_len(&result[0]) <= 12);
}

#[test]
fn routing_cases_for_escaping_links_fences_and_cap() {
    let opts = |max_chars| ChunkOptions {
        max_chars,
        ..Default::default()
    };
    let escapes = vec!["a<b&c>d"; 40].join(" ");
    let chunks = chunk_and_format_slack_message(&escapes, &opts(60));
    assert!(chunks.len() >= 4);
    for chunk in chunks {
        assert!(utf16_len(&chunk) <= 60);
        let clean = chunk
            .replace("&amp;", "")
            .replace("&lt;", "")
            .replace("&gt;", "");
        assert!(!clean.contains(['&', '<', '>']));
    }
    let links = (0..8)
        .map(|i| format!("See [release notes {i}](https://example.com/r/{i}?a=1&b=2) for details."))
        .collect::<Vec<_>>()
        .join(" ");
    let chunks = chunk_and_format_slack_message(&links, &opts(110));
    assert!(chunks.len() >= 3);
    for chunk in chunks {
        assert!(utf16_len(&chunk) <= 110);
        assert_eq!(chunk.matches('<').count(), chunk.matches('>').count());
    }
    let body = (0..20)
        .map(|i| format!("if (a_{i} < b && c > d) {{}}"))
        .collect::<Vec<_>>()
        .join("\n");
    let chunks = chunk_and_format_slack_message(&format!("```ts\n{body}\n```"), &opts(120));
    assert!(chunks.len() >= 3);
    for chunk in chunks {
        assert!(utf16_len(&chunk) <= 120);
        assert_eq!(
            chunk.lines().filter(|s| s.starts_with("```")).count() % 2,
            0,
            "{chunk}"
        );
    }
    let huge = (0..200)
        .map(|i| format!("Line {i}: payload & <status>"))
        .collect::<Vec<_>>()
        .join("\n");
    let chunks = chunk_and_format_slack_message(&huge, &opts(120));
    assert_eq!(chunks.len(), 10);
    assert!(chunks.iter().all(|s| utf16_len(s) <= 120));
    assert!(chunks.last().unwrap().contains("truncated"));
    let prose = (0..120)
        .map(|i| format!("Paragraph {i}: {}", "word ".repeat(12)))
        .collect::<Vec<_>>()
        .join("\n\n");
    let chunks = chunk_slack_message(&prose, 3900);
    assert!(chunks.len() >= 2);
    assert_eq!(chunks.concat(), prose);
    assert!(chunks.iter().all(|s| utf16_len(s) <= 3900));
    let body = (0..80)
        .map(|i| format!("const line_{i} = {i};"))
        .collect::<Vec<_>>()
        .join("\n");
    let chunks = chunk_slack_message(&format!("Intro\n\n```ts\n{body}\n```\n\nOutro"), 400);
    assert!(chunks.len() >= 3);
    for chunk in chunks {
        assert!(utf16_len(&chunk) <= 400);
        assert_eq!(
            chunk.lines().filter(|s| s.starts_with("```")).count() % 2,
            0
        );
    }
}

#[test]
fn tiny_chunk_does_not_split_unicode_scalar() {
    let options = ChunkOptions {
        max_chars: 1,
        max_chunks: 2,
        format_mrkdwn: false,
        ..Default::default()
    };
    let chunks = chunk_and_format_slack_message("😀x", &options);
    assert!(chunks.iter().all(|s| utf16_len(s) <= 1));
}
