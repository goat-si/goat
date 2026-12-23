//! Structured context mentions (`tab`, `app`, `window`, `thread`, `bot`) attached to composer inputs.

use std::collections::HashMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Maximum number of context records attached to a single composer input.
pub const MAX_COMPOSER_CONTEXT_RECORDS: usize = 32;
/// Maximum character count for a `mentionId`.
pub const MAX_CONTEXT_ID_CHARS: usize = 128;
/// Maximum character count for display label fields (`title`, `name`, `appName`, `windowTitle`).
pub const MAX_CONTEXT_LABEL_CHARS: usize = 200;
/// Maximum character count for identifier/URL fields (`tabId`, `appBundleId`, `windowId`,
/// `threadId`, `url`, `environmentId`, `browserInstanceId`).
pub const MAX_CONTEXT_FIELD_CHARS: usize = 2048;

/// One structured context reference attached to a composer message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ComposerContextRecord {
    Tab {
        #[serde(rename = "mentionId")]
        mention_id: String,
        #[serde(rename = "tabId")]
        tab_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        url: Option<String>,
        #[serde(
            default,
            rename = "environmentId",
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional)]
        environment_id: Option<String>,
        #[serde(
            default,
            rename = "browserInstanceId",
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional)]
        browser_instance_id: Option<String>,
    },
    App {
        #[serde(rename = "mentionId")]
        mention_id: String,
        #[serde(rename = "appBundleId")]
        app_bundle_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        name: Option<String>,
    },
    Window {
        #[serde(rename = "mentionId")]
        mention_id: String,
        #[serde(rename = "appBundleId")]
        app_bundle_id: String,
        #[serde(rename = "windowId")]
        window_id: String,
        #[serde(default, rename = "appName", skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        app_name: Option<String>,
        #[serde(
            default,
            rename = "windowTitle",
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional)]
        window_title: Option<String>,
    },
    Thread {
        #[serde(rename = "mentionId")]
        mention_id: String,
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        title: Option<String>,
        /// Origin machine of a remote mentioned thread (same [`crate::MachineRef`] identity carried
        /// by remote `ThreadCard`s since L1 S2). Absent for local threads; additive so older hosts
        /// ignore it cleanly.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        /// The bot whose own chat this thread is, when the person picked it as a bot. Display
        /// identity only: the record stays context, and only [Self::Bot] addresses a message.
        #[serde(default, rename = "botId", skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        bot_id: Option<String>,
        /// Display snapshot of that bot's name when it was picked.
        #[serde(default, rename = "botName", skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        bot_name: Option<String>,
    },
    /// The bot a person's bot-chat message is addressed to (`@<bot>` picked in the composer). Not context: the host
    /// consumes it on `send_input` and delivers the message, as the person's own input, to that bot's session thread
    /// (or keeps it in the chat when it names the chat's own bot). An unknown or archived bot is refused and nothing is
    /// written; at most one per message, and only `send_input` on a bot chat takes it. A host without this kind refuses
    /// the frame, so a client never sends it to an older host by mistake into the current bot.
    Bot {
        #[serde(rename = "mentionId")]
        mention_id: String,
        #[serde(rename = "botId")]
        bot_id: String,
        /// Display snapshot of the bot's name when it was picked.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        name: Option<String>,
    },
}

impl ComposerContextRecord {
    /// A thread mention with no bot identity.
    pub fn thread(
        mention_id: impl Into<String>,
        thread_id: impl Into<String>,
        title: Option<&str>,
        machine: Option<crate::MachineRef>,
    ) -> Self {
        Self::Thread {
            mention_id: mention_id.into(),
            thread_id: thread_id.into(),
            title: title.map(str::to_owned),
            machine,
            bot_id: None,
            bot_name: None,
        }
    }

    /// Returns this record's `mentionId`.
    pub fn mention_id(&self) -> &str {
        match self {
            Self::Tab { mention_id, .. }
            | Self::App { mention_id, .. }
            | Self::Window { mention_id, .. }
            | Self::Thread { mention_id, .. }
            | Self::Bot { mention_id, .. } => mention_id,
        }
    }

