use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use super::PhysicalIosError;

pub const DISPLAYSERVICE_RTP_CLOCK_HZ: u64 = 24_000;
pub const MAX_RTP_REORDER_PACKETS: usize = 128;
pub const DEFAULT_RTP_REORDER_DELAY: Duration = Duration::from_millis(35);
pub const DISPLAYSERVICE_NAL_TRAILER: [u8; 14] = [
    0x04, 0xf0, 0x0a, 0xc0, 0x00, 0x00, 0x03, 0x00, 0x00, 0x04, 0xec, 0x0a, 0xb0, 0x03,
];
pub const MAX_HEVC_AU_BYTES: usize = 8 * 1024 * 1024;
pub const WEBCODECS_MAGIC: [u8; 4] = *b"GHEV";
pub const WEBCODECS_VERSION: u8 = 1;
pub const WEBCODECS_FLAG_KEYFRAME: u8 = 1;
pub const WEBCODECS_FLAG_HAS_PARAM_SETS: u8 = 2;
pub const WEBCODECS_FLAG_DISCONTINUITY: u8 = 4;
pub const WEBCODECS_FLAG_HVCC_LENGTH_PREFIXED: u8 = 8;

/// Unwraps 32-bit RFC 3550 RTP timestamps into monotonic 64-bit ticks and converts
/// Apple `displayservice` 24,000 Hz timestamps into microseconds.
#[derive(Debug, Default, Clone, Copy)]
pub struct RtpTimestampUnwrapper {
    last_raw: Option<u32>,
    unwrapped: u64,
}

impl RtpTimestampUnwrapper {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn unwrap_ticks(&mut self, raw: u32) -> u64 {
        match self.last_raw {
            None => {
                self.last_raw = Some(raw);
                self.unwrapped = u64::from(raw);
                self.unwrapped
            }
            Some(prev) => {
                let delta = raw.wrapping_sub(prev);
                if delta < 0x8000_0000 {
                    self.unwrapped = self.unwrapped.saturating_add(u64::from(delta));
                    self.last_raw = Some(raw);
                    self.unwrapped
                } else {
                    let back = prev.wrapping_sub(raw);
                    self.unwrapped.saturating_sub(u64::from(back))
                }
            }
        }
    }

    pub fn unwrap_to_us(&mut self, raw: u32) -> u64 {
        rtp_ticks_to_us(self.unwrap_ticks(raw))
    }
}

pub fn rtp_ticks_to_us(ticks: u64) -> u64 {
    ((u128::from(ticks) * 1_000_000u128) / u128::from(DISPLAYSERVICE_RTP_CLOCK_HZ)) as u64
}

/// Bounded 128-packet, deadline-bounded RTP sequence reorder buffer for UDP jitter tolerance.
#[derive(Debug)]
pub struct RtpReorderBuffer {
    current_ssrc: Option<u32>,
    expected_seq: Option<u64>,
    buffered: BTreeMap<u64, (Instant, Vec<u8>)>,
    max_delay: Duration,
}

impl Default for RtpReorderBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl RtpReorderBuffer {
    pub fn new() -> Self {
        Self::with_max_delay(DEFAULT_RTP_REORDER_DELAY)
    }

    pub fn with_max_delay(max_delay: Duration) -> Self {
        Self {
            current_ssrc: None,
            expected_seq: None,
            buffered: BTreeMap::new(),
            max_delay,
        }
    }

    pub fn reset(&mut self) {
        self.current_ssrc = None;
        self.expected_seq = None;
        self.buffered.clear();
    }

    pub fn push(&mut self, packet: Vec<u8>) -> Vec<Vec<u8>> {
        self.push_at(packet, Instant::now())
    }

