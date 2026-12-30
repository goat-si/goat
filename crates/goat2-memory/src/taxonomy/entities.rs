use std::sync::LazyLock;

use regex::Regex;

use super::text::{Normalized, nfc_lower};

// discipline-allow: suppression-reason literal pattern; the taxonomy tests force it to compile
#[allow(
    clippy::expect_used,
    reason = "literal pattern; the taxonomy tests force it to compile"
)]
static EN_ENTITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:The\s+)?((?:[A-Z][A-Za-z0-9'&.\-]*)(?:\s+(?:[A-Z][A-Za-z0-9'&.\-]*|of|and|&|de|van|von)){0,4})\s+(?:is|was|works|teaches|runs|handles|manages|leads|owns|offers|provides|charges|helps|answers|coaches|tutors)\b(.*)$",
    )
    .expect("valid entity regex")
});
// discipline-allow: suppression-reason literal pattern; the taxonomy tests force it to compile
#[allow(
    clippy::expect_used,
    reason = "literal pattern; the taxonomy tests force it to compile"
)]
static KO_PERSON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|\s)([가-힣A-Za-z]{2,10})\s?(?:교수님|교수|선생님|박사님|원장님|대표님|팀장님|과장님|부장님|변호사님|세무사님|님|씨)(?:[^가-힣]|은|는|이|가|께|에게|과|와|의|$)")
        .expect("valid korean person regex")
});
// discipline-allow: suppression-reason literal pattern; the taxonomy tests force it to compile
#[allow(
    clippy::expect_used,
    reason = "literal pattern; the taxonomy tests force it to compile"
)]
static KO_ORG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|\s)([가-힣A-Za-z0-9]{1,12}(?:대학교|대학|학교|학원|병원|은행|회사|재단|연구소|센터|보험))")
        .expect("valid korean org regex")
});
// discipline-allow: suppression-reason literal pattern; the taxonomy tests force it to compile
#[allow(
    clippy::expect_used,
    reason = "literal pattern; the taxonomy tests force it to compile"
)]
static EN_WORK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b((?:[A-Z][A-Za-z0-9'&\-]*\s+){1,4})(?:project|contract|application|thesis|grant|renovation|proposal)\b",
    )
    .expect("valid work regex")
});
// discipline-allow: suppression-reason literal pattern; the taxonomy tests force it to compile
#[allow(
    clippy::expect_used,
    reason = "literal pattern; the taxonomy tests force it to compile"
)]
static KO_WORK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"([가-힣A-Za-z0-9]{2,12}\s?(?:프로젝트|계약|논문|과제|공모전|신청서|리모델링|이사))",
    )
    .expect("valid korean work regex")
});
// discipline-allow: suppression-reason literal pattern; the taxonomy tests force it to compile
#[allow(
    clippy::expect_used,
    reason = "literal pattern; the taxonomy tests force it to compile"
)]
static EN_NAME_RUN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b[A-Z][A-Za-z0-9'&\-]+(?:\s+[A-Z][A-Za-z0-9'&\-]+){0,3}")
        .expect("valid name run regex")
});

const NAME_STOPWORDS: &[&str] = &[
    "i",
    "we",
    "you",
    "he",
    "she",
    "they",
    "it",
    "this",
    "that",
    "these",
    "those",
    "my",
    "our",
    "your",
    "user",
    "the user",
    "memory",
    "goat",
    "lunch",
    "dinner",
    "breakfast",
    "today",
    "tomorrow",
    "everything",
    "nothing",
    "something",
    "everyone",
    "there",
    "here",
];
const KO_STOPNAMES: &[&str] = &[
    "고객",
    "사용자",
    "여러분",
    "우리",
    "저희",
    "당신",
    "선생",
    "교수",
    "손",
    "어머",
    "아버",
];
const PERSON_ROLES: &[&str] = &[
    "advisor",
    "adviser",
    "professor",
    "teacher",
    "tutor",
    "manager",
    "boss",
    "doctor",
    "dentist",
    "therapist",
    "lawyer",
    "attorney",
    "accountant",
    "landlord",
    "landlady",
    "friend",
    "colleague",
    "coworker",
    "co-worker",
    "mentor",
    "recruiter",
    "plumber",
    "electrician",
    "wife",
    "husband",
    "partner",
    "mother",
    "father",
    "mom",
    "dad",
    "sister",
    "brother",
    "son",
    "daughter",
    "aunt",
    "uncle",
    "cousin",
    "grandmother",
    "grandfather",
    "assistant",
    "coach",
    "realtor",
    "cofounder",
    "co-founder",
    "founder",
    "ceo",
    "cto",
    "investor",
    "client",
    "neighbor",
    "roommate",
    "nanny",
    "babysitter",
    "vet",
    "veterinarian",
    "pharmacist",
    "contact",
    "supervisor",
    "classmate",
    "instructor",
    "lecturer",
    "dean",
    "editor",
];
const SCHOOL_WORDS: &[&str] = &["university", "college", "school", "academy", "institute"];
const COURSE_WORDS: &[&str] = &["course", "lecture", "seminar", "module", "class"];
const SERVICE_WORDS: &[&str] = &[
    "service",
    "subscription",
    "app",
    "provider",
    "insurance",
    "plan",
    "platform",
    "airline",
    "carrier",
    "bank",
    "telecom",
    "isp",
    "membership",
    "account",
];
const PLACE_WORDS: &[&str] = &[
    "restaurant",
    "cafe",
    "café",
    "gym",
    "apartment",
    "building",
    "hotel",
    "airport",
    "station",
    "park",
    "office",
    "clinic",
    "hospital",
    "store",
    "shop",
    "salon",
    "pharmacy",
];
const ORG_WORDS: &[&str] = &[
    "company",
    "startup",
    "agency",
    "firm",
    "lab",
    "labs",
    "inc",
    "corp",
    "llc",
    "ltd",
    "department",
    "ministry",
    "nonprofit",
    "foundation",
    "organization",
    "employer",
    "vendor",
    "supplier",
];

