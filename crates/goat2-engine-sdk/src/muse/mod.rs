//! Native Muse driver: speaks the Muse Session Protocol (MSP) to `muse serve` over newline-framed
//! JSON-RPC 2.0 on stdio, replacing the engine helper's Muse engine (`apps/engine-helper/src/engines/muse`).
//! Wire authority: MSP 1.4 (msp-wire and msp-concepts guides, generated method reference) and
//! `@muse-code/sdk` 1.4.6. The host selects it with `GOAT2_MUSE_NATIVE=1` (goat2-host-engines).

mod approvals;
mod attachments;
mod factory;
mod failure;
mod fork;
mod items;
mod launch;
#[cfg(test)]
mod msp_tests;
mod probe;
mod program;
mod run;
mod screen_approval;
mod session;
mod skills;
mod text_generation;
mod usage;
mod wire;

pub use factory::MuseFactory;