    pub fn push_at(&mut self, packet: Vec<u8>, now: Instant) -> Vec<Vec<u8>> {
        if packet.len() < 12 {
            return vec![packet];
        }
        let seq = u16::from_be_bytes([packet[2], packet[3]]);
        let ssrc = u32::from_be_bytes([packet[8], packet[9], packet[10], packet[11]]);
        let mut out = Vec::new();
        if self.current_ssrc.is_some_and(|prev| prev != ssrc) {
            out.extend(self.flush());
            self.expected_seq = None;
        }
        self.current_ssrc = Some(ssrc);
        let Some(expected) = self.expected_seq else {
            self.expected_seq = Some(u64::from(seq) + 1);
            out.push(packet);
            return out;
        };
        let expected_u16 = (expected & 0xffff) as u16;
        let forward = seq.wrapping_sub(expected_u16);
        if forward == 0 {
            out.push(packet);
            let mut next = expected + 1;
            while let Some((_, pkt)) = self.buffered.remove(&next) {
                out.push(pkt);
                next += 1;
            }
            self.expected_seq = Some(next);
            self.flush_expired_into(now, &mut out);
            return out;
        }
        if forward >= 0x8000 {
            // Late duplicate or behind expected window for the same SSRC; still flush expired buffered packets.
            self.flush_expired_into(now, &mut out);
            return out;
        }
        let key = expected + u64::from(forward);
        self.buffered.entry(key).or_insert((now, packet));
        if self.buffered.len() > MAX_RTP_REORDER_PACKETS {
            self.flush_next_into(&mut out);
        }
        self.flush_expired_into(now, &mut out);
        out
    }

    fn flush_next_into(&mut self, out: &mut Vec<Vec<u8>>) {
        if let Some((&first_key, _)) = self.buffered.iter().next() {
            let mut next = first_key;
            while let Some((_, pkt)) = self.buffered.remove(&next) {
                out.push(pkt);
                next += 1;
            }
            self.expected_seq = Some(next);
        }
    }

    fn flush_expired_into(&mut self, now: Instant, out: &mut Vec<Vec<u8>>) {
        while let Some((_, &(inserted_at, _))) = self.buffered.iter().next() {
            if now.saturating_duration_since(inserted_at) >= self.max_delay {
                self.flush_next_into(out);
            } else {
                break;
            }
        }
    }

