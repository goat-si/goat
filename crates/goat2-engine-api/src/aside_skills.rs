//! Shared Aside account selector and `SKILL.md` frontmatter helpers.
//!
//! Used by both `goat2-host-skills` (`user`/`agents` skill roots) and `goat2-aside-acp`
//! (`builtin` skill headers and local model catalog). The root sets stay intentionally disjoint;
//! this module shares only the pure parsing predicates.

/// The account a setting names. A blank one and "default" leave the choice to Aside.
pub fn named_account(setting: Option<&str>) -> Option<&str> {
    let named = setting.map(str::trim)?;
    (!named.is_empty() && !named.eq_ignore_ascii_case("default")).then_some(named)
}

/// Parse an Aside account selector such as `"u2"`, `"u2:profile"`, or `"2"` into its numeric
/// account id. Rejects empty strings, negative numbers, path separators, and non-digit junk.
pub fn selected_account_id(selector: &str) -> Option<u64> {
    let account = selector.split_once(':').map_or(selector, |(id, _)| id);
    let digits = account.strip_prefix('u').unwrap_or(account);
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| digits.parse().ok())
        .flatten()
}

/// Whether a YAML scalar or JSON string value represents a truthy Aside flag (`true`, `yes`, `on`),
/// ignoring surrounding whitespace, quotes, trailing `}`, and inline `# ...` comments.
pub fn is_aside_truthy(value: &str) -> bool {
    matches!(
        clean_flag_value(value).to_ascii_lowercase().as_str(),
        "true" | "yes" | "on"
    )
}

/// Whether a YAML scalar or JSON string value represents a falsy Aside flag (`false`, `no`, `off`),
/// ignoring surrounding whitespace, quotes, trailing `}`, and inline `# ...` comments.
pub fn is_aside_falsy(value: &str) -> bool {
    matches!(
        clean_flag_value(value).to_ascii_lowercase().as_str(),
        "false" | "no" | "off"
    )
}

/// Whether Aside itself keeps a skill off its user-facing list based on its `SKILL.md`
/// frontmatter: `disabled`, `siteSpecific`, `hidden`, or `internal` (at top level or inside
/// `metadata`, whether block-indented or inline `{ ... }`).
///
/// Unfinished frontmatter (starting with `---` without a closing `---` fence) counts as hidden
/// (fail closed), since a hiding flag may lie in the missing tail. Documents without frontmatter
/// return `false`.
pub fn is_aside_hidden_frontmatter(contents: &str) -> bool {
    let contents = contents.strip_prefix('\u{feff}').unwrap_or(contents);
    let Some(block) = extract_frontmatter_block(contents) else {
        return contents.starts_with("---");
    };
    let mut in_metadata = false;
    block.lines().any(|line| {
        if line.trim_start().starts_with('#') {
            return false;
        }
        let nested = line.starts_with([' ', '\t']);
        let Some((key, value)) = line.split_once(':') else {
            return false;
        };
        let (key, value) = (unquoted(key), value.trim());
        if !nested {
            in_metadata = key == "metadata";
        }
        match key {
            "disabled" | "siteSpecific" | "hidden" | "internal" => {
                (!nested || in_metadata) && is_aside_truthy(value)
            }
            "metadata" if !nested => {
                let without_comment = strip_inline_comment(value);
                without_comment
                    .trim_matches(['{', '}'])
                    .split(',')
                    .filter_map(|pair| pair.split_once(':'))
                    .any(|(key, value)| {
                        matches!(
                            unquoted(key),
                            "internal" | "disabled" | "siteSpecific" | "hidden"
                        ) && is_aside_truthy(value)
                    })
            }
            _ => false,
        }
    })
}

/// Extract the body between leading `---` and closing `---` fences (LF or CRLF).
fn extract_frontmatter_block(contents: &str) -> Option<&str> {
    let (first_line, rest) = contents.split_once('\n')?;
    if first_line.trim_end() != "---" {
        return None;
    }
    let mut offset = 0usize;
    for line in rest.split_inclusive('\n') {
        if line.trim_end() == "---" {
            let body = &rest[..offset];
            let body = body
                .strip_suffix("\r\n")
                .or_else(|| body.strip_suffix('\n'))
                .unwrap_or(body);
            return Some(body);
        }
        offset += line.len();
    }
    if rest[offset..].trim_end() == "---" {
        let body = &rest[..offset];
        let body = body
            .strip_suffix("\r\n")
            .or_else(|| body.strip_suffix('\n'))
            .unwrap_or(body);
        return Some(body);
    }
    None
}

