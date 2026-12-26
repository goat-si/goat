//! What two machines tell each other about a bot-to-bot conversation ([crate::peer::MESH_CAP_BOT_EXCHANGE]). The receiver
//! keeps its own record and never lowers a count because of what a peer says.

use goat2_contracts::{BotMessagePurposeKnown, RunId, ThreadId};
use serde::{Deserialize, Serialize};

/// Longest answer that travels. The rest is read in the thread.
pub const PEER_RESULT_TEXT_MAX_BYTES: usize = 64 * 1024;

/// The place of a message in its exchange, on `send_thread`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PeerExchange {
    /// Its id on the machine that keeps the exchange, or that passed it on.
    pub exchange_id: String,
    /// The id of this request on the sending machine. Its result names it.
    pub request_id: String,
    /// The request of the receiver that the sender is working on, when this message goes back to the bot that asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serves: Option<String>,
    pub hop: u32,
    pub max_hops: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<BotMessagePurposeKnown>,
    /// The name of the sending bot, or the title of the sending thread.
    pub from_name: String,
    /// Board work, hidden from the person.
    #[serde(default)]
    pub internal: bool,
    /// A bot of an external boundary took part.
    #[serde(default)]
    pub external: bool,
    /// The sender holds private connector output.
    #[serde(default)]
    pub private: bool,
    /// A person's own message asked for this, in the very run that sends it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asked: bool,
}

/// The end of a request, told to the machine it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PeerExchangeResult {
    pub exchange_id: String,
    pub request_id: String,
    /// The thread that worked on it.
    pub thread_id: ThreadId,
    /// The name of its bot, or its title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_name: Option<String>,
    pub answered: bool,
    /// The bot sent the result itself, as a message.
    #[serde(default)]
    pub sent_back: bool,
    /// It was taken from the queue before a run took it.
    #[serde(default)]
    pub not_started: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The message or item the text is from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// The run the text is from. A wait for the next reply of the thread tells by it whether it has the result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    #[serde(default)]
    pub truncated: bool,
    /// Why there is no answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// A limit refused a further hand-off there.
    #[serde(default)]
    pub limit_reached: bool,
    #[serde(default)]
    pub external: bool,
    #[serde(default)]
    pub private: bool,
}

/// The answer to a result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerExchangeResultAck {
    /// False: a run is waiting for the reply right now. Told again shortly.
    pub taken: bool,
}

/// The answer to a stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerExchangeStopAck {
    /// Nothing works for the exchange there any more, nor on a machine it passed work on to.
    pub stopped: bool,
}
