//! The failover, partition, Pool and hardening tests a second time, over the transport the host
//! uses, which paces its dials ([`goat2_control::wire::StreamTransport::gated`]).

#[path = "failover.rs"]
mod failover;
#[path = "hardening.rs"]
mod hardening;
#[path = "pool.rs"]
mod pool;
#[path = "pool_brain.rs"]
mod pool_brain;
