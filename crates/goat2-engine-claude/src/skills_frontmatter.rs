//! The YAML front matter of a `SKILL.md`, read as Claude Code reads it.

#[derive(Default)]
pub(super) struct Frontmatter {
    pub(super) name: Option<String>,
    pub(super) description: Option<String>,
    pub(super) user_only: bool,
    pub(super) non_invocable: bool,
}
fn boolean(v: Option<&serde_yaml::Value>) -> Option<bool> {
    let v = v?;
    if let Some(b) = v.as_bool() {
        return Some(b);
    }
    if let Some(n) = v.as_i64() {
        return match n {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        };
    }
    match v.as_str()?.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "y" => Some(true),
        "false" | "no" | "off" | "n" => Some(false),
        _ => None,
    }
}
pub(super) fn frontmatter(text: &str) -> Result<Frontmatter, ()> {
    let normalized = text.replace("\r\n", "\n");
    let Some(rest) = normalized.strip_prefix("---\n") else {
        return Ok(Frontmatter::default());
    };
    let Some(end) = rest
        .find("\n---\n")
        .or_else(|| rest.strip_suffix("\n---").map(str::len))
    else {
        return Ok(Frontmatter::default());
    };
    let yaml = &rest[..end];
    let parsed: serde_yaml::Value = serde_yaml::from_str(yaml)
        .or_else(|_| {
            // Claude accepts plain values containing ': '; quote only the affected scalars.
            let repaired = yaml
                .lines()
                .map(|line| {
                    let Some((k, v)) = line.split_once(':') else {
                        return line.to_owned();
                    };
                    if k.is_empty()
                        || !k
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                    {
                        return line.to_owned();
                    }
                    let value = v.trim_start();
                    if value.contains(": ")
                        && !value.starts_with([
                            '\'', '"', '[', '{', '|', '>', '&', '*', '!', '#', '%', '@', '`', '-',
                            '?', ':',
                        ])
                    {
                        let (scalar, comment) =
                            value.split_once(" #").map_or((value, ""), |(a, b)| {
                                (a, &value[a.len()..a.len() + 2 + b.len()])
                            });
                        format!("{k}: {}{comment}", serde_json::Value::from(scalar))
                    } else {
                        line.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            serde_yaml::from_str(&repaired)
        })
        .map_err(|_| ())?;
    let map = parsed.as_mapping().ok_or(())?;
    let get = |s: &str| map.get(serde_yaml::Value::String(s.to_owned()));
    let string = |s: &str| {
        get(s)
            .and_then(serde_yaml::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    Ok(Frontmatter {
        name: string("name"),
        description: string("description"),
        user_only: boolean(get("disable-model-invocation")) == Some(true),
        non_invocable: boolean(get("user-invocable")) == Some(false),
    })
}
