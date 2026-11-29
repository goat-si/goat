//! Pen 2 node, seen from a program on the same machine (pen/protocol/CONTRACT.md "Services",
//! "Traffic counters").

mod control;
mod home;
mod key;

pub use control::{
    ControlError, Registration, RegistrationEvent, ReportError, TrafficReport, connect, register,
    report_traffic,
};
pub use home::{NodeError, PenChannel, PenNode};
pub use key::{ServiceKey, decode_key32, encode_key32, valid_service_name};

/// The service name GOAT 2 hosts register with their Pen 2 node (PRD part4/plan.md: `service goat2`).
pub const GOAT2_SERVICE: &str = "goat2";
