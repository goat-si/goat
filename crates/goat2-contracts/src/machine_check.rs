//! Wire types of the check with six digits (goat2-pen-proto machine_check has the exchange).
//!
//! A paired phone starts it over its own session with the machine. The machine commits to a number, the phone sends its
//! own, the machine shows six digits in its own window and sends its number. The person compares the digits, and only a
//! tap on the phone counts. Binary fields are base64url text of 32 bytes without padding.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum MachineCheckRequest {
    Start,
    /// The phone's number. A run takes one.
    #[serde(rename_all = "camelCase")]
    Reveal {
        run_id: String,
        nonce: String,
    },
    /// The phone or the machine's window is done with the run, whatever the person said.
    #[serde(rename_all = "camelCase")]
    End {
        run_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum MachineCheckReply {
    #[serde(rename_all = "camelCase")]
    Opened {
        run_id: String,
        /// The machine's Pen signing key. Its node id is derived from it.
        host_sign_pub: String,
        host_noise_pub: String,
        commit: String,
        /// Unix milliseconds.
        expires_at: i64,
    },
    #[serde(rename_all = "camelCase")]
    Revealed {
        nonce: String,
    },
    Ended,
}
