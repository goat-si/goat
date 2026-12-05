use super::PhysicalIosError;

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
            let padding = usize::from(*packet.last().unwrap());
            if padding == 0 || padding > end.saturating_sub(offset) {
                return Err(invalid("invalid RTP padding"));
            }
            end -= padding;
        }
        if end.saturating_sub(offset) < 2 {
            return Err(invalid("truncated HEVC payload"));
        }
        let seq = u16::from_be_bytes([packet[2], packet[3]]);
        let timestamp = u32::from_be_bytes(packet[4..8].try_into().unwrap());
        let ssrc = u32::from_be_bytes(packet[8..12].try_into().unwrap());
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
                    } // pymobiledevice3 leaves AP member trailers intact.
                    nals.push(payload[pos..pos + len].to_vec());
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
            match t {
                32 => self.vps = Some(nal.clone()),
                33 => self.sps = Some(nal.clone()),
                34 => self.pps = Some(nal.clone()),
                _ => {}
            }
            let key = (16..=21).contains(&t);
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
            result.units.push(DecodedHevcUnit {
                timestamp,
                is_keyframe: key,
                has_param_sets,
                discontinuity: std::mem::take(&mut self.pending_discontinuity),
                wire_format: self.wire_format,
                payload: output,
            });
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

pub fn build_hvcc_config(vps: &[u8], sps: &[u8], pps: &[u8]) -> Result<Vec<u8>, PhysicalIosError> {
    if [vps, sps, pps]
        .iter()
        .any(|n| n.len() < 2 || n.len() > u16::MAX as usize)
    {
        return Err(invalid("invalid parameter set"));
    }
    // Profile-tier-level is encoded in SPS RBSP following its initial 4 bits.
    let mut rbsp = Vec::new();
    let mut zeros = 0;
    for &b in &sps[2..] {
        if zeros >= 2 && b == 3 {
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
    let mut out = vec![1, rbsp[1]];
    out.extend_from_slice(&rbsp[2..12]);
    out.push(rbsp[12]);
    out.extend_from_slice(&[0xf0, 0, 0xfc, 0xfc, 0xf8, 0xf8, 0, 0, 0x0f, 3]);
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
        u64::from_be_bytes(frame[8..16].try_into().unwrap()),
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
        assert_eq!(&u.units[0].payload[4..], &n);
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
}
