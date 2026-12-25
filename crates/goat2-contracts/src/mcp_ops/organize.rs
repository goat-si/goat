//! MCP `thread.organize` input, action and result types.
use super::*;

/// MCP `thread.organize` (v1 apps/server/src/mcp/toolkits/thread/tools.ts:46-76 @916b5ccc1b2).
/// GOAT 2 adds `host`: the machine that owns the thread, omitted for this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(
    tag = "action",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ThreadOrganizeInput {
    Reparent {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        #[schemars(with = "ProjectText")]
        parent_thread_id: ThreadId,
        client_request_id: KeyedClientRequestId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    Unparent {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        client_request_id: KeyedClientRequestId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    /// Cut the thread off its parent or launcher for good: a top-level thread of its own that no
    /// longer wakes it or keeps it from being deleted.
    Detach {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        client_request_id: KeyedClientRequestId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    /// Move the thread and its side chats to a project of its machine; null takes it out of its
    /// project. The working folder follows.
    SetProject {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        #[schemars(with = "crate::serde_util::Nullable<ProjectText>")]
        project_id: Option<crate::ProjectId>,
        client_request_id: KeyedClientRequestId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    Pin {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "KeyedClientRequestId")]
        client_request_id: Option<KeyedClientRequestId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    Unpin {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "KeyedClientRequestId")]
        client_request_id: Option<KeyedClientRequestId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    Snooze {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        snoozed_until: IsoDateTime,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "KeyedClientRequestId")]
        client_request_id: Option<KeyedClientRequestId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    Unsnooze {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "KeyedClientRequestId")]
        client_request_id: Option<KeyedClientRequestId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    Settle {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "KeyedClientRequestId")]
        client_request_id: Option<KeyedClientRequestId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    Unsettle {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "KeyedClientRequestId")]
        client_request_id: Option<KeyedClientRequestId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    Archive {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "KeyedClientRequestId")]
        client_request_id: Option<KeyedClientRequestId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    Unarchive {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "KeyedClientRequestId")]
        client_request_id: Option<KeyedClientRequestId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
    MarkUnread {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "KeyedClientRequestId")]
        client_request_id: Option<KeyedClientRequestId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "McpHost")]
        host: Option<McpHost>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ThreadOrganizeInputRaw {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    thread_id: Option<ProjectText>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    parent_thread_id: Option<ProjectText>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nullable")]
    project_id: Option<Option<ProjectText>>,
    action: ThreadOrganizeAction,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    snoozed_until: Option<IsoDateTime>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    client_request_id: Option<KeyedClientRequestId>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    host: Option<McpHost>,
}
impl<'de> Deserialize<'de> for ThreadOrganizeInput {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = ThreadOrganizeInputRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid input"))?;
        let thread_id = raw.thread_id.map(|id| ThreadId::new(id.as_str()));
        let client_request_id = raw.client_request_id;
        let snoozed_until = raw.snoozed_until;
        let host = raw.host;
        if (raw.action != ThreadOrganizeAction::Snooze && snoozed_until.is_some())
            || (raw.action != ThreadOrganizeAction::Reparent && raw.parent_thread_id.is_some())
            || (raw.action != ThreadOrganizeAction::SetProject && raw.project_id.is_some())
        {
            return Err(de::Error::custom("invalid input"));
        }
        Ok(match raw.action {
            ThreadOrganizeAction::Reparent => Self::Reparent {
                thread_id,
                parent_thread_id: raw
                    .parent_thread_id
                    .map(|id| ThreadId::from(id.as_str()))
                    .ok_or_else(|| de::Error::custom("invalid input"))?,
                client_request_id: client_request_id
                    .ok_or_else(|| de::Error::custom("invalid input"))?,
                host,
            },
            ThreadOrganizeAction::Unparent => Self::Unparent {
                thread_id,
                client_request_id: client_request_id
                    .ok_or_else(|| de::Error::custom("invalid input"))?,
                host,
            },
            ThreadOrganizeAction::Detach => Self::Detach {
                thread_id,
                client_request_id: client_request_id
                    .ok_or_else(|| de::Error::custom("invalid input"))?,
                host,
            },
            ThreadOrganizeAction::SetProject => Self::SetProject {
                thread_id,
                project_id: raw
                    .project_id
                    .ok_or_else(|| de::Error::custom("invalid input"))?
                    .map(|id| crate::ProjectId::new(id.as_str())),
                client_request_id: client_request_id
                    .ok_or_else(|| de::Error::custom("invalid input"))?,
                host,
            },
            ThreadOrganizeAction::Pin => Self::Pin {
                thread_id,
                client_request_id,
                host,
            },
            ThreadOrganizeAction::Unpin => Self::Unpin {
                thread_id,
                client_request_id,
                host,
            },
            ThreadOrganizeAction::Snooze => Self::Snooze {
                thread_id,
                snoozed_until: snoozed_until.ok_or_else(|| de::Error::custom("invalid input"))?,
                client_request_id,
                host,
            },
            ThreadOrganizeAction::Unsnooze => Self::Unsnooze {
                thread_id,
                client_request_id,
                host,
            },
            ThreadOrganizeAction::Settle => Self::Settle {
                thread_id,
                client_request_id,
                host,
            },
            ThreadOrganizeAction::Unsettle => Self::Unsettle {
                thread_id,
                client_request_id,
                host,
            },
            ThreadOrganizeAction::Archive => Self::Archive {
                thread_id,
                client_request_id,
                host,
            },
            ThreadOrganizeAction::Unarchive => Self::Unarchive {
                thread_id,
                client_request_id,
                host,
            },
            ThreadOrganizeAction::MarkUnread => Self::MarkUnread {
                thread_id,
                client_request_id,
                host,
            },
        })
    }
}

