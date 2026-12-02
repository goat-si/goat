mod remote_cards {
    include!("../remote_cards_tests.rs");
}
mod peer_router {
    include!("../peer_tests.rs");
}
mod phones_feed {
    include!("../phones_feed_tests.rs");
}

mod helpers;

mod attention;
mod auth_and_cards;
mod backpressure;
mod cards_resume;
mod extra;
mod frame_caps;
mod inbox;
mod live_streams;
mod replace_sub;
mod skills_and_relay;
mod terminal;
mod thread_replay;
mod thread_resume;
mod workspace;

// Re-export ws internals, common test imports, and shared helpers to every child test module
// (including the untouched `include!`d sibling test files) via `use super::*;`.
pub(in crate::ws::tests) use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

pub(in crate::ws::tests) use crate::{
    api::{BotProfile, CardUpdate, CommandValue, ThreadLive, WsHost},
    store::{LaneAStore, ThreadStore},
};
pub(in crate::ws::tests) use futures_util::{SinkExt, StreamExt};
pub(in crate::ws::tests) use goat2_contracts::{
    Epoch, HostFrame, ItemId, LogEvent, LogLine, MachineRef, ResetReason, ThreadCard,
    ThreadChanged, ThreadCreated, ThreadCursor, ThreadId, TurnItem, limits,
};
pub(in crate::ws::tests) use serde_json::{Value, json};
pub(in crate::ws::tests) use tokio::sync::{broadcast, mpsc};
pub(in crate::ws::tests) use tokio_tungstenite::{
    WebSocketStream, tungstenite::Message as ClientMessage,
};

pub(in crate::ws::tests) use super::*;
pub(in crate::ws::tests) use attention::{add_attention, sequences};
pub(in crate::ws::tests) use backpressure::subscribe_to_snapshot;
pub(in crate::ws::tests) use frame_caps::over_cap_error;
pub(in crate::ws::tests) use helpers::*;
pub(in crate::ws::tests) use inbox::{inbox_frames_before_a_command, inbox_ids};
pub(in crate::ws::tests) use thread_replay::Racing;
pub(in crate::ws::tests) use workspace::WORKSPACE_TESTS;
