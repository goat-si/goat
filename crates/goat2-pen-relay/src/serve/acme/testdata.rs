//! Fixtures for the unit tests of this folder (the integration tests keep their own copy in
//! tests/p3d_acme_support.rs).

use std::time::SystemTime;

use base64::Engine as _;

pub(crate) const HOST: &str = "relay.example.test";

/// A cache file written by Go with autocert's cachePut encoding (P-256 SEC1 key, leaf for relay.example.test valid
/// 2026-09-01 to 2026-11-30, then its CA). Throw-away keys generated with go1.22 for these tests.
pub(crate) const GO_CACHE_FILE: &str = "-----BEGIN EC PRIVATE KEY-----\nMHcCAQEEIDz82FLX7ZJZKewzeRhVex7wU6qTsAVUnR8rZp1KRRoYoAoGCCqGSM49\nAwEHoUQDQgAEQ48NdOb//WKtQPb9W5c4fuB1CrSt2GZrvIGGGUeuzlzXFn36aSQo\n4yyXtA5xuNF5umgbfMv/YKwCGViVpVEoYA==\n-----END EC PRIVATE KEY-----\n-----BEGIN CERTIFICATE-----\nMIIBozCCAUigAwIBAgIBCDAKBggqhkjOPQQDAjAvMRQwEgYDVQQKEwtQZW4gRml4\ndHVyZTEXMBUGA1UEAxMOUGVuIEZpeHR1cmUgQ0EwHhcNMjYwOTAxMDAwMDAwWhcN\nMjYxMTMwMDAwMDAwWjAdMRswGQYDVQQDExJyZWxheS5leGFtcGxlLnRlc3QwWTAT\nBgcqhkjOPQIBBggqhkjOPQMBBwNCAARDjw105v/9Yq1A9v1blzh+4HUKtK3YZmu8\ngYYZR67OXNcWffppJCjjLJe0DnG40Xm6aBt8y/9grAIZWJWlUShgo2cwZTAOBgNV\nHQ8BAf8EBAMCB4AwEwYDVR0lBAwwCgYIKwYBBQUHAwEwHwYDVR0jBBgwFoAU64Tw\nnv7s7d4fsNZnigjpiE4WDBswHQYDVR0RBBYwFIIScmVsYXkuZXhhbXBsZS50ZXN0\nMAoGCCqGSM49BAMCA0kAMEYCIQCCUkNxQl+Rd4L369y8bxVGiJqdLnATgNpNYlI0\nbTVcXgIhAMzb/KXe5oEdSSjEDjX5lGK09mldk9B1yKKTj423DzLT\n-----END CERTIFICATE-----\n-----BEGIN CERTIFICATE-----\nMIIBkDCCATWgAwIBAgIBBzAKBggqhkjOPQQDAjAvMRQwEgYDVQQKEwtQZW4gRml4\ndHVyZTEXMBUGA1UEAxMOUGVuIEZpeHR1cmUgQ0EwHhcNMjYwMTAxMDAwMDAwWhcN\nMzAwMTAxMDAwMDAwWjAvMRQwEgYDVQQKEwtQZW4gRml4dHVyZTEXMBUGA1UEAxMO\nUGVuIEZpeHR1cmUgQ0EwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAARjFTO4pKsz\nKQ6i4Pu62I+6c5ONU2pDaFgEhF+RGVkmT3wS9v3EIR5z5V1AAR45vMRc+FQpSzZi\nqdUz6T+Kx27zo0IwQDAOBgNVHQ8BAf8EBAMCAoQwDwYDVR0TAQH/BAUwAwEB/zAd\nBgNVHQ4EFgQU64Twnv7s7d4fsNZnigjpiE4WDBswCgYIKoZIzj0EAwIDSQAwRgIh\nANY0wg3kUb+WW7nUqlEWxdPsH1Sy9cfYM/xJWMqD5r2PAiEApP/EpBrAhsvruqEl\n7sNthv3RJ2s6WL5dnrzbZd+WJoQ=\n-----END CERTIFICATE-----\n";

/// Midnight UTC of the given day.
pub(crate) fn utc(year: i32, month: u32, day: u32) -> SystemTime {
    let date = chrono::NaiveDate::from_ymd_opt(year, month, day).unwrap();
    SystemTime::from(date.and_hms_opt(0, 0, 0).unwrap().and_utc())
}

/// The fixture's PEM blocks: (label, DER).
pub(crate) fn fixture_blocks() -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut label = None;
    let mut b64 = String::new();
    for line in GO_CACHE_FILE.lines() {
        if let Some(rest) = line.strip_prefix("-----BEGIN ") {
            label = Some(rest.trim_end_matches("-----").to_owned());
            b64.clear();
        } else if line.starts_with("-----END ") {
            out.push((
                label.take().unwrap(),
                base64::engine::general_purpose::STANDARD
                    .decode(&b64)
                    .unwrap(),
            ));
        } else {
            b64.push_str(line);
        }
    }
    out
}
