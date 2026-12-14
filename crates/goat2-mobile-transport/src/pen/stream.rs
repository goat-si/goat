//! Pen 2 inner encrypted byte-stream framing (`DATA=0x00`, `FIN=0x01`, `CREDIT=0x02`) and
//! flow-control state machine (`pen/internal/stream/stream.go`).

use crate::pen::wire::close_code;
use thiserror::Error;

pub const TYPE_DATA: u8 = 0x00;
pub const TYPE_FIN: u8 = 0x01;
pub const TYPE_CREDIT: u8 = 0x02;

pub const MAX_STREAM_DATA: usize = 65_518;
pub const STREAM_WINDOW: usize = 512 << 10;
pub const CREDIT_EVERY: usize = 64 << 10;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum StreamError {
    #[error("pen stream: protocol error (close {0}): {1}")]
    Protocol(u16, &'static str),
}

impl StreamError {
    pub fn close_code(&self) -> u16 {
        match self {
            Self::Protocol(code, _) => *code,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamRecord {
    Data(Vec<u8>),
    Fin,
    Credit(u32),
}

impl StreamRecord {
    pub fn encode(&self) -> Result<Vec<u8>, StreamError> {
        match self {
            Self::Data(payload) => {
                if payload.len() > MAX_STREAM_DATA {
                    return Err(StreamError::Protocol(
                        close_code::CRYPTO,
                        "DATA exceeds max 65518 bytes",
                    ));
                }
                let mut out = Vec::with_capacity(1 + payload.len());
                out.push(TYPE_DATA);
                out.extend_from_slice(payload);
                Ok(out)
            }
            Self::Fin => Ok(vec![TYPE_FIN]),
            Self::Credit(n) => {
                let mut out = Vec::with_capacity(5);
                out.push(TYPE_CREDIT);
                out.extend_from_slice(&n.to_le_bytes());
                Ok(out)
            }
        }
    }

    pub fn decode(raw: &[u8]) -> Result<Self, StreamError> {
        let (&tag, rest) = raw
            .split_first()
            .ok_or(StreamError::Protocol(close_code::CRYPTO, "empty record"))?;
        match tag {
            TYPE_DATA => {
                if rest.len() > MAX_STREAM_DATA {
                    return Err(StreamError::Protocol(
                        close_code::CRYPTO,
                        "DATA exceeds max 65518 bytes",
                    ));
                }
                Ok(Self::Data(rest.to_vec()))
            }
            TYPE_FIN => {
                if !rest.is_empty() {
                    return Err(StreamError::Protocol(
                        close_code::CRYPTO,
                        "FIN with trailing payload",
                    ));
                }
                Ok(Self::Fin)
            }
            TYPE_CREDIT => {
                if rest.len() != 4 {
                    return Err(StreamError::Protocol(
                        close_code::CRYPTO,
                        "CREDIT must be exactly 5 bytes",
                    ));
                }
                let n = u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]);
                Ok(Self::Credit(n))
            }
            _ => Err(StreamError::Protocol(
                close_code::CRYPTO,
                "unknown stream record type",
            )),
        }
    }
}

/// Pure Pen stream flow-control state machine matching `pen/internal/stream/stream.go`.
/// Tracks sender inflight bytes (<= 512 KiB), receiver pending uncredited bytes (<= 512 KiB),
/// consumed-byte CREDIT triggers (every 64 KiB + final remainder on peer FIN), and half-close.
#[derive(Debug, Default, Clone)]
pub struct PenStreamState {
    inflight: usize,
    pending: usize,
    consumed_uncredited: usize,
    peer_fin: bool,
    sent_fin: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamRecvOutcome {
    pub data: Option<Vec<u8>>,
    pub peer_fin: bool,
    pub credit_to_send: Option<u32>,
    pub clean_close: bool,
}

impl PenStreamState {
    pub fn inflight(&self) -> usize {
        self.inflight
    }

    pub fn pending(&self) -> usize {
        self.pending
    }

    pub fn peer_fin(&self) -> bool {
        self.peer_fin
    }

    pub fn sent_fin(&self) -> bool {
        self.sent_fin
    }

    pub fn available_send_window(&self) -> usize {
        STREAM_WINDOW.saturating_sub(self.inflight)
    }

    /// Record outbound DATA payload sent (caller must wait when `len > available_send_window()`).
    pub fn on_send_data(&mut self, len: usize) -> Result<(), StreamError> {
        if self.sent_fin {
            return Err(StreamError::Protocol(
                close_code::CRYPTO,
                "DATA after local FIN",
            ));
        }
        if self.inflight.saturating_add(len) > STREAM_WINDOW {
            return Err(StreamError::Protocol(
                close_code::TIMEOUT,
                "outbound DATA exceeds 512 KiB window",
            ));
        }
        self.inflight += len;
        Ok(())
    }

    /// Record local FIN sent. Returns `true` if both directions have now finished cleanly.
    pub fn on_send_fin(&mut self) -> bool {
        self.sent_fin = true;
        self.peer_fin && self.sent_fin
    }

    /// Apply one decoded inbound record from the peer.
    pub fn on_recv_record(&mut self, raw: &[u8]) -> Result<StreamRecvOutcome, StreamError> {
        match StreamRecord::decode(raw)? {
            StreamRecord::Data(data) => {
                if self.peer_fin {
                    return Err(StreamError::Protocol(
                        close_code::CRYPTO,
                        "DATA after peer FIN",
                    ));
                }
                let next_pending = self.pending.saturating_add(data.len());
                if next_pending > STREAM_WINDOW {
                    return Err(StreamError::Protocol(
                        close_code::TIMEOUT,
                        "inbound DATA exceeds 512 KiB window",
                    ));
                }
                self.pending = next_pending;
                Ok(StreamRecvOutcome {
                    data: (!data.is_empty()).then_some(data),
                    peer_fin: false,
                    credit_to_send: None,
                    clean_close: false,
                })
            }
            StreamRecord::Fin => {
                if self.peer_fin {
                    return Err(StreamError::Protocol(close_code::CRYPTO, "duplicate FIN"));
                }
                self.peer_fin = true;
                // Final best-effort CREDIT for any remaining consumed bytes when peer's stream ends.
                let final_credit = if self.consumed_uncredited > 0 {
                    let n = self.consumed_uncredited;
                    self.pending = self.pending.saturating_sub(n);
                    self.consumed_uncredited = 0;
                    Some(n as u32)
                } else {
                    None
                };
                Ok(StreamRecvOutcome {
                    data: None,
                    peer_fin: true,
                    credit_to_send: final_credit,
                    clean_close: self.peer_fin && self.sent_fin,
                })
            }
            StreamRecord::Credit(n) => {
                let credit = n as usize;
                if credit > self.inflight {
                    return Err(StreamError::Protocol(
                        close_code::CRYPTO,
                        "CREDIT exceeds inflight bytes",
                    ));
                }
                self.inflight -= credit;
                Ok(StreamRecvOutcome {
                    data: None,
                    peer_fin: false,
                    credit_to_send: None,
                    clean_close: false,
                })
            }
        }
    }

    /// Record `bytes` written onward to the local consumer. Returns `Some(credit)` once consumed
    /// bytes reach `CREDIT_EVERY` (64 KiB) or immediately if `peer_fin` was already received.
    pub fn on_consumed(&mut self, bytes: usize) -> Option<u32> {
        self.consumed_uncredited = self.consumed_uncredited.saturating_add(bytes);
        if self.consumed_uncredited >= CREDIT_EVERY
            || (self.peer_fin && self.consumed_uncredited > 0)
        {
            let n = self.consumed_uncredited;
            self.pending = self.pending.saturating_sub(n);
            self.consumed_uncredited = 0;
            Some(n as u32)
        } else {
            None
        }
    }
}
