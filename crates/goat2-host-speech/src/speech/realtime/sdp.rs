//! The DTLS certificate fingerprint in a WebRTC session description is what ties the media to the peer
//! that negotiated it. A description that names no SHA-256 fingerprint, or a broken one, is refused.

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(super) enum FingerprintError {
    #[error("the session description has no SHA-256 DTLS fingerprint")]
    Missing,
    #[error("the session description uses an unsupported DTLS fingerprint hash")]
    Unsupported,
    #[error("the session description has a malformed DTLS fingerprint")]
    Malformed,
    #[error("the session description names two different DTLS certificates for one section")]
    Conflicting,
}

#[derive(Default)]
struct Section {
    /// A section with port 0 is rejected or carried by another one, and needs no fingerprint of its own.
    skipped: bool,
    sha256: Option<Vec<u8>>,
}

fn strip_prefix_ignore_case<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    let head = line.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &line[prefix.len()..])
}

fn hex_pairs(value: &str, bytes: usize) -> Option<Vec<u8>> {
    let pairs: Vec<u8> = value
        .split(':')
        .map(|pair| {
            (pair.len() == 2 && pair.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| u8::from_str_radix(pair, 16).ok())
                .flatten()
        })
        .collect::<Option<_>>()?;
    (pairs.len() == bytes).then_some(pairs)
}

impl Section {
    fn add(&mut self, value: &str) -> Result<(), FingerprintError> {
        let mut words = value.split_ascii_whitespace();
        let (Some(hash), Some(print), None) = (words.next(), words.next(), words.next()) else {
            return Err(FingerprintError::Malformed);
        };
        let bytes = match hash.to_ascii_lowercase().as_str() {
            "sha-256" => 32,
            // Stronger hashes may stand beside SHA-256. They never replace it.
            "sha-384" => 48,
            "sha-512" => 64,
            _ => return Err(FingerprintError::Unsupported),
        };
        let print = hex_pairs(print, bytes).ok_or(FingerprintError::Malformed)?;
        if bytes != 32 {
            return Ok(());
        }
        match &self.sha256 {
            Some(known) if *known != print => Err(FingerprintError::Conflicting),
            _ => {
                self.sha256 = Some(print);
                Ok(())
            }
        }
    }
}

/// Every media section in use needs a SHA-256 fingerprint, its own or the session's.
pub(super) fn verify_dtls_fingerprint(sdp: &str) -> Result<(), FingerprintError> {
    let mut session = Section::default();
    let mut media: Vec<Section> = Vec::new();
    for line in sdp.lines().map(str::trim_end) {
        if let Some(description) = strip_prefix_ignore_case(line, "m=") {
            media.push(Section {
                skipped: description.split_ascii_whitespace().nth(1) == Some("0"),
                sha256: None,
            });
        } else if let Some(value) = strip_prefix_ignore_case(line, "a=fingerprint:") {
            media.last_mut().unwrap_or(&mut session).add(value)?;
        }
    }
    let covered = session.sha256.is_some()
        || (media.iter().any(|section| section.sha256.is_some())
            && media
                .iter()
                .all(|section| section.skipped || section.sha256.is_some()));
    if covered {
        Ok(())
    } else {
        Err(FingerprintError::Missing)
    }
}

/// The smallest description the check accepts.
#[cfg(test)]
pub(super) const TEST_SDP: &str = "v=0\r\na=fingerprint:sha-256 00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF\r\n";

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF";

    fn check(lines: &[&str]) -> Result<(), FingerprintError> {
        verify_dtls_fingerprint(&lines.join("\r\n"))
    }

    #[test]
    fn accepts_the_shapes_browsers_and_providers_send() {
        let print = format!("a=fingerprint:sha-256 {A}");
        let lower = print.to_ascii_lowercase();
        let upper_name = format!("a=fingerprint:SHA-256 {A}");
        let audio = "m=audio 9 UDP/TLS/RTP/SAVPF 111";
        let data = "m=application 9 UDP/DTLS/SCTP webrtc-datachannel";
        assert_eq!(verify_dtls_fingerprint(TEST_SDP), Ok(()));
        // One per section, one for the session, a data section, and bare line feeds.
        assert_eq!(check(&["v=0", audio, &print, data, &print]), Ok(()));
        assert_eq!(check(&["v=0", &print, audio, data]), Ok(()));
        assert_eq!(check(&["v=0", audio, &lower]), Ok(()));
        assert_eq!(check(&["v=0", audio, &upper_name]), Ok(()));
        assert_eq!(
            verify_dtls_fingerprint(&format!("v=0\n{audio}\n{print}\n")),
            Ok(())
        );
        // A rejected section carries none.
        assert_eq!(
            check(&["v=0", audio, &print, "m=video 0 UDP/TLS/RTP/SAVPF 0"]),
            Ok(())
        );
        let sha512 = format!("a=fingerprint:sha-512 {A}:{A}");
        assert_eq!(check(&["v=0", audio, &sha512, &print]), Ok(()));
    }

    #[test]
    fn refuses_missing_weak_malformed_and_conflicting_fingerprints() {
        use FingerprintError as E;
        let print = format!("a=fingerprint:sha-256 {A}");
        let audio = "m=audio 9 UDP/TLS/RTP/SAVPF 111";
        assert_eq!(check(&["v=0"]), Err(E::Missing));
        assert_eq!(check(&["v=0", audio]), Err(E::Missing));
        assert_eq!(check(&["v=0", audio, &print, audio]), Err(E::Missing));
        assert_eq!(
            check(&["v=0", "m=audio 0 UDP/TLS/RTP/SAVPF 0"]),
            Err(E::Missing)
        );
        let sha512 = format!("a=fingerprint:sha-512 {A}:{A}");
        assert_eq!(check(&["v=0", audio, &sha512]), Err(E::Missing));
        for weak in [
            "a=fingerprint:sha-1 00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33",
            "a=fingerprint:md5 00",
        ] {
            assert_eq!(check(&["v=0", audio, &print, weak]), Err(E::Unsupported));
        }
        for broken in [
            "a=fingerprint:sha-256".to_owned(),
            format!("a=fingerprint:sha-256 {}", &A[3..]),
            format!("a=fingerprint:sha-256 {A}:00"),
            format!("a=fingerprint:sha-256 {}", A.replace(':', "")),
            format!("a=fingerprint:sha-256 {}", A.replace("FF", "+F")),
            format!("a=fingerprint:sha-256 {A} extra"),
        ] {
            assert_eq!(check(&["v=0", audio, &broken]), Err(E::Malformed));
        }
        let other = print.replace("00:11", "01:11");
        assert_eq!(check(&["v=0", audio, &print, &other]), Err(E::Conflicting));
    }
}