fn unquoted(text: &str) -> &str {
    text.trim().trim_matches(['"', '\''])
}

fn strip_inline_comment(value: &str) -> &str {
    let bytes = value.as_bytes();
    for i in 1..bytes.len() {
        if bytes[i] == b'#' && matches!(bytes[i - 1], b' ' | b'\t') {
            return value[..i].trim_end();
        }
    }
    value.trim_end()
}

fn clean_flag_value(value: &str) -> &str {
    let value = strip_inline_comment(value).trim().trim_end_matches('}');
    unquoted(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_account_id_parses_valid_selectors_and_rejects_bad_inputs() {
        assert_eq!(selected_account_id("0"), Some(0));
        assert_eq!(selected_account_id("u0"), Some(0));
        assert_eq!(selected_account_id("u2"), Some(2));
        assert_eq!(selected_account_id("u2:work"), Some(2));
        assert_eq!(selected_account_id("42:default"), Some(42));
        for bad in ["", "u", "u-1", "-1", "../u/2", "default", "u2a", "U2", ":0"] {
            assert_eq!(selected_account_id(bad), None, "selector={bad:?}");
        }
    }

    #[test]
    fn truthy_and_falsy_flags_handle_quotes_case_and_comments() {
        for truthy in [
            "true",
            "TRUE",
            "yes",
            "On",
            "\"true\"",
            "'yes'",
            "true # one host",
            "true }",
            "\"on\" # comment",
        ] {
            assert!(is_aside_truthy(truthy), "{truthy:?}");
            assert!(!is_aside_falsy(truthy), "{truthy:?}");
        }
        for falsy in ["false", "FALSE", "no", "off", "\"false\"", "'no' # comment"] {
            assert!(is_aside_falsy(falsy), "{falsy:?}");
            assert!(!is_aside_truthy(falsy), "{falsy:?}");
        }
        for neither in ["", "1", "0", "maybe", "trueish"] {
            assert!(!is_aside_truthy(neither), "{neither:?}");
            assert!(!is_aside_falsy(neither), "{neither:?}");
        }
    }

    #[test]
    fn hidden_frontmatter_covers_top_level_nested_inline_bom_and_unclosed() {
        assert!(!is_aside_hidden_frontmatter(
            "# Plain markdown\nNo header\n"
        ));
        assert!(!is_aside_hidden_frontmatter(
            "---\nname: deep-research\ndescription: >\n  Research\n---\nbody\n"
        ));
        assert!(!is_aside_hidden_frontmatter(
            "---\r\ndescription: \"Make: slides\"\r\n---\r\n"
        ));
        // Nested under a non-metadata key does not trigger hiding.
        assert!(!is_aside_hidden_frontmatter(
            "---\nname: ok\nother:\n  internal: true\n  hidden: true\n---\n"
        ));
        for hidden_doc in [
            "---\nname: off\ndisabled: true\n---\n",
            "---\nname: quoted\n\"disabled\": yes\n---\n",
            "---\nname: site\nsiteSpecific: true # one host\n---\n",
            "---\nname: hid\nhidden: on\n---\n",
            "---\nname: int\ninternal: true\n---\n",
            "---\nname: meta-int\nmetadata:\n  internal: true\n---\n",
            "---\nname: meta-hid\nmetadata:\n  hidden: true\n---\n",
            "---\nname: meta-flow\nmetadata: { internal: true }\n---\n",
            "---\nname: meta-comment\nmetadata: { disabled: false, hidden: true } # trailing\n---\n",
            "\u{feff}---\nname: bom\nhidden: true\n---\n",
            "---\nname: open\nno closing line\n",
        ] {
            assert!(is_aside_hidden_frontmatter(hidden_doc), "{hidden_doc:?}");
        }
    }
}
