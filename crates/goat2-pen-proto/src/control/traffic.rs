//! Control op traffic.report (pen/internal/daemon/traffic.go:17-98).

use super::godecode::{GoDecode, GoStruct};
use super::gojson::{self, Error, Value};
use super::strict;
use crate::tokens::valid_id;

/// MaxTrafficCount: the largest in or out one report carries, 2^53-1 (traffic.go:28).
pub const MAX_TRAFFIC_COUNT: u64 = (1 << 53) - 1;
/// maxTrafficRelay: the longest relay, in bytes (traffic.go:29).
pub const MAX_TRAFFIC_RELAY: usize = 512;
/// errBadTraffic (traffic.go:51).
pub const ERR_BAD_TRAFFIC: &str = "bad traffic report";
/// A report about a node that is neither a member nor a revoked member (traffic.go:72-76).
pub const ERR_NOT_MEMBER: &str = "not a member of this node's mesh";
/// The answer to a counted report (traffic.go:85), as json.Encoder writes it.
pub const COUNTED_LINE: &[u8] = b"{\"t\":\"counted\"}\n";

/// TrafficReport (traffic.go:19-25).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TrafficReport {
    /// "traffic.report".
    pub op: String,
    /// The member's node id.
    pub node: String,
    /// The relay the session ran over.
    pub relay: String,
    /// Bytes from the member.
    pub bytes_in: u64,
    /// Bytes to the member.
    pub bytes_out: u64,
}

impl GoStruct for TrafficReport {
    const FIELDS: &'static [&'static str] = &["op", "node", "relay", "in", "out"];
    fn decode_field(&mut self, index: usize, value: &Value) -> Result<(), Error> {
        match index {
            0 => self.op.go_decode(value),
            1 => self.node.go_decode(value),
            2 => self.relay.go_decode(value),
            3 => self.bytes_in.go_decode(value),
            _ => self.bytes_out.go_decode(value),
        }
    }
}

/// reportTraffic's checks before it reads the view (traffic.go:61-71): strict, all five members present and none
/// null, counts at most 2^53-1, a relay of at most 512 bytes and a valid node id.
pub fn decode_report(line: &[u8]) -> Result<TrafficReport, &'static str> {
    let bad = |Error| ERR_BAD_TRAFFIC;
    let value = gojson::parse(line).map_err(bad)?;
    let mut report = TrafficReport::default();
    strict::unmarshal(&mut report, &value).map_err(bad)?;
    let members = strict::keys(&value).map_err(bad)?;
    if members.len() != TrafficReport::FIELDS.len()
        || members
            .iter()
            .any(|(_, value)| matches!(value, Value::Null))
    {
        return Err(ERR_BAD_TRAFFIC);
    }
    if report.bytes_in > MAX_TRAFFIC_COUNT
        || report.bytes_out > MAX_TRAFFIC_COUNT
        || report.relay.len() > MAX_TRAFFIC_RELAY
        || !valid_id(&report.node)
    {
        return Err(ERR_BAD_TRAFFIC);
    }
    Ok(report)
}
