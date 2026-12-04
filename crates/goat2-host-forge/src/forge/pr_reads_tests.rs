use super::*;
use crate::forge::host::{ForgeHost, ForgeHostConfig};
use goat2_contracts::ThreadId;

#[test]
fn reverse_links_match_identity_and_follow_unlink() {
    let data = tempfile::tempdir().unwrap();
    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig::default()),
        None,
    );
    let a = ThreadId::new("thread-a");
    let b = ThreadId::new("thread-b");
    let c = ThreadId::new("thread-c");
    let pr = make_pr_summary(1, "feature", PullRequestState::Open, "One");
    let mut other = pr.clone();
    other.number = NonZeroU32::new(2).unwrap();
    forge.link_thread_pr(a.clone(), data.path().into(), pr.clone());
    forge.link_thread_pr(b.clone(), data.path().into(), pr);
    forge.link_thread_pr(c, data.path().into(), other);
    let query = goat2_contracts::PullRequestRef {
        host: "GITHUB.COM".into(),
        repository: "OWNER/REPO".into(),
        number: NonZeroU32::new(1).unwrap(),
    };
    let found = forge.pull_request_linked_threads(&query);
    assert_eq!(found.len(), 2);
    assert!(found.contains(&a) && found.contains(&b));
    assert!(forge.unlink_thread_pr(&a, &query));
    assert_eq!(forge.pull_request_linked_threads(&query), vec![b]);
}
