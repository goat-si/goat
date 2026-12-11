//! Topic routing for entries without a project or a site: an entry whose fact already lives on a
//! concept page goes back to that page (so corrections supersede in place, including legacy
//! `concepts/general.md`), otherwise a small deterministic domain table picks
//! `concepts/<domain>.md`, and anything unclassified lands in `concepts/inbox.md`.

use goat2_memory::MemoryError;
use goat2_memory::parts::{FamilyMember, page_family_root, parse_member_path};
use goat2_memory::paths::sanitize_label_slug;
use unicode_normalization::UnicodeNormalization;

use super::{
    TopicClaim, claim_has_key, detect_correction, extract_subject, fact_key_for_subject,
    parse_topic_sections,
};
use crate::memory::service::MemoryService;

/// Page for entries no domain claims.
pub(super) const INBOX_PAGE: &str = "concepts/inbox.md";

/// `(domain, keywords)`; table order breaks score ties. ASCII keywords match whole words (or a
/// phrase of whole words); Hangul keywords match as substrings (particles attach to words).
const DOMAINS: &[(&str, &[&str])] = &[
    (
        "workflow",
        &[
            "git",
            "branch",
            "branches",
            "commit",
            "commits",
            "push",
            "pushed",
            "pushing",
            "rebase",
            "merge",
            "merged",
            "merging",
            "pr",
            "prs",
            "pull request",
            "review",
            "reviews",
            "reviewer",
            "ci",
            "worktree",
            "worktrees",
            "lane",
            "lanes",
            "release",
            "releases",
            "landing",
            "squash",
            "devlog",
            "커밋",
            "푸시",
            "리뷰",
            "머지",
            "브랜치",
            "리베이스",
            "릴리스",
        ],
    ),
    (
        "testing",
        &[
            "test",
            "tests",
            "testing",
            "assert",
            "asserts",
            "assertion",
            "flake",
            "flaky",
            "regression",
            "vitest",
            "playwright",
            "e2e",
            "fixture",
            "fixtures",
            "테스트",
        ],
    ),
    (
        "security",
        &[
            "secret",
            "secrets",
            "token",
            "tokens",
            "credential",
            "credentials",
            "password",
            "passwords",
            "redact",
            "redaction",
            "auth",
            "api key",
            "env",
            "printenv",
            "sandbox",
            "보안",
            "비밀",
            "토큰",
        ],
    ),
    (
        "tooling",
        &[
            "cargo",
            "pnpm",
            "npm",
            "rustup",
            "toolchain",
            "brew",
            "build",
            "builds",
            "clippy",
            "rustfmt",
            "kache",
            "compiler",
            "xcode",
            "gradle",
            "빌드",
        ],
    ),
    (
        "agents",
        &[
            "subagent",
            "subagents",
            "agent",
            "agents",
            "model",
            "models",
            "codex",
            "claude",
            "terra",
            "opus",
            "gpt",
            "prompt",
            "prompts",
            "서브에이전트",
            "에이전트",
            "모델",
        ],
    ),
    (
        "ui",
        &[
            "ui",
            "ux",
            "css",
            "design",
            "layout",
            "component",
            "components",
            "frontend",
            "tailwind",
            "react",
            "디자인",
            "화면",
        ],
    ),
];

