use super::*;

fn rules(hosts: &[&str], ports: &[u16]) -> Result<EgressRules, SandboxError> {
    EgressRules::from_policy(&NetworkPolicy::Allowlist {
        hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
        ports: ports.to_vec(),
    })
}

fn allows(rules: &EgressRules, authority: &str) -> bool {
    parse_authority(authority, None).is_some_and(|target| rules.allows(&target))
}

#[test]
fn names_match_exactly_and_wildcards_match_only_below() {
    let rules = rules(&["Api.Example.com", "*.cdn.example.net"], &[443, 8443]).unwrap();
    for yes in [
        "api.example.com:443",
        "API.EXAMPLE.COM.:8443",
        "a.cdn.example.net:443",
        "a.b.cdn.example.net:443",
    ] {
        assert!(allows(&rules, yes), "{yes}");
    }
    for no in [
        "example.com:443",
        "x.api.example.com:443",
        "api.example.com.evil.test:443",
        "evilapi.example.com:443",
        "cdn.example.net:443",
        "evilcdn.example.net:443",
        ".cdn.example.net:443",
        "*.cdn.example.net:443",
        "api.example.com:22",
        "a.cdn.example.net:80",
        "93.184.216.34:443",
    ] {
        assert!(!allows(&rules, no), "{no}");
    }
}

#[test]
fn wildcards_need_two_labels_and_stand_only_in_front() {
    for bad in [
        "*",
        "*.com",
        "*example.com",
        "a.*.com",
        "*.*.example.com",
        "*.10.0.0.1",
        "*.",
    ] {
        assert!(rules(&[bad], &[443]).is_err(), "{bad}");
    }
    assert!(rules(&["*.example.com"], &[443]).is_ok());
}

#[test]
fn a_listed_address_never_overrides_the_refused_ranges() {
    for bad in [
        "127.0.0.1",
        "169.254.169.254",
        "10.1.2.3",
        "::1",
        "::ffff:127.0.0.1",
        "fd00:ec2::254",
    ] {
        assert!(rules(&[bad], &[443]).is_err(), "{bad}");
    }
    let rules = rules(&["93.184.216.34", "2606:2800:220:1::1"], &[443]).unwrap();
    assert!(allows(&rules, "93.184.216.34:443"));
    assert!(allows(&rules, "[::ffff:93.184.216.34]:443"));
    assert!(allows(&rules, "[2606:2800:220:1:0:0:0:1]:443"));
    assert!(!allows(&rules, "93.184.216.35:443"));
}

#[test]
fn spellings_a_resolver_reads_as_addresses_are_no_names() {
    for bad in [
        "127.1",
        "2130706433",
        "0x7f000001",
        "0x7f.1",
        "017700000001",
        "1.2.3.4.5",
        "example.123",
        "",
        ".",
        "a..b",
        "-a.b",
        "a_b.c",
        "a b",
        "a%2e.b",
        "[::1",
        "::1]",
        "[127.0.0.1]",
        "[fe80::1%en0]",
        "exämple.com",
    ] {
        assert_eq!(parse_host(bad), None, "{bad}");
    }
}

#[test]
fn authorities_have_one_reading() {
    for bad in [
        "example.com",
        "example.com:",
        "example.com:0",
        "example.com:65536",
        "example.com:+80",
        "example.com:080000",
        "user@example.com:443",
        "example.com:443:443",
        "::1:443",
        "[::1]443",
        "[::1]",
        "example.com:44 3",
    ] {
        assert_eq!(parse_authority(bad, None), None, "{bad}");
    }
    assert_eq!(parse_authority("example.com", Some(80)).unwrap().port, 80);
    assert_eq!(
        parse_authority("[2606:2800::1]:443", None)
            .unwrap()
            .to_string(),
        "[2606:2800::1]:443"
    );
}

#[test]
fn only_public_addresses_pass() {
    for bad in [
        "0.0.0.0",
        "0.1.2.3",
        "10.0.0.1",
        "10.255.255.255",
        "100.64.0.1",
        "100.100.100.200",
        "100.127.255.255",
        "127.0.0.1",
        "127.255.255.254",
        "169.254.0.1",
        "169.254.169.254",
        "172.16.0.1",
        "172.31.255.255",
        "192.0.0.192",
        "192.0.2.1",
        "192.88.99.1",
        "192.168.0.1",
        "198.18.0.1",
        "198.19.255.255",
        "198.51.100.1",
        "203.0.113.1",
        "224.0.0.1",
        "239.255.255.255",
        "240.0.0.1",
        "255.255.255.255",
        "168.63.129.16",
        "::",
        "::1",
        "::ffff:10.0.0.1",
        "::ffff:169.254.169.254",
        "::127.0.0.1",
        "64:ff9b::a00:1",
        "64:ff9b::a9fe:a9fe",
        "64:ff9b:1::1",
        "100::1",
        "2001::1",
        "2001:1ff::1",
        "2001:db8::1",
        "2002:7f00:1::1",
        "3fff::1",
        "3fff:fff::1",
        "4000::1",
        "5f00::1",
        "fc00::1",
        "fd00:ec2::254",
        "fe80::1",
        "fec0::1",
        "ff02::1",
    ] {
        assert!(!is_public_address(bad.parse().unwrap()), "{bad}");
    }
    for good in [
        "1.1.1.1",
        "9.255.255.255",
        "11.0.0.0",
        "100.63.255.255",
        "100.128.0.0",
        "172.15.255.255",
        "172.32.0.0",
        "192.167.255.255",
        "198.17.255.255",
        "198.20.0.0",
        "223.255.255.255",
        "168.63.129.17",
        "2606:4700::1111",
        "2001:200::1",
        "2001:4860:4860::8888",
        "3fff:1000::1",
        "64:ff9b::101:101",
        "::ffff:1.1.1.1",
    ] {
        assert!(is_public_address(good.parse().unwrap()), "{good}");
    }
}
