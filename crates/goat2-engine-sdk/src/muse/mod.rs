//! Native Muse driver: speaks the Muse Session Protocol (MSP) to `muse serve` over newline-framed
//! JSON-RPC 2.0 on stdio, replacing the engine helper's Muse engine (`apps/engine-helper/src/engines/muse`).
//! Wire authority: MSP 1.4 (msp-wire and msp-concepts guides, generated method reference) and
//! `@muse-code/sdk` 1.4.6. The host selects it with `GOAT2_MUSE_NATIVE=1` (goat2-host-engines).

mod wire;
mod launch;
mod probe;
mod text_generation;
mod items;
mod approvals;
mod usage;
mod attachments;
mod failure;
mod screen_approval;
