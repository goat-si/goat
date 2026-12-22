//! The failover tests over the transport the host uses, which paces its dials
//! ([`goat2_control::wire::StreamTransport::gated`]).

#[path = "failover.rs"]
mod failover;