    pub fn flush(&mut self) -> Vec<Vec<u8>> {
        let mut out = Vec::with_capacity(self.buffered.len());
        let mut last = None;
        for (seq, (_, pkt)) in std::mem::take(&mut self.buffered) {
            last = Some(seq);
            out.push(pkt);
        }
        if let Some(seq) = last {
            self.expected_seq = Some(seq + 1);
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HevcWireFormat {
    HvccLengthPrefixed,
    AnnexB,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedHevcUnit {
    pub timestamp: u32,
    pub is_keyframe: bool,
    pub has_param_sets: bool,
    pub discontinuity: bool,
    pub wire_format: HevcWireFormat,
    pub payload: Vec<u8>,
}
#[derive(Debug, Default)]
pub struct HevcDepacketizeResult {
    pub units: Vec<DecodedHevcUnit>,
    pub needs_pli: bool,
}
struct Fragment {
    ssrc: u32,
    timestamp: u32,
    seq: u16,
    bytes: Vec<u8>,
}
pub struct HevcRtpDepacketizer {
    wire_format: HevcWireFormat,
    vps: Option<Vec<u8>>,
    sps: Option<Vec<u8>>,
    pps: Option<Vec<u8>>,
    param_revision: u64,
    latest_idr: Option<DecodedHevcUnit>,
    fragment: Option<Fragment>,
    last_seq: Option<u16>,
    last_ssrc: Option<u32>,
    pending_discontinuity: bool,
    irap_param_sets_emitted_for_ts: Option<u32>,
}
fn invalid(msg: &str) -> PhysicalIosError {
    PhysicalIosError::InvalidInput(msg.into())
}
fn trim_trailer(nal: &mut Vec<u8>) {
    if nal.ends_with(&DISPLAYSERVICE_NAL_TRAILER) {
        nal.truncate(nal.len() - DISPLAYSERVICE_NAL_TRAILER.len());
    }
}
impl HevcRtpDepacketizer {
    pub fn new(wire_format: HevcWireFormat) -> Self {
        Self {
            wire_format,
            vps: None,
            sps: None,
            pps: None,
            param_revision: 0,
            latest_idr: None,
            fragment: None,
            last_seq: None,
            last_ssrc: None,
            pending_discontinuity: false,
            irap_param_sets_emitted_for_ts: None,
        }
    }
    pub fn with_donl(
        wire_format: HevcWireFormat,
        donl_present: bool,
    ) -> Result<Self, PhysicalIosError> {
        if donl_present {
            Err(invalid("DONL/DOND is unsupported"))
        } else {
            Ok(Self::new(wire_format))
        }
    }
    pub fn cached_vps(&self) -> Option<&[u8]> {
        self.vps.as_deref()
    }
    pub fn cached_sps(&self) -> Option<&[u8]> {
        self.sps.as_deref()
    }
    pub fn cached_pps(&self) -> Option<&[u8]> {
        self.pps.as_deref()
    }
    pub fn param_revision(&self) -> u64 {
        self.param_revision
    }
    pub fn cached_idr(&self) -> Option<&DecodedHevcUnit> {
        self.latest_idr.as_ref()
    }
    pub fn depacketize(
        &mut self,
        packet: &[u8],
    ) -> Result<HevcDepacketizeResult, PhysicalIosError> {
        if packet.len() < 12 || packet[0] >> 6 != 2 {
            return Err(invalid("invalid RTP header"));
        }
        let mut offset = 12 + usize::from(packet[0] & 15) * 4;
        if offset > packet.len() {
            return Err(invalid("truncated RTP CSRC"));
        }
        if packet[0] & 0x10 != 0 {
            if packet.len().saturating_sub(offset) < 4 {
                return Err(invalid("truncated RTP extension"));
            }
            let words = usize::from(u16::from_be_bytes([packet[offset + 2], packet[offset + 3]]));
            offset = offset
                .checked_add(4 + words * 4)
                .ok_or_else(|| invalid("invalid RTP extension"))?;
            if offset > packet.len() {
                return Err(invalid("truncated RTP extension"));
            }
        }
        let mut end = packet.len();
        if packet[0] & 0x20 != 0 {
            let Some(&padding_byte) = packet.last() else {
                return Err(invalid("invalid RTP padding"));
            };
            let padding = usize::from(padding_byte);
            if padding == 0 || padding > end.saturating_sub(offset) {
                return Err(invalid("invalid RTP padding"));
            }
            end -= padding;
        }
        if end.saturating_sub(offset) < 2 {
            return Err(invalid("truncated HEVC payload"));
        }
        let seq = u16::from_be_bytes([packet[2], packet[3]]);
        let timestamp = u32::from_be_bytes(
            packet[4..8]
                .try_into()
                .map_err(|_| invalid("invalid RTP timestamp"))?,
        );
        let ssrc = u32::from_be_bytes(
            packet[8..12]
                .try_into()
                .map_err(|_| invalid("invalid RTP SSRC"))?,
        );
        let payload = &packet[offset..end];
        let typ = (payload[0] >> 1) & 0x3f;
        let mut result = HevcDepacketizeResult::default();
        if self.last_ssrc.is_some_and(|s| s != ssrc)
            || self.last_seq.is_some_and(|s| s.wrapping_add(1) != seq)
        {
            self.fragment = None;
            self.pending_discontinuity = true;
            result.needs_pli = true;
        }
        self.last_seq = Some(seq);
        self.last_ssrc = Some(ssrc);
        let mut nals = Vec::new();
        match typ {
            0..=47 => {
                if self.fragment.take().is_some() {
                    self.pending_discontinuity = true;
                    result.needs_pli = true;
                }
                let mut nal = payload.to_vec();
                trim_trailer(&mut nal);
                nals.push(nal);
            }
            48 => {
                if self.fragment.take().is_some() {
                    self.pending_discontinuity = true;
                    result.needs_pli = true;
                }
                let mut pos = 2;
                while pos < payload.len() {
                    if payload.len() - pos < 2 {
                        return Err(invalid("truncated AP"));
                    }
                    let len = usize::from(u16::from_be_bytes([payload[pos], payload[pos + 1]]));
                    pos += 2;
                    if len < 2 || len > payload.len() - pos {
                        return Err(invalid("invalid AP member"));
                    }
                    let mut member = payload[pos..pos + len].to_vec();
                    trim_trailer(&mut member);
                    nals.push(member);
                    pos += len;
                }
                if nals.is_empty() {
                    return Err(invalid("empty AP"));
                }
            }
            49 => {
                if payload.len() < 4 {
                    return Err(invalid("truncated FU"));
                }
                let fh = payload[2];
                let start = fh & 0x80 != 0;
                let finish = fh & 0x40 != 0;
                if start && finish {
                    return Err(invalid("invalid FU flags"));
                }
                if start {
                    if self.fragment.take().is_some() {
                        self.pending_discontinuity = true;
                        result.needs_pli = true;
                    }
                    let mut bytes = vec![(payload[0] & 0x81) | ((fh & 0x3f) << 1), payload[1]];
                    bytes.extend_from_slice(&payload[3..]);
                    if bytes.len() > MAX_HEVC_AU_BYTES {
                        return Err(invalid("HEVC fragment too large"));
                    }
                    self.fragment = Some(Fragment {
                        ssrc,
                        timestamp,
                        seq,
                        bytes,
                    });
                } else if let Some(mut frag) = self.fragment.take() {
                    if frag.ssrc != ssrc
                        || frag.timestamp != timestamp
                        || frag.seq.wrapping_add(1) != seq
                    {
                        self.pending_discontinuity = true;
                        result.needs_pli = true;
                    } else {
                        if frag.bytes.len().saturating_add(payload.len() - 3) > MAX_HEVC_AU_BYTES {
                            self.pending_discontinuity = true;
                            return Err(invalid("HEVC fragment too large"));
                        }
                        frag.bytes.extend_from_slice(&payload[3..]);
                        frag.seq = seq;
                        if finish {
                            trim_trailer(&mut frag.bytes);
                            nals.push(frag.bytes);
                        } else {
                            self.fragment = Some(frag);
                        }
                    }
                } else {
                    self.pending_discontinuity = true;
                    result.needs_pli = true;
                }
            }
            50 => return Err(invalid("PACI packets are unsupported")),
            _ => return Err(invalid("unsupported HEVC packet")),
        }
        for nal in nals {
            if nal.len() < 2 || nal.len() > MAX_HEVC_AU_BYTES {
                return Err(invalid("invalid HEVC NAL"));
            }
            let t = (nal[0] >> 1) & 0x3f;
            let param_slot = match t {
                32 => Some(&mut self.vps),
                33 => Some(&mut self.sps),
                34 => Some(&mut self.pps),
                _ => None,
            };
            if let Some(slot) = param_slot
                && slot.as_deref() != Some(nal.as_slice())
            {
                *slot = Some(nal.clone());
                self.param_revision += 1;
                // Invalidate cached IDR whenever VPS/SPS/PPS change (e.g. rotation/HDR change).
                self.latest_idr = None;
            }
            let key = (16..=23).contains(&t);
            let mut output = Vec::new();
            let mut has_param_sets = (32..=34).contains(&t);
            if key
                && self.wire_format == HevcWireFormat::AnnexB
                && self.irap_param_sets_emitted_for_ts != Some(timestamp)
            {
                for p in [&self.vps, &self.sps, &self.pps].into_iter().flatten() {
                    append_nal(&mut output, p, self.wire_format);
                    has_param_sets = true;
                }
                self.irap_param_sets_emitted_for_ts = Some(timestamp);
            }
            append_nal(&mut output, &nal, self.wire_format);
            if output.len() > MAX_HEVC_AU_BYTES {
                return Err(invalid("HEVC unit too large"));
            }
            let unit = DecodedHevcUnit {
                timestamp,
                is_keyframe: key,
                has_param_sets,
                discontinuity: std::mem::take(&mut self.pending_discontinuity),
                wire_format: self.wire_format,
                payload: output,
            };
            if key && self.vps.is_some() && self.sps.is_some() && self.pps.is_some() {
                self.latest_idr = Some(unit.clone());
            }
            result.units.push(unit);
        }
        Ok(result)
    }
}
fn append_nal(out: &mut Vec<u8>, nal: &[u8], format: HevcWireFormat) {
    match format {
        HevcWireFormat::AnnexB => out.extend_from_slice(&[0, 0, 0, 1]),
        HevcWireFormat::HvccLengthPrefixed => {
            out.extend_from_slice(&(nal.len() as u32).to_be_bytes())
        }
    };
    out.extend_from_slice(nal);
}

struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, bit_pos: 0 }
    }

    fn read_bits(&mut self, count: usize) -> Option<u32> {
        if self.bit_pos.checked_add(count)? > self.data.len() * 8 {
            return None;
        }
        let mut val = 0u32;
        for _ in 0..count {
            let byte = self.data[self.bit_pos >> 3];
            let bit = (byte >> (7 - (self.bit_pos & 7))) & 1;
            val = (val << 1) | u32::from(bit);
            self.bit_pos += 1;
        }
        Some(val)
    }

    fn read_ue(&mut self) -> Option<u32> {
        let mut zeros = 0usize;
        while self.read_bits(1)? == 0 {
            zeros += 1;
            if zeros > 30 {
                return None;
            }
        }
        let suffix = if zeros == 0 {
            0
        } else {
            self.read_bits(zeros)?
        };
        Some(((1u32 << zeros) - 1) + suffix)
    }
}

fn parse_sps_chroma_and_bit_depth(rbsp: &[u8]) -> (u8, u8, u8) {
    // Default to 4:2:0 8-bit when parsing minimal/synthetic SPS fixtures.
    let mut chroma_format_idc = 1u8;
    let mut bit_depth_luma_minus8 = 0u8;
    let mut bit_depth_chroma_minus8 = 0u8;
    let mut br = BitReader::new(rbsp);
    let parsed = (|| -> Option<()> {
        let _vps_id = br.read_bits(4)?;
        let max_sub_layers_minus1 = br.read_bits(3)? as usize;
        let _temporal_nested = br.read_bits(1)?;
        // profile_tier_level fixed 12 bytes (96 bits)
        br.read_bits(32)?;
        br.read_bits(32)?;
        br.read_bits(32)?;
        let mut sub_layer_flags = Vec::with_capacity(max_sub_layers_minus1);
        for _ in 0..max_sub_layers_minus1 {
            sub_layer_flags.push((br.read_bits(1)? != 0, br.read_bits(1)? != 0));
        }
        if max_sub_layers_minus1 > 0 {
            for _ in max_sub_layers_minus1..8 {
                br.read_bits(2)?;
            }
        }
        for (profile_present, level_present) in sub_layer_flags {
            if profile_present {
                br.read_bits(32)?;
                br.read_bits(32)?;
                br.read_bits(24)?;
            }
            if level_present {
                br.read_bits(8)?;
            }
        }
        let _sps_id = br.read_ue()?;
        let chroma = br.read_ue()?;
        if chroma == 3 {
            let _separate_colour_plane = br.read_bits(1)?;
        }
        let _pic_w = br.read_ue()?;
        let _pic_h = br.read_ue()?;
        if br.read_bits(1)? != 0 {
            for _ in 0..4 {
                br.read_ue()?;
            }
        }
        let luma = br.read_ue()?;
        let chroma_bd = br.read_ue()?;
        chroma_format_idc = (chroma & 3) as u8;
        bit_depth_luma_minus8 = (luma & 7) as u8;
        bit_depth_chroma_minus8 = (chroma_bd & 7) as u8;
        Some(())
    })();
    let _ = parsed;
    (
        chroma_format_idc,
        bit_depth_luma_minus8,
        bit_depth_chroma_minus8,
    )
}

pub fn build_hvcc_config(vps: &[u8], sps: &[u8], pps: &[u8]) -> Result<Vec<u8>, PhysicalIosError> {
    for (expected_type, nal) in [(32u8, vps), (33u8, sps), (34u8, pps)] {
        if nal.len() < 2 || nal.len() > u16::MAX as usize || ((nal[0] >> 1) & 0x3f) != expected_type
        {
            return Err(invalid("invalid parameter set"));
        }
    }
    // Profile-tier-level is encoded in SPS RBSP following its initial 4 bits.
    let mut rbsp = Vec::with_capacity(sps.len().saturating_sub(2));
    let mut zeros = 0usize;
    let body = &sps[2..];
    for (idx, &b) in body.iter().enumerate() {
        let next = body.get(idx + 1).copied();
        if zeros >= 2 && b == 3 && next.is_some_and(|n| n <= 3) {
            zeros = 0;
            continue;
        }
        rbsp.push(b);
        if b == 0 {
            zeros += 1;
        } else {
            zeros = 0;
        }
    }
    if rbsp.len() < 13 {
        return Err(invalid("truncated SPS profile"));
    }
    let max_sub_layers = (rbsp[0] >> 1) & 7;
    let temporal_nested = rbsp[0] & 1;
    let (chroma_format_idc, bit_depth_luma_minus8, bit_depth_chroma_minus8) =
        parse_sps_chroma_and_bit_depth(&rbsp);
    let mut out = vec![1, rbsp[1]];
    out.extend_from_slice(&rbsp[2..12]);
    out.push(rbsp[12]);
    out.extend_from_slice(&[
        0xf0,
        0,
        0xfc,
        0xfc | (chroma_format_idc & 3),
        0xf8 | (bit_depth_luma_minus8 & 7),
        0xf8 | (bit_depth_chroma_minus8 & 7),
        0,
        0,
        (((max_sub_layers.wrapping_add(1)) & 7) << 3) | ((temporal_nested & 1) << 2) | 3,
        3,
    ]);
    for (t, n) in [(32, vps), (33, sps), (34, pps)] {
        out.push(t);
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&(n.len() as u16).to_be_bytes());
        out.extend_from_slice(n);
    }
    Ok(out)
}
pub fn encode_webcodecs_frame(timestamp_us: u64, flags: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + payload.len());
    out.extend_from_slice(&WEBCODECS_MAGIC);
    out.push(WEBCODECS_VERSION);
    out.push(flags);
    out.extend_from_slice(&[0u8, 0u8]);
    out.extend_from_slice(&timestamp_us.to_be_bytes());
    out.extend_from_slice(payload);
    out
}
pub fn decode_webcodecs_frame(frame: &[u8]) -> Result<(u64, u8, &[u8]), PhysicalIosError> {
    if frame.len() < 16 || frame[..4] != WEBCODECS_MAGIC || frame[4] != WEBCODECS_VERSION {
        return Err(invalid("invalid WebCodecs frame"));
    }
    Ok((
        u64::from_be_bytes(
            frame[8..16]
                .try_into()
                .map_err(|_| invalid("invalid WebCodecs timestamp"))?,
        ),
        frame[5],
        &frame[16..],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn packet(seq: u16, ts: u32, data: &[u8]) -> Vec<u8> {
        let mut p = vec![0x80, 0x80];
        p.extend_from_slice(&seq.to_be_bytes());
        p.extend_from_slice(&ts.to_be_bytes());
        p.extend_from_slice(&1u32.to_be_bytes());
        p.extend_from_slice(data);
        p
    }
    fn nal(t: u8) -> Vec<u8> {
        vec![t << 1, 1, 42]
    }
    #[test]
    fn single_trailers_and_ap() {
        let mut d = HevcRtpDepacketizer::new(HevcWireFormat::AnnexB);
        let mut n = nal(1);
        n.extend_from_slice(&DISPLAYSERVICE_NAL_TRAILER);
        let u = d.depacketize(&packet(1, 1, &n)).unwrap();
        assert_eq!(&u.units[0].payload[4..], &nal(1));
        let mut other = nal(1);
        other.extend_from_slice(&[9; 14]);
        let u = d.depacketize(&packet(2, 2, &other)).unwrap();
        assert_eq!(&u.units[0].payload[4..], &other);
        let mut ap = vec![48 << 1, 1];
        ap.extend_from_slice(&(n.len() as u16).to_be_bytes());
        ap.extend_from_slice(&n);
        let u = d.depacketize(&packet(3, 3, &ap)).unwrap();
        assert_eq!(&u.units[0].payload[4..], &nal(1));
        assert!(d.depacketize(&packet(4, 4, &[96, 1, 0, 0])).is_err());
    }
    #[test]
    fn fragments_wrap_and_loss() {
        let mut d = HevcRtpDepacketizer::new(HevcWireFormat::HvccLengthPrefixed);
        assert!(
            d.depacketize(&packet(u16::MAX, 1, &[98, 1, 0x81, 4]))
                .unwrap()
                .units
                .is_empty()
        );
        let u = d.depacketize(&packet(0, 1, &[98, 1, 0x41, 5])).unwrap();
        assert_eq!(&u.units[0].payload[4..], &[2, 1, 4, 5]);
        d.depacketize(&packet(1, 2, &[98, 1, 0x81, 4])).unwrap();
        assert!(
            d.depacketize(&packet(3, 2, &[98, 1, 0x41, 5]))
                .unwrap()
                .needs_pli
        );
    }
    #[test]
    fn config_and_envelope() {
        assert!(HevcRtpDepacketizer::with_donl(HevcWireFormat::AnnexB, true).is_err());
        let mut d = HevcRtpDepacketizer::new(HevcWireFormat::AnnexB);
        assert!(d.depacketize(&packet(1, 0, &[100, 1])).is_err());
        for (i, t) in [32, 33, 34].into_iter().enumerate() {
            d.depacketize(&packet(i as u16 + 2, 1, &nal(t))).unwrap();
        }
        let a = d.depacketize(&packet(5, 2, &nal(19))).unwrap();
        let b = d.depacketize(&packet(6, 2, &nal(19))).unwrap();
        assert_eq!(a.units[0].payload.len(), 28);
        assert_eq!(b.units[0].payload.len(), 7);
        let sps = vec![66, 1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        let config = build_hvcc_config(&nal(32), &sps, &nal(34)).unwrap();
        assert_eq!(config[0], 1);
        assert_eq!(config[22], 3);
        let encoded = encode_webcodecs_frame(123, 7, b"abc");
        assert_eq!(
            decode_webcodecs_frame(&encoded).unwrap(),
            (123, 7, b"abc".as_slice())
        );
    }

    #[test]
    fn rea_ap_trailer_strip_irap_22_23_and_dynamic_hvcc() {
        let mut d = HevcRtpDepacketizer::new(HevcWireFormat::AnnexB);
        let mut m1 = nal(32);
        m1.extend_from_slice(&DISPLAYSERVICE_NAL_TRAILER);
        let mut m2 = nal(34);
        m2.extend_from_slice(&DISPLAYSERVICE_NAL_TRAILER);
        let mut ap = vec![48 << 1, 1];
        ap.extend_from_slice(&(m1.len() as u16).to_be_bytes());
        ap.extend_from_slice(&m1);
        ap.extend_from_slice(&(m2.len() as u16).to_be_bytes());
        ap.extend_from_slice(&m2);
        let u = d.depacketize(&packet(1, 24_000, &ap)).unwrap();
        assert_eq!(&u.units[0].payload[4..], &nal(32));
        assert_eq!(&u.units[1].payload[4..], &nal(34));

        // RFC 7798 IRAP types 22 and 23 must be recognized as keyframes.
        assert!(d.depacketize(&packet(2, 48_000, &nal(22))).unwrap().units[0].is_keyframe);
        assert!(d.depacketize(&packet(3, 72_000, &nal(23))).unwrap().units[0].is_keyframe);

        // 4:2:0 10-bit SPS with max_sub_layers_minus1=1, temporal_id_nested=0 -> byte16=0xfd, byte17=0xfa, byte18=0xfa, byte21=0x13
        // After 12B PTL: 2b sub_layer flags (00) + 14b reserved (7*2) = 16b (0x00, 0x00),
        // then ue(0)=1, chroma=ue(1)=010, w=ue(0)=1, h=ue(0)=1, conf=0, luma=ue(2)=011, chroma_bd=ue(2)=011 -> 0xAC, 0xD8.
        let sps_10bit = vec![
            33 << 1,
            1,
            0x02,
            0x02,
            0x60,
            0x00,
            0x00,
            0x00,
            0x90,
            0x00,
            0x00,
            0x00,
            0x00,
            0x00,
            120,
            0x00,
            0x00,
            0xAC,
            0xD8,
        ];
        let hvcc = build_hvcc_config(&nal(32), &sps_10bit, &nal(34)).unwrap();
        assert_eq!(hvcc[16], 0xfd);
        assert_eq!(hvcc[17], 0xfa);
        assert_eq!(hvcc[18], 0xfa);
        assert_eq!(hvcc[21], 0x13);
        // Wrong NAL type must be rejected.
        assert!(build_hvcc_config(&nal(19), &sps_10bit, &nal(34)).is_err());
    }

    #[test]
    fn rea_rtp_24khz_unwrapper_reorder_and_idr_cache_invalidation() {
        let mut unwrapper = RtpTimestampUnwrapper::new();
        let t0 = unwrapper.unwrap_to_us(0xFFFF_FF00);
        let t1 = unwrapper.unwrap_to_us(0x0000_0090); // +400 ticks @ 24 kHz = 16,666 us
        assert_eq!(t1 - t0, 16_666);

        let mut reorder = RtpReorderBuffer::new();
        let mut d = HevcRtpDepacketizer::new(HevcWireFormat::AnnexB);
        for pkt in [
            packet(1, 24_000, &nal(32)),
            packet(2, 24_000, &nal(33)),
            packet(3, 24_000, &nal(34)),
            // Out-of-order FU: seq 4, 6, 5
            packet(4, 24_000, &[49 << 1, 1, 0x80 | 19, 0xaa]),
            packet(6, 24_000, &[49 << 1, 1, 0x40 | 19, 0xcc]),
            packet(5, 24_000, &[49 << 1, 1, 19, 0xbb]),
        ] {
            for ordered in reorder.push(pkt) {
                let res = d.depacketize(&ordered).unwrap();
                assert!(!res.needs_pli, "reordered packet must not trigger PLI");
            }
        }
        assert!(
            d.cached_idr().is_some(),
            "IDR should be cached after VPS/SPS/PPS"
        );
        let rev1 = d.param_revision();
        // Parameter set update (e.g. rotation) must increment revision and invalidate stale IDR.
        let new_sps = vec![33 << 1, 1, 99, 100];
        d.depacketize(&packet(7, 48_000, &new_sps)).unwrap();
        assert_eq!(d.param_revision(), rev1 + 1);
        assert!(
            d.cached_idr().is_none(),
            "stale IDR must be invalidated on SPS change"
        );
    }

    #[test]
    fn rea_reorder_flushes_single_loss_within_40ms_and_handles_ssrc_change() {
        fn packet_ssrc(seq: u16, ts: u32, ssrc: u32, data: &[u8]) -> Vec<u8> {
            let mut p = vec![0x80, 0x80];
            p.extend_from_slice(&seq.to_be_bytes());
            p.extend_from_slice(&ts.to_be_bytes());
            p.extend_from_slice(&ssrc.to_be_bytes());
            p.extend_from_slice(data);
            p
        }

        // (a) Single packet loss (seq 2 dropped) must flush subsequent continuous packets within 40ms,
        // NOT wait for 129 packets!
        let mut reorder = RtpReorderBuffer::new();
        assert_eq!(reorder.push(packet_ssrc(1, 24_000, 111, &nal(1))).len(), 1);
        // Drop seq 2; send seq 3 at t=0ms
        assert!(
            reorder
                .push(packet_ssrc(3, 24_400, 111, &nal(1)))
                .is_empty()
        );
        std::thread::sleep(std::time::Duration::from_millis(45));
        let flushed = reorder.push(packet_ssrc(4, 24_800, 111, &nal(1)));
        assert_eq!(
            flushed.len(),
            2,
            "single lost packet must flush buffered seq 3..4 within 40ms instead of stalling 129 packets"
        );

        // (b) SSRC change with sequence jumping >= 0x8000 must reset expected_seq and drop 0 packets.
        let out_new_ssrc = reorder.push(packet_ssrc(0x9000, 1_000, 222, &nal(19)));
        assert_eq!(
            out_new_ssrc.len(),
            1,
            "SSRC change with seq >= 0x8000 jump must not permanently drop stream"
        );
        let out_next = reorder.push(packet_ssrc(0x9001, 1_400, 222, &nal(1)));
        assert_eq!(out_next.len(), 1);
    }
}