fn is_short_acronym(s: &str) -> bool {
    s.len() <= 4 && s.chars().all(|c| c.is_ascii_uppercase())
}

fn kind_from_words(words: &Normalized) -> Option<&'static str> {
    if words.contains_any(PERSON_ROLES) {
        Some("person")
    } else if words.contains_any(SCHOOL_WORDS) {
        Some("school")
    } else if words.contains_any(COURSE_WORDS) {
        Some("course")
    } else if words.contains_any(SERVICE_WORDS) {
        Some("service")
    } else if words.contains_any(PLACE_WORDS) {
        Some("place")
    } else if words.contains_any(ORG_WORDS) {
        Some("org")
    } else {
        None
    }
}

pub(super) fn english_entity(text: &str) -> Option<(String, &'static str)> {
    let first_line = text.trim().lines().next().unwrap_or("");
    let caps = EN_ENTITY.captures(first_line)?;
    let name = caps.get(1)?.as_str().trim().trim_end_matches(['.', '\'']);
    let name = name.strip_suffix("'s").unwrap_or(name);
    if NAME_STOPWORDS.contains(&nfc_lower(name).as_str())
        || name.chars().filter(|c| c.is_alphabetic()).count() < 2
        || is_short_acronym(name)
    {
        return None;
    }
    let name_words = Normalized::new(name);
    // A kind word inside the name ("Hanbit University", "Acme Labs") decides it first.
    let kind = if name_words.contains_any(SCHOOL_WORDS) {
        Some("school")
    } else if name_words.contains_any(ORG_WORDS) {
        Some("org")
    } else if name_words.contains_any(PLACE_WORDS) {
        Some("place")
    } else {
        kind_from_words(&Normalized::new(caps.get(2).map_or("", |m| m.as_str())))
    }?;
    Some((name.to_owned(), kind))
}

pub(super) fn korean_entity(text: &str) -> Option<(String, &'static str)> {
    if let Some(c) = KO_PERSON.captures(text)
        && let Some(name) = c.get(1).map(|m| m.as_str())
        && !KO_STOPNAMES.iter().any(|s| name.starts_with(s))
    {
        return Some((name.to_owned(), "person"));
    }
    if let Some(c) = KO_ORG.captures(text)
        && let Some(name) = c.get(1).map(|m| m.as_str())
        && !KO_STOPNAMES.iter().any(|s| name.starts_with(s))
    {
        let kind = if ["대학교", "대학", "학교", "학원"]
            .iter()
            .any(|s| name.ends_with(s))
        {
            "school"
        } else if name.ends_with("병원") {
            "place"
        } else if name.ends_with("보험") || name.ends_with("은행") {
            "service"
        } else {
            "org"
        };
        return Some((name.to_owned(), kind));
    }
    None
}

pub(super) fn work_subject(text: &str) -> Option<String> {
    if let Some(c) = EN_WORK.captures(text) {
        let name = c.get(1)?.as_str().trim();
        let name = name.strip_prefix("The ").unwrap_or(name).trim();
        if !name.is_empty() && !NAME_STOPWORDS.contains(&nfc_lower(name).as_str()) {
            return Some(name.to_owned());
        }
    }
    if let Some(c) = KO_WORK.captures(text) {
        return Some(c.get(1)?.as_str().trim().to_owned());
    }
    None
}

/// Proper-name phrases a message names (`Dana Kim`, `Hanbit University`, `김민수`, `한빛대학교`), at most
/// four, in order. A single capitalized word counts only when it is not the first word of a
/// sentence; stop words never count. Recall searches each phrase so a page about a named subject is
/// found even when the rest of the message shares nothing with it.
pub fn name_phrases(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: &str| {
        let s = s.trim().trim_end_matches("'s");
        if !s.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(s)) && out.len() < 4 {
            out.push(s.to_owned());
        }
    };
    for m in EN_NAME_RUN.find_iter(text) {
        let words: Vec<&str> = m
            .as_str()
            .split_whitespace()
            .filter(|w| !NAME_STOPWORDS.contains(&nfc_lower(w).as_str()))
            .collect();
        let sentence_start = text[..m.start()]
            .trim_end()
            .chars()
            .last()
            .is_none_or(|c| matches!(c, '.' | '!' | '?' | '\n'));
        let words: Vec<&str> = if sentence_start {
            words.into_iter().skip(1).collect()
        } else {
            words
        };
        let joined = words.join(" ");
        let letters = joined.chars().filter(|c| c.is_alphabetic()).count();
        if (words.len() >= 2 || (words.len() == 1 && letters >= 3)) && !is_short_acronym(&joined) {
            push(&joined);
        }
    }
    for re in [&*KO_PERSON, &*KO_ORG] {
        for c in re.captures_iter(text) {
            if let Some(name) = c.get(1).map(|m| m.as_str())
                && !KO_STOPNAMES.iter().any(|s| name.starts_with(s))
            {
                push(name);
            }
        }
    }
    out
}
