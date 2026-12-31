use std::collections::HashSet;
use std::sync::OnceLock;

struct PublicSuffixTable {
    exact: HashSet<&'static str>,
    wildcards: HashSet<&'static str>,
    exceptions: HashSet<&'static str>,
}

static TABLE: OnceLock<PublicSuffixTable> = OnceLock::new();

pub fn is_public_suffix(raw_domain: &str) -> bool {
    let domain = raw_domain.to_lowercase();
    let labels: Vec<_> = domain.split('.').collect();
    domain != "localhost" && !labels.contains(&"") && suffix_len(&labels) == labels.len()
}

/// Whether both are https origins of one registrable domain. Addresses, bare suffixes and names of different
/// customers of a shared host (a.github.io and b.github.io) are never one site.
pub fn is_same_secure_site(a: &str, b: &str) -> bool {
    let site = |origin: &str| {
        let url = url::Url::parse(origin).ok()?;
        let host = url.domain().filter(|_| url.scheme() == "https")?;
        let labels: Vec<_> = host.split('.').collect();
        let start = labels.len().checked_sub(suffix_len(&labels) + 1)?;
        (!labels.contains(&"")).then(|| labels[start..].join("."))
    };
    site(a).is_some_and(|a| site(b) == Some(a))
}

/// How many of the last labels are the public suffix, at least one.
fn suffix_len(labels: &[&str]) -> usize {
    let table = TABLE.get_or_init(|| {
        let mut table = PublicSuffixTable {
            exact: HashSet::new(),
            wildcards: HashSet::new(),
            exceptions: HashSet::new(),
        };
        for line in include_str!("public_suffix_list.txt")
            .lines()
            .map(str::trim)
        {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(rule) = line.strip_prefix('!') {
                table.exceptions.insert(rule);
            } else if let Some(rule) = line.strip_prefix("*.") {
                table.wildcards.insert(rule);
            } else {
                table.exact.insert(line);
            }
        }
        table
    });
    let mut prevailing = 1;
    for start in 0..labels.len() {
        let candidate = labels[start..].join(".");
        let len = labels.len() - start;
        if table.exceptions.contains(candidate.as_str()) {
            return len.saturating_sub(1).max(1);
        }
        if table.exact.contains(candidate.as_str()) && len > prevailing {
            prevailing = len;
        }
        if start + 1 < labels.len()
            && table
                .wildcards
                .contains(labels[start + 1..].join(".").as_str())
            && len > prevailing
        {
            prevailing = len;
        }
    }
    prevailing
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_site_is_one_registrable_domain_over_https() {
        for (a, b, same) in [
            ("https://a.shop.example", "https://shop.example:444", true),
            ("https://a.co.uk", "https://login.a.co.uk", true),
            ("http://www.shop.example", "https://id.shop.example", false),
            ("https://bank.example", "https://evil.example", false),
            ("https://a.co.uk", "https://b.co.uk", false),
            ("https://a.github.io", "https://b.github.io", false),
            ("https://a.b.kobe.jp", "https://c.d.kobe.jp", false),
            ("https://192.0.2.1", "https://192.0.2.1", false),
            ("null", "null", false),
        ] {
            assert_eq!(super::is_same_secure_site(a, b), same, "{a} {b}");
        }
    }
}