fn words_of(text: &str) -> Vec<String> {
    text.nfc()
        .collect::<String>()
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

fn keyword_hits(words: &[String], joined: &str, lower: &str, keyword: &str) -> usize {
    if keyword.is_ascii() {
        if keyword.contains(' ') {
            let padded = format!(" {joined} ");
            padded.matches(&format!(" {keyword} ")).count()
        } else {
            words.iter().filter(|w| w.as_str() == keyword).count()
        }
    } else {
        lower.matches(keyword).count()
    }
}

/// Best-scoring domain over all bullets, or `None` when no keyword occurs.
pub(super) fn domain_for_bullets(bullets: &[String]) -> Option<&'static str> {
    let text = bullets.join("\n");
    let lower = text.nfc().collect::<String>().to_lowercase();
    let words = words_of(&text);
    let joined = words.join(" ");
    let mut best: Option<(&'static str, usize)> = None;
    for (domain, keywords) in DOMAINS {
        let score: usize = keywords
            .iter()
            .map(|k| keyword_hits(&words, &joined, &lower, k))
            .sum();
        if score > 0 && best.is_none_or(|(_, s)| score > s) {
            best = Some((domain, score));
        }
    }
    best.map(|(d, _)| d)
}

/// `concepts/<domain>.md` for the bullets, or [INBOX_PAGE].
pub(super) fn concept_page_for_bullets(bullets: &[String]) -> String {
    match domain_for_bullets(bullets) {
        Some(domain) => format!("concepts/{}.md", sanitize_label_slug(domain)),
        None => INBOX_PAGE.to_owned(),
    }
}

/// `## Current` claims of every concept page (parts included, keyed to their main page), so a
/// later fact with the same key returns to the page that already holds it.
#[derive(Debug, Default)]
pub(super) struct ConceptFactIndex {
    claims: Vec<(String, TopicClaim)>,
    /// Memory v3 routing index (`TAXONOMY.md` hints, names of existing taxonomy pages).
    pub(super) taxonomy: goat2_memory::taxonomy::TaxonomyIndex,
}

impl ConceptFactIndex {
    pub(super) fn from_pages<'a>(pages: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut claims = Vec::new();
        for (path, content) in pages {
            if !path.starts_with("concepts/")
                || parse_member_path(path).is_some_and(|m| m.member == FamilyMember::History)
            {
                continue;
            }
            let root = page_family_root(path);
            for claim in parse_topic_sections(content).current_claims {
                claims.push((root.clone(), claim));
            }
        }
        Self {
            claims,
            taxonomy: goat2_memory::taxonomy::TaxonomyIndex::default(),
        }
    }

    pub(super) async fn load(service: &MemoryService) -> Result<Self, MemoryError> {
        let mut pages = Vec::new();
        for entry in service.list_files(None, false).await? {
            if !entry.path.starts_with("concepts/") {
                continue;
            }
            match service.read_file(entry.path.clone(), false).await {
                Ok(doc) => pages.push((entry.path, doc.content)),
                Err(MemoryError::NotFound { .. }) => {}
                Err(e) => return Err(e),
            }
        }
        let mut index = Self::from_pages(pages.iter().map(|(p, c)| (p.as_str(), c.as_str())));
        let root = service.memory_root().to_path_buf();
        index.taxonomy = tokio::task::spawn_blocking(move || {
            goat2_memory::taxonomy::TaxonomyIndex::load(&root, None)
        })
        .await
        .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))??;
        Ok(index)
    }

    /// Main page already holding a claim this bullet would supersede (same fact key, or same
    /// subject for a correction).
    pub(super) fn page_for_bullet(&self, bullet: &str) -> Option<&str> {
        let subject = extract_subject(bullet);
        let key = fact_key_for_subject(&subject, bullet);
        let is_corr = detect_correction(bullet);
        self.claims
            .iter()
            .find(|(_, c)| {
                claim_has_key(c, &key)
                    || (is_corr && !subject.is_empty() && extract_subject(&c.text) == subject)
            })
            .map(|(p, _)| p.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn domains_score_whole_words_and_hangul_substrings() {
        assert_eq!(
            concept_page_for_bullets(&b(&["Never force-push a PR branch; merge goat2 once."])),
            "concepts/workflow.md"
        );
        assert_eq!(
            concept_page_for_bullets(&b(&["Never print tokens or credentials."])),
            "concepts/security.md"
        );
        assert_eq!(
            concept_page_for_bullets(&b(&["서브에이전트는 full로 보내"])),
            "concepts/agents.md"
        );
        // "prompt" inside "prompted"/"uix" substrings never count.
        assert_eq!(
            concept_page_for_bullets(&b(&["The owner prompted a quick uix sketch"])),
            INBOX_PAGE
        );
        assert_eq!(
            concept_page_for_bullets(&b(&["Lunch is at noon on Fridays."])),
            INBOX_PAGE
        );
    }
}
