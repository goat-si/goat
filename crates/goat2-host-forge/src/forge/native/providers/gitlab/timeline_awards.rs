//! GraphQL award pages (`gitLabAwardEmoji.ts`, `awardsPage`).
use super::super::{Call, api::GlError};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const QUERY: &str = "query($fullPath: ID!, $iid: String!, $cursor: String) {\n  currentUser { username }\n  project(fullPath: $fullPath) {\n    mergeRequest(iid: $iid) {\n      awardEmoji { nodes { name user { username } } }\n      notes(first: 100, after: $cursor) {\n        pageInfo { hasNextPage endCursor }\n        nodes { id author { username bot } lastEditedAt lastEditedBy { username } resolved awardEmoji { nodes { name user { username } } } }\n      }\n    }\n  }\n}";
#[derive(Default)]
pub(super) struct Awards {
    pub reactions: Vec<Value>,
    notes: HashMap<String, Vec<Value>>,
    edits: HashMap<String, String>,
    bots: HashSet<String>,
}
fn text(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty())
}
fn reactions(v: &Value, viewer: Option<&str>) -> Vec<Value> {
    let mut result: Vec<Value> = vec![];
    for node in v["nodes"].as_array().into_iter().flatten() {
        let Some(name) = text(&node["name"]) else {
            continue;
        };
        let content = match name.to_lowercase().as_str() {
            "thumbsup" => "thumbs-up",
            "thumbsdown" => "thumbs-down",
            "laughing" => "laugh",
            "tada" => "hooray",
            "confused" => "confused",
            "heart" => "heart",
            "rocket" => "rocket",
            "eyes" => "eyes",
            _ => continue,
        };
        let Some(user) = text(&node["user"]["username"]) else {
            continue;
        };
        let index = match result.iter().position(|x| x["content"] == content) {
            Some(i) => i,
            None => {
                result.push(
                    json!({"content":content,"count":0,"actors":[],"viewerHasReacted":false}),
                );
                result.len() - 1
            }
        };
        let item = &mut result[index];
        item["count"] = json!(item["count"].as_i64().unwrap_or(0) + 1);
        if viewer.is_some_and(|v| v.eq_ignore_ascii_case(user)) {
            item["viewerHasReacted"] = json!(true);
        } else if let Some(actors) = item["actors"].as_array_mut() {
            actors.push(json!(user));
        }
    }
    result
}
fn nullable(v: &Value, check: impl Fn(&Value) -> bool) -> bool {
    v.is_null() || check(v)
}
fn string_field(v: &Value, k: &str) -> bool {
    nullable(&v[k], Value::is_string)
}
fn user(v: &Value, bot: bool) -> bool {
    nullable(v, |u| {
        u.is_object()
            && string_field(u, "username")
            && (!bot || nullable(&u["bot"], Value::is_boolean))
    })
}
fn award_nodes(v: &Value) -> bool {
    nullable(v, |v| {
        v.is_object()
            && nullable(&v["nodes"], |ns| {
                ns.as_array().is_some_and(|a| {
                    a.iter().all(|n| {
                        nullable(n, |n| {
                            n.is_object() && string_field(n, "name") && user(&n["user"], false)
                        })
                    })
                })
            })
    })
}
fn valid_page(v: &Value) -> bool {
    let Some(data) = v.get("data").filter(|v| v.is_object()) else {
        return false;
    };
    user(&data["currentUser"], false)
        && data.get("project").is_some_and(|p| {
            nullable(p, |p| {
                p.is_object()
                    && p.get("mergeRequest").is_some_and(|mr| {
                        nullable(mr, |mr| {
                            if !mr.is_object() || !award_nodes(&mr["awardEmoji"]) {
                                return false;
                            }
                            nullable(&mr["notes"], |notes| {
                                if !notes.is_object() {
                                    return false;
                                }
                                let info = &notes["pageInfo"];
                                if notes.get("pageInfo").is_some()
                                    && (!info.is_object()
                                        || info.get("hasNextPage").is_some_and(|x| !x.is_boolean())
                                        || !string_field(info, "endCursor"))
                                {
                                    return false;
                                }
                                notes["nodes"].as_array().is_some_and(|rows| {
                                    rows.iter().all(|n| {
                                        nullable(n, |n| {
                                            n.is_object()
                                                && string_field(n, "id")
                                                && string_field(n, "lastEditedAt")
                                                && user(&n["author"], true)
                                                && user(&n["lastEditedBy"], false)
                                                && nullable(&n["resolved"], Value::is_boolean)
                                                && award_nodes(&n["awardEmoji"])
                                        })
                                    })
                                })
                            })
                        })
                    })
            })
        })
}
pub(super) async fn read(call: &Call) -> Result<Awards, GlError> {
    let mut result = Awards::default();
    let mut cursor: Option<String> = None;
    for page in 0..10 {
        let answer = call.api.graphql(QUERY,json!({"fullPath":call.key.repository,"iid":call.key.number.to_string(),"cursor":cursor})).await?.json()?;
        if !valid_page(&answer) {
            return Err(GlError::Decode);
        }
        let data = answer
            .get("data")
            .filter(|x| x.is_object())
            .ok_or(GlError::Decode)?;
        let viewer = text(&data["currentUser"]["username"]);
        let mr = &data["project"]["mergeRequest"];
        if page == 0 {
            result.reactions = reactions(&mr["awardEmoji"], viewer);
        }
        if let Some(notes) = mr["notes"]["nodes"].as_array() {
            for n in notes {
                if n["author"]["bot"] == true
                    && let Some(name) = text(&n["author"]["username"])
                {
                    result.bots.insert(name.to_lowercase());
                }
                let Some(id) = text(&n["id"])
                    .and_then(|s| s.rsplit('/').next())
                    .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                else {
                    continue;
                };
                let rs = reactions(&n["awardEmoji"], viewer);
                if !rs.is_empty() {
                    result.notes.insert(id.to_owned(), rs);
                }
                if n["resolved"] != true
                    && text(&n["lastEditedBy"]["username"]).is_some()
                    && let Some(at) = text(&n["lastEditedAt"])
                {
                    result.edits.insert(id.to_owned(), at.to_owned());
                }
            }
        } else if !mr["notes"].is_null() {
            return Err(GlError::Decode);
        }
        cursor = if mr["notes"]["pageInfo"]["hasNextPage"] == true {
            text(&mr["notes"]["pageInfo"]["endCursor"]).map(str::to_owned)
        } else {
            None
        };
        if cursor.is_none() {
            break;
        }
    }
    Ok(result)
}
impl Awards {
    pub fn decorate(&self, comment: &mut Value, url: Option<&str>) {
        let id = comment["id"].as_str().unwrap_or("").to_owned();
        comment["url"] = json!(url.map(|s| format!("{s}#note_{id}")));
        comment["reactions"] = json!(self.notes.get(&id).cloned().unwrap_or_default());
        if let Some(at) = self.edits.get(&id) {
            comment["editedAt"] = json!(at);
        }
        if comment["author"]["login"]
            .as_str()
            .is_some_and(|s| self.bots.contains(&s.to_lowercase()))
        {
            comment["author"]["isBot"] = json!(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn groups_reactions_and_marks_the_viewer_case_insensitively() {
        let input = json!({"nodes":[{"name":"thumbsup","user":{"username":"ALICE"}},{"name":"thumbsup","user":{"username":"bob"}},{"name":"unknown","user":{"username":"eve"}}]});
        assert_eq!(
            reactions(&input, Some("alice")),
            vec![json!({"content":"thumbs-up","count":2,"actors":["bob"],"viewerHasReacted":true})]
        );
    }
    #[test]
    fn rejects_invalid_graphql_nodes() {
        assert!(!valid_page(
            &json!({"data":{"project":{"mergeRequest":{"notes":{"nodes":"bad"}}}}})
        ));
    }
}
