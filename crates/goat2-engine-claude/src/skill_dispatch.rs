//! Native Claude skill invocation, adapted from GOAT v1 ClaudeSkillDispatch.ts @ 916b5ccc1b2.
use goat2_engine_api::EngineInput;
use goat2_engine_api::NativeSkill;
use std::collections::{BTreeMap, BTreeSet};

pub fn dispatch(
    inputs: &[EngineInput],
    skills: &[NativeSkill],
) -> Result<Option<(Option<String>, String)>, String> {
    let available: BTreeMap<_, _> = skills
        .iter()
        .filter(|s| !s.name.starts_with("goat:"))
        .map(|s| (s.name.as_str(), s))
        .collect();
    let mut combined = String::new();
    let mut mentions = Vec::new();
    for (i, input) in inputs.iter().enumerate() {
        if i > 0 {
            combined.push_str("\n\n");
        }
        let offset = combined.len();
        let range = input.verified_authored_range().map_err(str::to_owned)?;
        combined.push_str(&input.text);
        if let Some(range) = range {
            let authored = &input.text[range.clone()];
            let mut index = 0;
            for token in authored.split_inclusive(char::is_whitespace) {
                let word = token.trim_end_matches(char::is_whitespace);
                if let Some(name) = word.strip_prefix('$') {
                    if name
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_alphanumeric())
                        && name.chars().any(|c| c.is_ascii_alphabetic())
                        && name
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-'))
                        && let Some(skill) = available.get(name)
                    {
                        mentions.push((
                            offset + range.start + index,
                            offset + range.start + index + word.len(),
                            *skill,
                        ));
                    }
                }
                index += token.len();
            }
        }
    }
    let Some((last_start, last_end, last_skill)) = mentions.last().copied() else {
        return Ok(None);
    };
    let suffix_start = inputs
        .iter()
        .enumerate()
        .scan(0usize, |offset, (i, input)| {
            if i > 0 {
                *offset += 2;
            }
            let start = *offset;
            *offset += input.text.len();
            Some((start, input))
        })
        .find_map(|(start, input)| {
            input
                .authored_range
                .as_ref()
                .filter(|range| start + range.start <= last_start && last_end <= start + range.end)
                .map(|range| start + range.end)
        })
        .ok_or("Authored input boundary is invalid")?;
    let mut annotated = BTreeSet::from([last_skill.name.as_str()]);
    let mut leading = String::new();
    let mut cursor = 0;
    for (start, end, skill) in mentions {
        leading.push_str(&combined[cursor..start]);
        leading.push('/');
        leading.push_str(&skill.name);
        if skill.user_invocation_only && annotated.insert(skill.name.as_str()) {
            let path = skill
                .path
                .to_str()
                .ok_or("Claude skill path is not valid UTF-8")?;
            if path.chars().any(|c| c.is_control() || c == ']') {
                return Err("Claude skill path is unsafe".into());
            }
            leading.push_str(&format!(
                " [The user invoked this skill. Follow the instructions at: {path}]"
            ));
        }
        cursor = end;
    }
    leading.push_str(&combined[cursor..]);
    let leading = (!combined[..last_start].trim().is_empty()
        || !combined[suffix_start..].trim().is_empty())
    .then(|| leading.trim_end().to_owned());
    let command = format!("/{}{}", last_skill.name, &combined[last_end..suffix_start])
        .trim_end()
        .to_owned();
    Ok(Some((leading, command)))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn input(text: &str, authored: &str, start: usize) -> EngineInput {
        EngineInput {
            input_id: "i".into(),
            text: text.into(),
            authored_text: Some(authored.into()),
            authored_range: Some(start..start + authored.len()),
            source_range: None,
            native_skills: None,
            attachments: vec![],
        }
    }
    fn skill(name: &str, user_only: bool) -> NativeSkill {
        NativeSkill {
            name: name.into(),
            path: format!("/private/{name}/SKILL.md").into(),
            user_invocation_only: user_only,
        }
    }
    #[test]
    fn duplicate_injected_mentions_and_user_only_use_only_authored_range() {
        let text = "$one $two\n한글 $one $two";
        let result = dispatch(
            &[input(text, "한글 $one $two", "$one $two\n".len())],
            &[skill("one", true), skill("two", false)],
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            result.0.unwrap(),
            "$one $two\n한글 /one [The user invoked this skill. Follow the instructions at: /private/one/SKILL.md] /two"
        );
        assert_eq!(result.1, "/two");
    }
    #[test]
    fn invalid_utf8_boundary_is_refused() {
        let mut input = input("한글 $one", "한글 $one", 0);
        input.authored_range = Some(1..2);
        assert!(dispatch(&[input], &[skill("one", false)]).is_err());
    }

    #[test]
    fn appended_untrusted_context_is_preserved_without_becoming_command_arguments() {
        let input = input("$one\n\n$injected", "$one", 0);
        let (leading, command) =
            dispatch(&[input], &[skill("one", false), skill("injected", false)])
                .unwrap()
                .unwrap();
        assert_eq!(leading.as_deref(), Some("/one\n\n$injected"));
        assert_eq!(command, "/one");
    }
}
