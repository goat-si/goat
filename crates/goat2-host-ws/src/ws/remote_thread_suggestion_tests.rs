//! What a viewer asks an owner for: a new owner gets the suggestion opt-in before the subscription, an older one never.
use super::*;
use crate::mcp::remote_dispatch::{OpenedPeerStream, PeerDialer, RemoteDialError};
use crate::ws::peer::{
    MESH_CAP_UI_THREAD_PROMPT_SUGGESTIONS, MESH_MIN_PROTOCOL, MESH_PROTOCOL, peer_io,
};
use goat2_contracts::{HostFrame, MeshHello};
use serde_json::{Value, json};

struct Owner {
    capabilities: Vec<String>,
    /// The type of every message the owner was sent, the subscription last.
    heard: mpsc::UnboundedSender<String>,
}

#[async_trait::async_trait]
impl PeerDialer for Owner {
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let (client, server) = tokio::io::duplex(1 << 16);
        let (capabilities, heard) = (self.capabilities.clone(), self.heard.clone());
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: MESH_PROTOCOL,
                    min_protocol_version: MESH_MIN_PROTOCOL,
                    capabilities,
                    host_version: "test".into(),
                },
                machine: machine(),
            };
            let hello = serde_json::to_string(&hello).unwrap();
            ws.send(Message::Text(hello.into())).await.unwrap();
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let message: Value = serde_json::from_str(&text).unwrap();
                let kind = message["type"].as_str().unwrap().to_owned();
                let _ = heard.send(kind.clone());
                if kind == "subscribe_thread" {
                    let answer = json!({"type":"thread_caught_up","subId":"s","threadId":"t","cursor":{"epoch":"e","seq":1}});
                    ws.send(Message::Text(answer.to_string().into()))
                        .await
                        .unwrap();
                }
            }
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: "node-b".into(),
            peer_name: "B".into(),
            expect_device: Some(host.to_owned()),
        })
    }
}

fn machine() -> MachineRef {
    serde_json::from_value(json!({"nodeId":"device-b","name":"B"})).unwrap()
}

struct Offline;

#[async_trait::async_trait]
impl PeerDialer for Offline {
    async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        Err(RemoteDialError::Unreachable("gone".into()))
    }
}

/// Nothing withdraws the suggestion of a machine that stays away, not even the setting: it goes before the notice.
#[tokio::test]
async fn a_view_whose_machine_stays_away_drops_the_suggestion_it_showed() {
    for (after, expected) in [
        (
            json!({"epoch":"e","seq":1}),
            vec!["prompt_suggestion", "error"],
        ),
        (Value::Null, vec!["error"]),
    ] {
        let frame: ClientFrame = serde_json::from_value(
            json!({"type":"subscribe_thread","subId":"s","threadId":"t","after":after}),
        )
        .unwrap();
        let (_settings, settings) =
            tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
        let suggestions = prompt_suggestion::Relayed::new(settings, &frame);
        let (queue, mut frames) = mpsc::unbounded_channel();
        forward_through(
            Arc::new(Offline),
            Tx::new(queue, 1 << 20),
            machine(),
            frame,
            None,
            None,
            Vec::new(),
            suggestions,
        )
        .await;
        let mut types = Vec::new();
        while let Some(out) = frames.recv().await {
            let frame: Value = serde_json::from_str(&out.into_text()).unwrap();
            if frame["type"] == "prompt_suggestion" {
                assert_eq!(frame["suggestion"], Value::Null);
                assert_eq!(frame["machine"]["nodeId"], "device-b");
            }
            types.push(frame["type"].as_str().unwrap().to_owned());
        }
        assert_eq!(types, expected);
    }
}

#[tokio::test]
async fn only_an_owner_that_offers_suggestions_is_asked_and_an_older_one_s_viewer_drops_what_it_showed()
 {
    for new in [true, false] {
        let mut capabilities = vec![MESH_CAP_UI_THREAD_VIEW.to_owned()];
        if new {
            capabilities.push(MESH_CAP_UI_THREAD_PROMPT_SUGGESTIONS.to_owned());
        }
        let (heard, mut asked) = mpsc::unbounded_channel();
        let dialer: Arc<dyn PeerDialer> = Arc::new(Owner {
            capabilities,
            heard,
        });
        // A view that resubscribes: it may still show a suggestion from before.
        let frame: ClientFrame = serde_json::from_value(
            json!({"type":"subscribe_thread","subId":"s","threadId":"t","after":{"epoch":"e","seq":1}}),
        )
        .unwrap();
        let (_settings, settings) =
            tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
        let suggestions = prompt_suggestion::Relayed::new(settings, &frame);
        let (queue, mut frames) = mpsc::unbounded_channel();
        let forward = tokio::spawn(forward_through(
            dialer,
            Tx::new(queue, 1 << 20),
            machine(),
            frame,
            None,
            None,
            Vec::new(),
            suggestions,
        ));
        let mut next = async || -> Value {
            let out = tokio::time::timeout(Duration::from_secs(10), frames.recv()).await;
            serde_json::from_str(&out.unwrap().unwrap().into_text()).unwrap()
        };
        assert_eq!(next().await["type"], "thread_caught_up");
        if new {
            assert_eq!(asked.recv().await.unwrap(), "peer_prompt_suggestions");
        } else {
            let gone = next().await;
            assert_eq!(gone["type"], "prompt_suggestion");
            assert_eq!(gone["suggestion"], Value::Null);
            assert_eq!(gone["machine"]["nodeId"], "device-b");
        }
        assert_eq!(asked.recv().await.unwrap(), "subscribe_thread");
        forward.abort();
    }
}
