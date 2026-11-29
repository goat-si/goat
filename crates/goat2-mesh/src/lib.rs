//! GOAT 2 device mesh (lane R-D, PRD part4/plan.md section 2): the host's side of Pen 2.
//!
//! The host talks to its machine's Pen 2 node (`pen/`, Go) only over the node's control socket, and
//! to other machines' hosts over Pen service streams named `goat2`. This crate knows no other GOAT 2
//! crate yet; `goat2-host` wires it.

pub mod connect;
pub mod pen;
