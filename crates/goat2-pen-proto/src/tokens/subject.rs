//! The bound invite subject and mint ids: `pen/internal/mesh/bound.go:13-70`.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, Visitor},
};
use std::fmt;

/// The bound invite subject from `pen/internal/mesh/bound.go:13-17`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Subject {
    /// Signing key, `pen/internal/mesh/bound.go:14`.
    pub sign_pub: String,
    /// Noise key, `pen/internal/mesh/bound.go:15`.
    pub noise_pub: String,
    /// Node name, `pen/internal/mesh/bound.go:16`.
    pub name: String,
}

impl<'de> Deserialize<'de> for Subject {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SubjectVisitor;
        impl<'de> Visitor<'de> for SubjectVisitor {
            type Value = Subject;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a subject object")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Subject, M::Error> {
                let (mut sign, mut noise, mut name) = (None, None, None);
                while let Some(key) = map.next_key::<String>()? {
                    let target = match key.as_str() {
                        "signPub" => &mut sign,
                        "noisePub" => &mut noise,
                        "name" => &mut name,
                        _ => {
                            return Err(de::Error::unknown_field(
                                &key,
                                &["signPub", "noisePub", "name"],
                            ));
                        }
                    };
                    if target.is_some() {
                        return Err(de::Error::custom("duplicate member"));
                    }
                    *target = Some(map.next_value::<Option<String>>()?.unwrap_or_default());
                }
                Ok(Subject {
                    sign_pub: sign.unwrap_or_default(),
                    noise_pub: noise.unwrap_or_default(),
                    name: name.unwrap_or_default(),
                })
            }
        }
        deserializer.deserialize_map(SubjectVisitor)
    }
}

impl Subject {
    /// `json.Unmarshal(body, &subject)`: Go first checks that `body` is one JSON value with only whitespace around it,
    /// then `Subject.UnmarshalJSON` (bound.go:20-28) runs `strictjson.Unmarshal`
    /// (pen/internal/strictjson/strictjson.go:15-28): one object, exact member names, each once, string or null
    /// values.
    ///
    /// Go replaces invalid UTF-8 and lone surrogate escapes with U+FFFD and decodes; serde_json refuses them. Such a
    /// subject can never be [`Subject::valid`] (keys are base64url, names ASCII), so both refuse the invite.
    pub fn from_go_json(body: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(body)
    }

    /// Validates canonical keys and the name, `pen/internal/mesh/bound.go:31-42`.
    pub fn valid(&self) -> bool {
        [&self.sign_pub, &self.noise_pub].into_iter().all(|key| {
            URL_SAFE_NO_PAD
                .decode(key)
                .is_ok_and(|bytes| bytes.len() == 32 && URL_SAFE_NO_PAD.encode(bytes) == *key)
        }) && crate::identity::valid_node_name(&self.name)
    }

    /// Checks a handshake's Noise key, `pen/internal/mesh/bound.go:55-57`.
    pub fn admits_noise(&self, noise: &[u8]) -> bool {
        self.noise_pub == URL_SAFE_NO_PAD.encode(noise)
    }
}

/// Checks a mint identifier, `pen/internal/mesh/bound.go:60-70`.
pub fn valid_mint_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b':'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subject_strict_json_and_validation() {
        let key = URL_SAFE_NO_PAD.encode([7; 32]);
        let json = format!(r#"{{"signPub":"{key}","noisePub":"{key}","name":"host"}}"#);
        let subject = Subject::from_go_json(json.as_bytes()).unwrap();
        assert!(subject.valid());
        assert!(subject.admits_noise(&[7; 32]));
        assert!(!subject.admits_noise(&[8; 32]));
        for bad in [
            r#"{"SignPub":"x"}"#,
            r#"{"name":"a","name":"b"}"#,
            r#"{} {}"#,
            r#"{}x"#,
            r#"{"name":"a"}]"#,
            "null",
            "[]",
            "",
        ] {
            assert!(Subject::from_go_json(bad.as_bytes()).is_err(), "{bad}");
        }
        assert!(Subject::from_go_json(b" {}\n").is_ok());
        let subject = Subject::from_go_json(br#"{"name":null}"#).unwrap();
        assert_eq!(subject.name, "");
        assert!(!subject.valid());
    }

    #[test]
    fn mint_id_boundaries() {
        assert!(valid_mint_id("A-z_9.:"));
        assert!(valid_mint_id(&"a".repeat(64)));
        assert!(!valid_mint_id(""));
        assert!(!valid_mint_id(&"a".repeat(65)));
        assert!(!valid_mint_id("é"));
    }
}
