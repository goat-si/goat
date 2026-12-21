//! Authoritative inbound host-frame ingestion and exhaustive 85-`HostFrame` router (Wave 19-R R-19C).

pub mod parser;
pub mod types;

#[cfg(test)]
mod tests;

pub use parser::{parse_and_route_host_frame, route_host_frame};
pub use types::{
    ALL_HOST_FRAME_ROUTE_KINDS, HostFrameDomain, HostFrameParseError, HostFrameRouteKind,
    NormalizedHostFrame,
};
