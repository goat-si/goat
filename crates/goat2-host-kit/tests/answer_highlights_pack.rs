//! The optional Answer Highlights pack (`packs/answer-highlights`): its themes pass the checks of the host and its skill
//! writes marks the parser reads.

use std::path::{Path, PathBuf};

use goat2_contracts::inline_marks::{InlineMarkColor, InlineMarkShape, InlineMarksThemeConfig};
use goat2_contracts::{AppearanceThemeSetInput, EnvironmentThemeRecord};
use goat2_host_kit::appearance_theme_set::plan_theme_set;
use goat2_host_kit::inline_marks::parse_inline_marks;
use serde_json::{Value, json};

fn pack() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/answer-highlights")
}

fn luminance(color: &str) -> f64 {
    let channel = |at: usize| {
        let value = f64::from(u8::from_str_radix(&color[at..at + 2], 16).unwrap()) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5)
}

fn contrast(a: &str, b: &str) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn every_look_is_a_theme_the_host_takes() {
    for (name, shape) in [
        ("highlighter", InlineMarkShape::Highlighter),
        ("plate", InlineMarkShape::Plate),
        ("band", InlineMarkShape::Band),
    ] {
        let file = std::fs::read_to_string(pack().join(format!("themes/{name}.json"))).unwrap();
        let raw: Value = serde_json::from_str(&file).unwrap();
        let marks: InlineMarksThemeConfig = serde_json::from_value(raw["marks"].clone()).unwrap();
        assert_eq!(marks.shape, Some(shape));
        let theme: EnvironmentThemeRecord = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(serde_json::to_value(&theme).unwrap(), raw, "{name}");

        // As the skill tells an agent to publish it.
        let mut call = raw.clone();
        let fields = call.as_object_mut().unwrap();
        fields.remove("updatedAt");
        let id = fields.remove("id").unwrap();
        fields.insert("themeId".into(), id);
        fields.insert("clientRequestId".into(), json!("look"));
        let input: AppearanceThemeSetInput = serde_json::from_value(call).unwrap();
        let plan = plan_theme_set(&input, &theme.updated_at).unwrap();
        assert_eq!(plan.write.theme, Some(Some(theme.clone())), "{name}");

        // Underlines have to show on both canvases (WCAG 2.2, 1.4.11).
        let (ranks, tones) = (marks.ranks.unwrap(), marks.tones.unwrap());
        let lines = [
            &ranks.key_point,
            &ranks.detail,
            &tones.good,
            &tones.warn,
            &tones.danger,
        ];
        let light = theme.variants.unwrap().light.unwrap();
        for canvas in [&theme.colors["canvas"], &light["canvas"]] {
            for line in lines {
                let line = line.as_ref().map(InlineMarkColor::as_str).unwrap();
                assert!(contrast(line, canvas) >= 3.0, "{name}: {line} on {canvas}");
            }
        }
    }
}

#[test]
fn the_skill_is_installable_and_its_example_reads() {
    let skill = std::fs::read_to_string(pack().join("SKILL.md")).unwrap();
    assert!(skill.starts_with("---\nname: answer-highlights\ndescription: "));
    assert!(skill.len() < 4_000, "a skill is read into a prompt");
    let example = skill.split("```").nth(1).unwrap();
    let example = parse_inline_marks(example.strip_prefix("md\n").unwrap());
    let ranks: Vec<u8> = example.marks.iter().map(|m| m.rank.number()).collect();
    assert_eq!(ranks, [1, 2, 3, 2]);
}
