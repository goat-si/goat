//! The dedicated voice connection carries one ephemeral thread and one call.
//! Choose a transcript family on its first usable frame, before the SDP handoff.

use std::collections::{BTreeMap, VecDeque};

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{Notification, RealtimeNotification as Event, methods};
use crate::protocol::server::parse_notification;

const MAX_ITEMS: usize = 64;
const INVALID_ITEM: &str = "invalid realtime transcript item";

pub(crate) fn parse_item(method: &str, params: Value) -> Result<Notification, String> {
    let item = &params["item"];
    let content = match item["type"].as_str() {
        Some("transcriptSegment") => item,
        Some("frame") => {
            let channels = &item["channels"];
            let Some(voice) = channels
                .get("voiceTranscript")
                .or_else(|| channels.get("voice_transcript"))
            else {
                return Ok(Notification::Unknown {
                    method: method.into(),
                });
            };
            voice
        }
        Some(_) => {
            return Ok(Notification::Unknown {
                method: method.into(),
            });
        }
        None => return Err(INVALID_ITEM.into()),
    };
    let role = content["role"]
        .as_str()
        .filter(|r| matches!(*r, "user" | "assistant"))
        .ok_or(INVALID_ITEM)?;
    let id = item["id"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .ok_or(INVALID_ITEM)?;
    Ok(Notification::Realtime(Event::ItemTranscript {
        thread_id: params["threadId"].as_str().ok_or(INVALID_ITEM)?.into(),
        item_id: id.into(),
        role: role.into(),
        text: content["text"].as_str().ok_or(INVALID_ITEM)?.into(),
        done: method == methods::THREAD_REALTIME_ITEM_COMPLETED,
    }))
}

#[derive(Default)]
pub(crate) struct Transcripts {
    item_family: Option<bool>,
    session_id: Option<String>,
    roles: BTreeMap<String, String>,
    // A bounded replay window. Keep digests so corrections can pass through
    // without retaining completed speech in the reader.
    completed: VecDeque<(String, String, [u8; 32])>,
}

impl Transcripts {
    pub(crate) fn decode(
        &mut self,
        thread_id: &str,
        method: &str,
        params: Value,
    ) -> Result<Option<Event>, &'static str> {
        match method {
            methods::THREAD_REALTIME_ITEM_TRANSCRIPT_DELTA => {
                let id = params["itemId"].as_str().ok_or(INVALID_ITEM)?;
                let Some(role) = self.roles.get(id) else {
                    // A late delta cannot reopen a sealed item or establish a role.
                    return Ok(None);
                };
                let text = params["delta"].as_str().ok_or(INVALID_ITEM)?;
                return Ok((!text.is_empty()).then(|| Event::ItemTranscript {
                    thread_id: thread_id.into(),
                    item_id: id.into(),
                    role: role.clone(),
                    text: text.into(),
                    done: false,
                }));
            }
            methods::THREAD_REALTIME_ITEM_STARTED | methods::THREAD_REALTIME_ITEM_COMPLETED => {
                if self.item_family == Some(false) {
                    return Ok(None);
                }
                let sid = params["item"]["realtimeSessionId"]
                    .as_str()
                    .map(str::to_owned);
                let Notification::Realtime(event) =
                    parse_item(method, params).map_err(|_| INVALID_ITEM)?
                else {
                    return Ok(None);
                };
                if let Some(sid) = sid
                    && self.session_id.get_or_insert(sid.clone()) != &sid
                {
                    return Ok(None);
                }
                self.item_family = Some(true);
                return self.accept_item(event);
            }
            methods::THREAD_REALTIME_TRANSCRIPT_DELTA
            | methods::THREAD_REALTIME_TRANSCRIPT_DONE
                if self.item_family == Some(true) =>
            {
                return Ok(None);
            }
            _ => {}
        }
        let event = match parse_notification(method, params) {
            Notification::Realtime(event) => event,
            Notification::Malformed { .. } => return Err("invalid realtime notification"),
            _ => return Ok(None),
        };
        match &event {
            Event::Started {
                realtime_session_id: Some(sid),
                ..
            } if self.session_id.get_or_insert_with(|| sid.clone()) != sid => {
                return Err("realtime session changed during call");
            }
            Event::TranscriptDelta { .. } | Event::TranscriptDone { .. } => {
                self.item_family = Some(false);
            }
            _ => {}
        }
        Ok(Some(event))
    }

    fn accept_item(&mut self, event: Event) -> Result<Option<Event>, &'static str> {
        let Event::ItemTranscript {
            item_id,
            role,
            text,
            done,
            ..
        } = &event
        else {
            return Ok(None);
        };
        if let Some(active) = self.roles.get(item_id) {
            if active != role {
                return Err("realtime transcript role changed");
            }
            if !done {
                return Ok(None);
            }
        }
        let prior = self.completed.iter_mut().find(|(id, ..)| id == item_id);
        if *done {
            let digest: [u8; 32] = Sha256::digest(text.as_bytes()).into();
            if let Some((_, speaker, previous)) = prior {
                if speaker != role || *previous == digest {
                    return Ok(None);
                }
                *previous = digest;
            } else {
                self.roles.remove(item_id);
                if self.completed.len() == MAX_ITEMS {
                    self.completed.pop_front();
                }
                self.completed
                    .push_back((item_id.clone(), role.clone(), digest));
            }
        } else {
            if prior.is_some() {
                return Ok(None);
            }
            if self.roles.len() == MAX_ITEMS {
                return Err("realtime active item overflow");
            }
            self.roles.insert(item_id.clone(), role.clone());
            if text.is_empty() {
                return Ok(None);
            }
        }
        Ok(Some(event))
    }
}
