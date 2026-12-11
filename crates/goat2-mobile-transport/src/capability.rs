//! Capability negotiation: the client offers tokens, the host grants the subset it supports, and the
//! client checks the grant. Every rule fails closed: an unknown token is ignored, a malformed offer is
//! refused, and a capability that needs another one is dropped when the other is missing.

/// QUIC as the session transport (carries SchemaBinary frames, so it needs the binary codec).
pub const TRANSPORT_QUIC_V1: &str = "transport/quic-v1";
/// SchemaBinary v1 frames ([crate::frame]).
pub const CODEC_SCHEMA_BINARY_V1: &str = "codec/schema-binary-v1";
/// The S2 credit window and its acknowledgements ([crate::flow]).
pub const FLOW_CREDIT_WINDOW_V1: &str = "flow/credit-window-v1";
/// zstd-compressed SchemaBinary payloads. Optional: peers without a zstd decoder never offer it.
pub const CODEC_ZSTD_V1: &str = "codec/zstd-v1";

/// Most tokens one offer may carry.
pub const MAX_OFFER_TOKENS: usize = 16;
/// Longest token accepted in an offer.
pub const MAX_TOKEN_BYTES: usize = 64;

/// A set of transport capabilities: an offer, what one side supports, or a grant.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    pub quic: bool,
    pub schema_binary: bool,
    pub credit_window: bool,
    pub zstd: bool,
}

/// Why an offer was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OfferError {
    #[error("offer carries more than {MAX_OFFER_TOKENS} tokens")]
    TooManyTokens,
    #[error("offer token longer than {MAX_TOKEN_BYTES} bytes")]
    TokenTooLong,
}

/// Why a client refuses the host's grant.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GrantError {
    #[error("grant names {0}, which was not offered")]
    NotOffered(&'static str),
    #[error("grant is inconsistent: {0}")]
    Inconsistent(&'static str),
}

impl Capabilities {
    /// Everything this crate implements.
    pub const ALL: Self = Self {
        quic: true,
        schema_binary: true,
        credit_window: true,
        zstd: true,
    };

    /// Parses an offer. Unknown tokens are ignored so newer clients can offer more; a duplicate is
    /// harmless. Too many or too long tokens refuse the whole offer.
    pub fn from_tokens<'a>(tokens: impl IntoIterator<Item = &'a str>) -> Result<Self, OfferError> {
        let mut caps = Self::default();
        for (index, token) in tokens.into_iter().enumerate() {
            if index >= MAX_OFFER_TOKENS {
                return Err(OfferError::TooManyTokens);
            }
            if token.len() > MAX_TOKEN_BYTES {
                return Err(OfferError::TokenTooLong);
            }
            match token {
                TRANSPORT_QUIC_V1 => caps.quic = true,
                CODEC_SCHEMA_BINARY_V1 => caps.schema_binary = true,
                FLOW_CREDIT_WINDOW_V1 => caps.credit_window = true,
                CODEC_ZSTD_V1 => caps.zstd = true,
                _ => {}
            }
        }
        Ok(caps)
    }

    /// The tokens of this set, in a fixed order.
    pub fn tokens(&self) -> Vec<&'static str> {
        let mut out = Vec::with_capacity(4);
        if self.quic {
            out.push(TRANSPORT_QUIC_V1);
        }
        if self.schema_binary {
            out.push(CODEC_SCHEMA_BINARY_V1);
        }
        if self.credit_window {
            out.push(FLOW_CREDIT_WINDOW_V1);
        }
        if self.zstd {
            out.push(CODEC_ZSTD_V1);
        }
        out
    }

    /// Binary frames are allowed only with both the codec and the credit window: a peer that could
    /// send binary without backpressure is refused.
    pub fn binary_allowed(&self) -> bool {
        self.schema_binary && self.credit_window
    }

    fn intersect(self, other: Self) -> Self {
        Self {
            quic: self.quic && other.quic,
            schema_binary: self.schema_binary && other.schema_binary,
            credit_window: self.credit_window && other.credit_window,
            zstd: self.zstd && other.zstd,
        }
    }

    /// Drops every capability whose prerequisite is missing: zstd and QUIC need the binary codec,
    /// and the codec and the credit window only come together.
    fn closed(mut self) -> Self {
        if !self.binary_allowed() {
            self = Self::default();
        }
        self
    }
}

