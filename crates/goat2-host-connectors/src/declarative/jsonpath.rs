//! The part of JSONPath a `connector.json` may use to pick values out of an answer: `$`, `.name`,
//! `['name']`, `[0]` and `[*]`. No filters, recursive descent, slices or scripts, so the cost of a path is bounded
//! by the size of the answer.

use serde_json::Value;

/// Longest accepted path, in bytes.
pub const MAX_PATH_BYTES: usize = 256;
/// Most steps in one path.
pub const MAX_STEPS: usize = 16;
/// Most `[*]` steps in one path.
pub const MAX_WILDCARDS: usize = 2;
/// Most values one path may visit in one answer.
pub const MAX_NODES: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Key(String),
    Index(usize),
    Wildcard,
}

/// A parsed path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonPath {
    steps: Vec<Step>,
}

/// Why a path was refused, or why it stopped on an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum JsonPathError {
    #[error("the path must start with '$' and use only .name, ['name'], [0] and [*]")]
    Syntax,
    #[error("the path is too long or has too many steps")]
    TooLong,
    #[error("the path matched too many values")]
    TooManyNodes,
}

impl JsonPath {
    /// Parses a path, refusing everything outside the supported part.
    pub fn parse(raw: &str) -> Result<Self, JsonPathError> {
        if raw.len() > MAX_PATH_BYTES {
            return Err(JsonPathError::TooLong);
        }
        let mut rest = raw.strip_prefix('$').ok_or(JsonPathError::Syntax)?;
        let mut steps = Vec::new();
        while !rest.is_empty() {
            let (step, tail) = if let Some(after) = rest.strip_prefix('.') {
                let end = after.find(['.', '[']).unwrap_or(after.len());
                let (name, tail) = after.split_at(end);
                if !is_plain_name(name) {
                    return Err(JsonPathError::Syntax);
                }
                (Step::Key(name.to_owned()), tail)
            } else if let Some(after) = rest.strip_prefix("['") {
                let (name, tail) = after.split_once("']").ok_or(JsonPathError::Syntax)?;
                if name.is_empty()
                    || name.contains(['\'', '\\'])
                    || name.chars().any(char::is_control)
                {
                    return Err(JsonPathError::Syntax);
                }
                (Step::Key(name.to_owned()), tail)
            } else if let Some(after) = rest.strip_prefix('[') {
                let (inside, tail) = after.split_once(']').ok_or(JsonPathError::Syntax)?;
                if inside == "*" {
                    (Step::Wildcard, tail)
                } else if !inside.is_empty() && inside.bytes().all(|b| b.is_ascii_digit()) {
                    let index = inside.parse().map_err(|_| JsonPathError::Syntax)?;
                    (Step::Index(index), tail)
                } else {
                    return Err(JsonPathError::Syntax);
                }
            } else {
                return Err(JsonPathError::Syntax);
            };
            steps.push(step);
            rest = tail;
        }
        let wildcards = steps.iter().filter(|s| **s == Step::Wildcard).count();
        if steps.len() > MAX_STEPS || wildcards > MAX_WILDCARDS {
            return Err(JsonPathError::TooLong);
        }
        Ok(Self { steps })
    }

    /// Whether the path can match more than one value.
    pub fn has_wildcard(&self) -> bool {
        self.steps.contains(&Step::Wildcard)
    }

    /// Every value the path matches in `root`, in document order. Missing names and indexes match nothing.
    pub fn select<'a>(&self, root: &'a Value) -> Result<Vec<&'a Value>, JsonPathError> {
        let mut current = vec![root];
        let mut visited = 0usize;
        for step in &self.steps {
            let mut next = Vec::new();
            for value in current {
                match step {
                    Step::Key(name) => next.extend(value.get(name.as_str())),
                    Step::Index(index) => next.extend(value.get(*index)),
                    Step::Wildcard => match value {
                        Value::Array(items) => next.extend(items.iter()),
                        Value::Object(map) => next.extend(map.values()),
                        _ => {}
                    },
                }
                if visited + next.len() > MAX_NODES {
                    return Err(JsonPathError::TooManyNodes);
                }
            }
            visited += next.len();
            current = next;
        }
        Ok(current)
    }
}

fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'@'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pick(path: &str, value: &Value) -> Vec<Value> {
        JsonPath::parse(path)
            .unwrap_or_else(|e| panic!("{path}: {e}"))
            .select(value)
            .unwrap()
            .into_iter()
            .cloned()
            .collect()
    }

    #[test]
    fn picks_names_indexes_and_wildcards() {
        let v = json!({
            "value": [{ "id": 1, "from": { "address": "a" } }, { "id": 2 }],
            "@odata.nextLink": "n",
            "odd key": true
        });
        assert_eq!(pick("$", &v), std::slice::from_ref(&v));
        assert_eq!(pick("$.value[*].id", &v), [json!(1), json!(2)]);
        assert_eq!(pick("$.value[1].id", &v), [json!(2)]);
        assert_eq!(pick("$.value[*].from.address", &v), [json!("a")]);
        assert_eq!(pick("$['@odata.nextLink']", &v), [json!("n")]);
        assert_eq!(pick("$['odd key']", &v), [json!(true)]);
        assert!(pick("$.missing[9].x", &v).is_empty());
    }

    #[test]
    fn refuses_everything_that_is_not_a_plain_step() {
        for bad in [
            "",
            "value",
            "$value",
            "$..id",
            "$.",
            "$.a.",
            "$[",
            "$[]",
            "$[-1]",
            "$[0:2]",
            "$[?(@.a)]",
            "$[(1)]",
            "$['a",
            "$['']",
            "$.a b",
            "$.*",
            "$[99999999999999999999999]",
        ] {
            assert!(JsonPath::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(
            JsonPath::parse(&format!("$.{}", "a".repeat(MAX_PATH_BYTES))),
            Err(JsonPathError::TooLong)
        );
        assert_eq!(
            JsonPath::parse(&format!("${}", ".a".repeat(MAX_STEPS + 1))),
            Err(JsonPathError::TooLong)
        );
        assert_eq!(JsonPath::parse("$[*][*][*]"), Err(JsonPathError::TooLong));
    }

    #[test]
    fn a_path_stops_at_the_node_limit() {
        let wide = json!([vec![0; MAX_NODES], vec![0; 1]]);
        let path = JsonPath::parse("$[*][*]").unwrap();
        assert_eq!(path.select(&wide), Err(JsonPathError::TooManyNodes));
        assert_eq!(path.select(&json!([[1], [2]])).unwrap().len(), 2);
    }
}