impl ThreadOrganizeInput {
    /// The thread the action names; absent means the calling thread.
    pub fn thread_id(&self) -> Option<&ThreadId> {
        match self {
            Self::Reparent { thread_id, .. }
            | Self::Unparent { thread_id, .. }
            | Self::Detach { thread_id, .. }
            | Self::SetProject { thread_id, .. }
            | Self::Pin { thread_id, .. }
            | Self::Unpin { thread_id, .. }
            | Self::Snooze { thread_id, .. }
            | Self::Unsnooze { thread_id, .. }
            | Self::Settle { thread_id, .. }
            | Self::Unsettle { thread_id, .. }
            | Self::Archive { thread_id, .. }
            | Self::Unarchive { thread_id, .. }
            | Self::MarkUnread { thread_id, .. } => thread_id.as_ref(),
        }
    }

    /// The retry key of this call.
    pub fn client_request_id(&self) -> Option<&KeyedClientRequestId> {
        match self {
            Self::Reparent {
                client_request_id, ..
            }
            | Self::Unparent {
                client_request_id, ..
            }
            | Self::Detach {
                client_request_id, ..
            }
            | Self::SetProject {
                client_request_id, ..
            } => Some(client_request_id),
            Self::Pin {
                client_request_id, ..
            }
            | Self::Unpin {
                client_request_id, ..
            }
            | Self::Snooze {
                client_request_id, ..
            }
            | Self::Unsnooze {
                client_request_id, ..
            }
            | Self::Settle {
                client_request_id, ..
            }
            | Self::Unsettle {
                client_request_id, ..
            }
            | Self::Archive {
                client_request_id, ..
            }
            | Self::Unarchive {
                client_request_id, ..
            }
            | Self::MarkUnread {
                client_request_id, ..
            } => client_request_id.as_ref(),
        }
    }

    /// The machine that owns the thread; absent means this machine.
    pub fn host(&self) -> Option<&McpHost> {
        match self {
            Self::Reparent { host, .. }
            | Self::Unparent { host, .. }
            | Self::Detach { host, .. }
            | Self::SetProject { host, .. }
            | Self::Pin { host, .. }
            | Self::Unpin { host, .. }
            | Self::Snooze { host, .. }
            | Self::Unsnooze { host, .. }
            | Self::Settle { host, .. }
            | Self::Unsettle { host, .. }
            | Self::Archive { host, .. }
            | Self::Unarchive { host, .. }
            | Self::MarkUnread { host, .. } => host.as_ref(),
        }
    }

    /// The same action without its host: what the owning machine runs as its own call.
    pub fn without_host(mut self) -> Self {
        match &mut self {
            Self::Reparent { host, .. }
            | Self::Unparent { host, .. }
            | Self::Detach { host, .. }
            | Self::SetProject { host, .. }
            | Self::Pin { host, .. }
            | Self::Unpin { host, .. }
            | Self::Snooze { host, .. }
            | Self::Unsnooze { host, .. }
            | Self::Settle { host, .. }
            | Self::Unsettle { host, .. }
            | Self::Archive { host, .. }
            | Self::Unarchive { host, .. }
            | Self::MarkUnread { host, .. } => *host = None,
        }
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ThreadOrganizeAction {
    Reparent,
    Unparent,
    Detach,
    SetProject,
    Pin,
    Unpin,
    Snooze,
    Unsnooze,
    Settle,
    Unsettle,
    Archive,
    Unarchive,
    MarkUnread,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(untagged)]
pub enum ThreadOrganizeResult {
    Sequence {
        sequence: SafeInteger,
    },
    SettlesWhenTurnEnds {
        #[serde(rename = "settlesWhenTurnEnds")]
        #[ts(rename = "settlesWhenTurnEnds")]
        settles_when_turn_ends: TrueLiteral,
    },
}