    /// The bot this record addresses the message to, when it is a [Self::Bot] record.
    pub fn bot_target(&self) -> Option<&str> {
        match self {
            Self::Bot { bot_id, .. } => Some(bot_id),
            _ => None,
        }
    }
}

fn validate_mention_id(value: &str, index: usize) -> Result<(), String> {
    if value.is_empty() {
        return Err(format!(
            "contextRecords[{index}].mentionId must be non-empty"
        ));
    }
    if value.chars().count() > MAX_CONTEXT_ID_CHARS {
        return Err(format!(
            "contextRecords[{index}].mentionId exceeds {MAX_CONTEXT_ID_CHARS} chars"
        ));
    }
    if !value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(format!(
            "contextRecords[{index}].mentionId contains invalid characters"
        ));
    }
    Ok(())
}

fn validate_required_field(field: &str, value: &str, index: usize) -> Result<(), String> {
    if value.is_empty() || value.trim().is_empty() {
        return Err(format!("contextRecords[{index}].{field} must be non-empty"));
    }
    if value.chars().count() > MAX_CONTEXT_FIELD_CHARS {
        return Err(format!(
            "contextRecords[{index}].{field} exceeds {MAX_CONTEXT_FIELD_CHARS} chars"
        ));
    }
    if value.chars().any(char::is_control) {
        return Err(format!(
            "contextRecords[{index}].{field} contains control characters"
        ));
    }
    Ok(())
}

fn validate_optional_field(field: &str, value: Option<&str>, index: usize) -> Result<(), String> {
    let Some(value) = value else {
        return Ok(());
    };
    if value.is_empty() || value.trim().is_empty() {
        return Err(format!(
            "contextRecords[{index}].{field} must be non-empty when present"
        ));
    }
    if value.chars().count() > MAX_CONTEXT_FIELD_CHARS {
        return Err(format!(
            "contextRecords[{index}].{field} exceeds {MAX_CONTEXT_FIELD_CHARS} chars"
        ));
    }
    if value.chars().any(char::is_control) {
        return Err(format!(
            "contextRecords[{index}].{field} contains control characters"
        ));
    }
    Ok(())
}

fn validate_optional_label(field: &str, value: Option<&str>, index: usize) -> Result<(), String> {
    let Some(value) = value else {
        return Ok(());
    };
    if value.chars().count() > MAX_CONTEXT_LABEL_CHARS {
        return Err(format!(
            "contextRecords[{index}].{field} exceeds {MAX_CONTEXT_LABEL_CHARS} chars"
        ));
    }
    if value.chars().any(char::is_control) {
        return Err(format!(
            "contextRecords[{index}].{field} contains control characters"
        ));
    }
    Ok(())
}