/// The host's side: grants the offered capabilities it supports, closed under the dependency rules.
pub fn negotiate(offer: Capabilities, supported: Capabilities) -> Capabilities {
    offer.intersect(supported).closed()
}

/// The client's side: a grant must be a subset of the offer and satisfy the dependency rules, or the
/// client refuses it (and keeps the text path).
pub fn accept_grant(offer: Capabilities, grant: Capabilities) -> Result<Capabilities, GrantError> {
    let pairs = [
        (grant.quic, offer.quic, TRANSPORT_QUIC_V1),
        (
            grant.schema_binary,
            offer.schema_binary,
            CODEC_SCHEMA_BINARY_V1,
        ),
        (
            grant.credit_window,
            offer.credit_window,
            FLOW_CREDIT_WINDOW_V1,
        ),
        (grant.zstd, offer.zstd, CODEC_ZSTD_V1),
    ];
    for (granted, offered, token) in pairs {
        if granted && !offered {
            return Err(GrantError::NotOffered(token));
        }
    }
    if grant.schema_binary != grant.credit_window {
        return Err(GrantError::Inconsistent(
            "schema-binary and credit-window come together",
        ));
    }
    if (grant.zstd || grant.quic) && !grant.binary_allowed() {
        return Err(GrantError::Inconsistent(
            "zstd and quic need the binary codec",
        ));
    }
    Ok(grant)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_needs_both_codec_and_credit_window() {
        let codec_only =
            Capabilities::from_tokens([CODEC_SCHEMA_BINARY_V1, CODEC_ZSTD_V1]).unwrap();
        assert_eq!(
            negotiate(codec_only, Capabilities::ALL),
            Capabilities::default()
        );
        let both =
            Capabilities::from_tokens([CODEC_SCHEMA_BINARY_V1, FLOW_CREDIT_WINDOW_V1]).unwrap();
        let granted = negotiate(both, Capabilities::ALL);
        assert!(granted.binary_allowed());
        assert!(!granted.zstd && !granted.quic);
    }

    #[test]
    fn host_grants_only_what_it_supports() {
        let offer = Capabilities::ALL;
        let host = Capabilities {
            quic: false,
            ..Capabilities::ALL
        };
        let granted = negotiate(offer, host);
        assert!(!granted.quic);
        assert!(granted.zstd && granted.binary_allowed());
        assert_eq!(
            negotiate(
                Capabilities::from_tokens([TRANSPORT_QUIC_V1]).unwrap(),
                Capabilities::ALL
            ),
            Capabilities::default(),
            "quic without the binary codec is not granted"
        );
    }

    #[test]
    fn malformed_offers_are_refused_and_unknown_tokens_ignored() {
        let many = vec!["x/unknown"; MAX_OFFER_TOKENS + 1];
        assert_eq!(
            Capabilities::from_tokens(many),
            Err(OfferError::TooManyTokens)
        );
        let long = "x".repeat(MAX_TOKEN_BYTES + 1);
        assert_eq!(
            Capabilities::from_tokens([long.as_str()]),
            Err(OfferError::TokenTooLong)
        );
        assert_eq!(
            Capabilities::from_tokens(["codec/schema-binary-v2", "transport/quic"]).unwrap(),
            Capabilities::default()
        );
    }

    #[test]
    fn client_refuses_a_grant_beyond_its_offer_or_inconsistent() {
        let offer =
            Capabilities::from_tokens([CODEC_SCHEMA_BINARY_V1, FLOW_CREDIT_WINDOW_V1]).unwrap();
        assert_eq!(
            accept_grant(offer, Capabilities::ALL),
            Err(GrantError::NotOffered(TRANSPORT_QUIC_V1))
        );
        let half = Capabilities {
            schema_binary: true,
            ..Capabilities::default()
        };
        assert!(matches!(
            accept_grant(offer, half),
            Err(GrantError::Inconsistent(_))
        ));
        assert_eq!(accept_grant(offer, offer), Ok(offer));
        assert_eq!(
            accept_grant(offer, Capabilities::default()),
            Ok(Capabilities::default())
        );
    }
}
