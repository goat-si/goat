//! Project icon contracts (`KnownProjectIcon`, `UnknownProjectIcon`, `ProjectIcon`).

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::{Map, Value};
use ts_rs::TS;

use super::{
    ProjectEmoji, ProjectIconColor, ProjectLucideIconName, ProjectMonogramText,
    impl_unknown_tagged_map_schema,
};

/// A project icon this build knows (v1 ProjectIconOverride, project.ts:88-113).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum KnownProjectIcon {
    Lucide {
        name: ProjectLucideIconName,
        color: ProjectIconColor,
    },
    Emoji {
        emoji: ProjectEmoji,
    },
    Monogram {
        text: ProjectMonogramText,
        color: ProjectIconColor,
    },
}

impl<'de> Deserialize<'de> for KnownProjectIcon {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "camelCase")]
        enum Raw {
            Lucide {
                name: ProjectLucideIconName,
                color: ProjectIconColor,
            },
            Emoji {
                emoji: ProjectEmoji,
            },
            Monogram {
                text: ProjectMonogramText,
                color: ProjectIconColor,
            },
        }
        let raw = Raw::deserialize(d).map_err(|_| de::Error::custom("invalid project icon"))?;
        Ok(match raw {
            Raw::Lucide { name, color } => Self::Lucide { name, color },
            Raw::Emoji { emoji } => Self::Emoji { emoji },
            Raw::Monogram { text, color } => Self::Monogram { text, color },
        })
    }
}

const KNOWN_ICON_KINDS: [&str; 3] = ["lucide", "emoji", "monogram"];

/// An icon object whose `kind` is not one of [KNOWN_ICON_KINDS], kept as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct UnknownProjectIcon(pub Map<String, Value>);

impl UnknownProjectIcon {
    pub fn kind(&self) -> &str {
        self.0
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }
}

impl_unknown_tagged_map_schema!(UnknownProjectIcon, "kind", KNOWN_ICON_KINDS);

/// v1 ReceivedProjectIcon (project.ts:115-156): a known icon, or one from a newer build. A legacy
/// lucide icon carrying `monogramText` (or `monogram`) reads as a monogram with that text and color
/// (v1 fromLegacyMonogram, project.ts:127-133).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(untagged)]
pub enum ProjectIcon {
    Known(KnownProjectIcon),
    Unknown(UnknownProjectIcon),
}

/// The reader's input: the three known kinds (lucide may carry the legacy `monogramText` or
/// `monogram`, each a [ProjectMonogramText]) or an object of another kind.
impl JsonSchema for ProjectIcon {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ProjectIcon".into()
    }
    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let name = generator.subschema_for::<ProjectLucideIconName>();
        let color = generator.subschema_for::<ProjectIconColor>();
        let emoji = generator.subschema_for::<ProjectEmoji>();
        let text = generator.subschema_for::<ProjectMonogramText>();
        let unknown = generator.subschema_for::<UnknownProjectIcon>();
        schemars::json_schema!({
            "anyOf": [
                {
                    "type": "object",
                    "required": ["kind", "name", "color"],
                    "properties": {
                        "kind": {"type": "string", "const": "lucide"},
                        "name": name,
                        "color": color,
                        "monogramText": text,
                        "monogram": text,
                    },
                },
                {
                    "type": "object",
                    "required": ["kind", "emoji"],
                    "properties": {"kind": {"type": "string", "const": "emoji"}, "emoji": emoji},
                },
                {
                    "type": "object",
                    "required": ["kind", "text", "color"],
                    "properties": {
                        "kind": {"type": "string", "const": "monogram"},
                        "text": text,
                        "color": color,
                    },
                },
                unknown,
            ]
        })
    }
}

impl<'de> Deserialize<'de> for ProjectIcon {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut map = Map::<String, Value>::deserialize(deserializer)?;
        let kind = match map.get("kind") {
            Some(Value::String(kind)) => kind.clone(),
            _ => return Err(de::Error::custom("project icon needs a string kind")),
        };
        if !KNOWN_ICON_KINDS.contains(&kind.as_str()) {
            return Ok(Self::Unknown(UnknownProjectIcon(map)));
        }
        if kind == "lucide" {
            let monogram_text = map.remove("monogramText");
            let monogram = map.remove("monogram");
            let parse = |v: Option<Value>| -> Result<Option<ProjectMonogramText>, D::Error> {
                v.map(|v| ProjectMonogramText::deserialize(v).map_err(de::Error::custom))
                    .transpose()
            };
            let (monogram_text, monogram) = (parse(monogram_text)?, parse(monogram)?);
            let icon =
                KnownProjectIcon::deserialize(Value::Object(map)).map_err(de::Error::custom)?;
            if let (KnownProjectIcon::Lucide { color, .. }, Some(text)) =
                (&icon, monogram_text.or(monogram))
            {
                return Ok(Self::Known(KnownProjectIcon::Monogram {
                    text,
                    color: color.clone(),
                }));
            }
            return Ok(Self::Known(icon));
        }
        KnownProjectIcon::deserialize(Value::Object(map))
            .map(Self::Known)
            .map_err(de::Error::custom)
    }
}