/// Validates a slice of [`ComposerContextRecord`] items for size, character bounds,
/// control-character safety, and `mentionId` uniqueness.
pub fn validate_composer_context_records(records: &[ComposerContextRecord]) -> Result<(), String> {
    if records.len() > MAX_COMPOSER_CONTEXT_RECORDS {
        return Err(format!(
            "contextRecords has {} entries, exceeding limit of {MAX_COMPOSER_CONTEXT_RECORDS}",
            records.len()
        ));
    }
    let mut seen: HashMap<&str, &ComposerContextRecord> = HashMap::with_capacity(records.len());
    for (index, record) in records.iter().enumerate() {
        let mention_id = record.mention_id();
        validate_mention_id(mention_id, index)?;
        match record {
            ComposerContextRecord::Tab {
                tab_id,
                title,
                url,
                environment_id,
                browser_instance_id,
                ..
            } => {
                validate_required_field("tabId", tab_id, index)?;
                validate_optional_label("title", title.as_deref(), index)?;
                validate_optional_field("url", url.as_deref(), index)?;
                validate_optional_field("environmentId", environment_id.as_deref(), index)?;
                validate_optional_field(
                    "browserInstanceId",
                    browser_instance_id.as_deref(),
                    index,
                )?;
            }
            ComposerContextRecord::App {
                app_bundle_id,
                name,
                ..
            } => {
                validate_required_field("appBundleId", app_bundle_id, index)?;
                validate_optional_label("name", name.as_deref(), index)?;
            }
            ComposerContextRecord::Window {
                app_bundle_id,
                window_id,
                app_name,
                window_title,
                ..
            } => {
                validate_required_field("appBundleId", app_bundle_id, index)?;
                validate_required_field("windowId", window_id, index)?;
                validate_optional_label("appName", app_name.as_deref(), index)?;
                validate_optional_label("windowTitle", window_title.as_deref(), index)?;
            }
            ComposerContextRecord::Thread {
                thread_id,
                title,
                machine,
                bot_id,
                bot_name,
                ..
            } => {
                validate_required_field("threadId", thread_id, index)?;
                validate_optional_label("title", title.as_deref(), index)?;
                validate_optional_field("botId", bot_id.as_deref(), index)?;
                validate_optional_label("botName", bot_name.as_deref(), index)?;
                if let Some(machine) = machine {
                    if !crate::machine::valid_id(&machine.node_id) {
                        return Err(format!("contextRecords[{index}].machine.nodeId is invalid"));
                    }
                    if crate::machine::clean(&machine.name).is_none() {
                        return Err(format!("contextRecords[{index}].machine.name is invalid"));
                    }
                }
            }
            // The host consumes a person's `bot` record on send_input before validating the rest
            // (goat2-host-channels bot_address::route_bot_target); one that is still here was not routed.
            ComposerContextRecord::Bot { .. } => {
                return Err(format!(
                    "contextRecords[{index}] addresses a bot: only a person's send_input in a bot chat takes one"
                ));
            }
        }
        if let Some(existing) = seen.insert(mention_id, record)
            && *existing != *record
        {
            return Err(format!(
                "contextRecords[{index}] has conflicting duplicate mentionId {mention_id:?}"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn serde_round_trips_all_variants_and_omits_none_fields() {
        let cases = [
            (
                ComposerContextRecord::Tab {
                    mention_id: "tab_1".into(),
                    tab_id: "t-42".into(),
                    title: Some("GOAT Dashboard".into()),
                    url: Some("https://example.com/dashboard".into()),
                    environment_id: Some("env_local".into()),
                    browser_instance_id: Some("bi_1".into()),
                },
                json!({
                    "kind": "tab",
                    "mentionId": "tab_1",
                    "tabId": "t-42",
                    "title": "GOAT Dashboard",
                    "url": "https://example.com/dashboard",
                    "environmentId": "env_local",
                    "browserInstanceId": "bi_1",
                }),
            ),
            (
                ComposerContextRecord::Tab {
                    mention_id: "tab_min".into(),
                    tab_id: "t-1".into(),
                    title: None,
                    url: None,
                    environment_id: None,
                    browser_instance_id: None,
                },
                json!({
                    "kind": "tab",
                    "mentionId": "tab_min",
                    "tabId": "t-1",
                }),
            ),
            (
                ComposerContextRecord::App {
                    mention_id: "app-1".into(),
                    app_bundle_id: "com.apple.Safari".into(),
                    name: Some("Safari".into()),
                },
                json!({
                    "kind": "app",
                    "mentionId": "app-1",
                    "appBundleId": "com.apple.Safari",
                    "name": "Safari",
                }),
            ),
            (
                ComposerContextRecord::App {
                    mention_id: "app_min".into(),
                    app_bundle_id: "com.apple.Finder".into(),
                    name: None,
                },
                json!({
                    "kind": "app",
                    "mentionId": "app_min",
                    "appBundleId": "com.apple.Finder",
                }),
            ),
            (
                ComposerContextRecord::Window {
                    mention_id: "win_1".into(),
                    app_bundle_id: "com.apple.Terminal".into(),
                    window_id: "win-99".into(),
                    app_name: Some("Terminal".into()),
                    window_title: Some("zsh — goat2".into()),
                },
                json!({
                    "kind": "window",
                    "mentionId": "win_1",
                    "appBundleId": "com.apple.Terminal",
                    "windowId": "win-99",
                    "appName": "Terminal",
                    "windowTitle": "zsh — goat2",
                }),
            ),
            (
                ComposerContextRecord::Window {
                    mention_id: "win_min".into(),
                    app_bundle_id: "com.apple.Terminal".into(),
                    window_id: "win-1".into(),
                    app_name: None,
                    window_title: None,
                },
                json!({
                    "kind": "window",
                    "mentionId": "win_min",
                    "appBundleId": "com.apple.Terminal",
                    "windowId": "win-1",
                }),
            ),
            (
                ComposerContextRecord::thread("thr_1", "thread-abc", Some("Fix parser"), None),
                json!({
                    "kind": "thread",
                    "mentionId": "thr_1",
                    "threadId": "thread-abc",
                    "title": "Fix parser",
                }),
            ),
            (
                ComposerContextRecord::thread(
                    "thr_remote",
                    "thread-abc",
                    Some("Studio thread"),
                    Some(crate::MachineRef {
                        node_id: "mac-studio-1".into(),
                        name: "Mac Studio".into(),
                    }),
                ),
                json!({
                    "kind": "thread",
                    "mentionId": "thr_remote",
                    "threadId": "thread-abc",
                    "title": "Studio thread",
                    "machine": {
                        "nodeId": "mac-studio-1",
                        "name": "Mac Studio",
                    },
                }),
            ),
            (
                ComposerContextRecord::thread("thr_min", "thread-xyz", None, None),
                json!({
                    "kind": "thread",
                    "mentionId": "thr_min",
                    "threadId": "thread-xyz",
                }),
            ),
            (
                ComposerContextRecord::Bot {
                    mention_id: "bot-target".into(),
                    bot_id: "bot_shuffle".into(),
                    name: Some("셔플".into()),
                },
                json!({
                    "kind": "bot",
                    "mentionId": "bot-target",
                    "botId": "bot_shuffle",
                    "name": "셔플",
                }),
            ),
        ];

        for (record, expected_json) in cases {
            let encoded = serde_json::to_value(&record).unwrap();
            assert_eq!(encoded, expected_json);
            let decoded: ComposerContextRecord = serde_json::from_value(encoded).unwrap();
            assert_eq!(decoded, record);
            assert_eq!(
                decoded.mention_id(),
                expected_json["mentionId"].as_str().unwrap()
            );
        }
    }

    #[test]
    fn validation_accepts_valid_records_and_exact_duplicates() {
        let tab = ComposerContextRecord::Tab {
            mention_id: "ctx_A1-b".into(),
            tab_id: "tab-1".into(),
            title: Some("Docs".into()),
            url: Some("https://docs.example.com".into()),
            environment_id: Some("env-1".into()),
            browser_instance_id: Some("bi-1".into()),
        };
        let thread = ComposerContextRecord::thread("ctx_2", "thr-2", Some(""), None);
        let remote_thread = ComposerContextRecord::thread(
            "ctx_3",
            "thr-2",
            Some("Remote copy"),
            Some(crate::MachineRef {
                node_id: "studio-1".into(),
                name: "Mac Studio".into(),
            }),
        );
        assert!(validate_composer_context_records(&[]).is_ok());
        assert!(
            validate_composer_context_records(&[tab.clone(), tab, thread, remote_thread]).is_ok()
        );
    }

    #[test]
    fn validation_rejects_too_many_records() {
        let records: Vec<_> = (0..=MAX_COMPOSER_CONTEXT_RECORDS)
            .map(|i| ComposerContextRecord::thread(format!("m_{i}"), format!("t-{i}"), None, None))
            .collect();
        assert!(validate_composer_context_records(&records).is_err());
    }

    #[test]
    fn validation_rejects_bad_mention_id() {
        for bad_id in [
            "".to_owned(),
            "has space".to_owned(),
            "bad.dot".to_owned(),
            "bad/slash".to_owned(),
            "bad:colon".to_owned(),
            "é".to_owned(),
            "a".repeat(MAX_CONTEXT_ID_CHARS + 1),
        ] {
            let record = ComposerContextRecord::App {
                mention_id: bad_id.clone(),
                app_bundle_id: "com.example.App".into(),
                name: None,
            };
            assert!(
                validate_composer_context_records(&[record]).is_err(),
                "expected bad mentionId {bad_id:?} to fail"
            );
        }
    }

    #[test]
    fn validation_rejects_blank_oversized_and_control_char_fields() {
        // Blank / whitespace required target ID
        assert!(
            validate_composer_context_records(&[ComposerContextRecord::Tab {
                mention_id: "m1".into(),
                tab_id: "   ".into(),
                title: None,
                url: None,
                environment_id: None,
                browser_instance_id: None,
            }])
            .is_err()
        );

        // Oversized required target ID
        assert!(
            validate_composer_context_records(&[ComposerContextRecord::thread(
                "m1",
                "x".repeat(MAX_CONTEXT_FIELD_CHARS + 1),
                None,
                None
            )])
            .is_err()
        );

        // Invalid machine ref on remote thread record
        assert!(
            validate_composer_context_records(&[ComposerContextRecord::thread(
                "m1",
                "t-1",
                None,
                Some(crate::MachineRef {
                    node_id: "bad node id".into(),
                    name: "Mac Studio".into(),
                })
            )])
            .is_err()
        );
        assert!(
            validate_composer_context_records(&[ComposerContextRecord::thread(
                "m1",
                "t-1",
                None,
                Some(crate::MachineRef {
                    node_id: "studio-1".into(),
                    name: "   ".into(),
                })
            )])
            .is_err()
        );

        // Control chars in required target ID
        assert!(
            validate_composer_context_records(&[ComposerContextRecord::Window {
                mention_id: "m1".into(),
                app_bundle_id: "com.apple.Safari".into(),
                window_id: "win\n1".into(),
                app_name: None,
                window_title: None,
            }])
            .is_err()
        );

        // Empty optional url / environmentId / browserInstanceId
        for bad_tab in [
            ComposerContextRecord::Tab {
                mention_id: "m1".into(),
                tab_id: "t1".into(),
                title: None,
                url: Some(String::new()),
                environment_id: None,
                browser_instance_id: None,
            },
            ComposerContextRecord::Tab {
                mention_id: "m1".into(),
                tab_id: "t1".into(),
                title: None,
                url: None,
                environment_id: Some(" ".into()),
                browser_instance_id: None,
            },
            ComposerContextRecord::Tab {
                mention_id: "m1".into(),
                tab_id: "t1".into(),
                title: None,
                url: None,
                environment_id: None,
                browser_instance_id: Some("bi\0id".into()),
            },
            ComposerContextRecord::Tab {
                mention_id: "m1".into(),
                tab_id: "t1".into(),
                title: None,
                url: Some("u".repeat(MAX_CONTEXT_FIELD_CHARS + 1)),
                environment_id: None,
                browser_instance_id: None,
            },
        ] {
            assert!(validate_composer_context_records(&[bad_tab]).is_err());
        }

        // Oversized and control-char labels (NUL, C0, C1)
        for bad_label in [
            "a".repeat(MAX_CONTEXT_LABEL_CHARS + 1),
            "hello\0world".into(),
            "line1\nline2".into(),
            "c1\u{0085}ctrl".into(),
        ] {
            assert!(
                validate_composer_context_records(&[ComposerContextRecord::App {
                    mention_id: "m1".into(),
                    app_bundle_id: "com.apple.Safari".into(),
                    name: Some(bad_label.clone()),
                }])
                .is_err()
            );
            assert!(
                validate_composer_context_records(&[ComposerContextRecord::Window {
                    mention_id: "m1".into(),
                    app_bundle_id: "com.apple.Safari".into(),
                    window_id: "w1".into(),
                    app_name: Some(bad_label.clone()),
                    window_title: None,
                }])
                .is_err()
            );
            assert!(
                validate_composer_context_records(&[ComposerContextRecord::Window {
                    mention_id: "m1".into(),
                    app_bundle_id: "com.apple.Safari".into(),
                    window_id: "w1".into(),
                    app_name: None,
                    window_title: Some(bad_label),
                }])
                .is_err()
            );
        }
    }

    #[test]
    fn validation_rejects_conflicting_duplicate_mention_id() {
        let a = ComposerContextRecord::Tab {
            mention_id: "dup_1".into(),
            tab_id: "tab-1".into(),
            title: Some("First".into()),
            url: None,
            environment_id: None,
            browser_instance_id: None,
        };
        let b = ComposerContextRecord::Tab {
            mention_id: "dup_1".into(),
            tab_id: "tab-2".into(),
            title: Some("Second".into()),
            url: None,
            environment_id: None,
            browser_instance_id: None,
        };
        assert!(validate_composer_context_records(&[a, b]).is_err());
    }

    #[test]
    fn thread_machine_is_absent_only_and_open_for_old_hosts() {
        // Explicit `machine: null` is refused on deserialization (absent-only contract).
        let null_machine = json!({
            "kind": "thread",
            "mentionId": "thr_1",
            "threadId": "t-1",
            "machine": null,
        });
        assert!(serde_json::from_value::<ComposerContextRecord>(null_machine).is_err());

        // Unknown additive fields on ComposerContextRecord are ignored cleanly so older hosts
        // deserialize records from newer clients without failing.
        let with_unknown = json!({
            "kind": "thread",
            "mentionId": "thr_1",
            "threadId": "t-1",
            "futureField": { "x": 1 },
        });
        let decoded: ComposerContextRecord = serde_json::from_value(with_unknown).unwrap();
        assert_eq!(
            decoded,
            ComposerContextRecord::thread("thr_1", "t-1", None, None)
        );
    }

    #[test]
    fn a_bot_record_names_its_bot_and_is_never_valid_context() {
        let bot = ComposerContextRecord::Bot {
            mention_id: "bot-target".into(),
            bot_id: "shuffle".into(),
            name: None,
        };
        assert_eq!(bot.bot_target(), Some("shuffle"));
        // The host consumes it before validating; one still here was not routed.
        let refused = validate_composer_context_records(&[bot]).unwrap_err();
        assert!(refused.contains("addresses a bot"), "{refused}");
        // A host that predates the kind refuses the record outright (strict tag), never reads it as another kind.
        let unknown = json!({ "kind": "future_kind", "mentionId": "x", "botId": "shuffle" });
        assert!(serde_json::from_value::<ComposerContextRecord>(unknown).is_err());
    }

    #[test]
    fn a_thread_mention_keeps_its_bot_and_stays_context() {
        let wire = json!({
            "kind": "thread", "mentionId": "t_1", "threadId": "thr_1", "title": "GOAT",
            "botId": "bot_1", "botName": "GOAT",
        });
        let record: ComposerContextRecord = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&record).unwrap(), wire);
        assert_eq!(record.bot_target(), None);
        assert!(validate_composer_context_records(&[record]).is_ok());

        for (bot_id, bot_name) in [
            (" ".to_owned(), "GOAT".to_owned()),
            ("bot\n1".to_owned(), "GOAT".to_owned()),
            ("bot_1".to_owned(), "x".repeat(MAX_CONTEXT_LABEL_CHARS + 1)),
        ] {
            let bad = ComposerContextRecord::Thread {
                mention_id: "t_1".into(),
                thread_id: "thr_1".into(),
                title: None,
                machine: None,
                bot_id: Some(bot_id),
                bot_name: Some(bot_name),
            };
            assert!(validate_composer_context_records(&[bad]).is_err());
        }
    }
}
