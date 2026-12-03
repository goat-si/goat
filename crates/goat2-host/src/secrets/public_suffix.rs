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
    if domain.is_empty() || domain == "localhost" || labels.contains(&"") {
        return false;
    }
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
            return len.saturating_sub(1).max(1) == labels.len();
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
    prevailing == labels.len()
}
