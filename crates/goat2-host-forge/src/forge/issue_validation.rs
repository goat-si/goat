use goat2_contracts::{IssueActor, IssueDetail, PullRequestRef};

pub(super) fn valid_comments(
    page: &goat2_contracts::IssueCommentPage,
    reference: &PullRequestRef,
    page_number: u16,
) -> bool {
    let actual_page = page.page.unwrap_or(page_number);
    page.items.len() <= 20
        && (1..=15000).contains(&actual_page)
        && (page_number == 0 || actual_page == page_number)
        && page.has_older == (actual_page > 1)
        && page.items.iter().all(|comment| {
            comment.id > 0
                && comment.id <= 9_007_199_254_740_991
                && comment.body.len() <= 4096
                && comment.created_at.len() <= 64
                && chrono::DateTime::parse_from_rfc3339(&comment.created_at).is_ok()
                && comment.author.as_ref().is_none_or(valid_actor)
                && comment.url.len() <= 2048
                && url::Url::parse(&comment.url).is_ok_and(|url| {
                    let expected = format!(
                        "https://{}/{}/issues/{}#issuecomment-{}",
                        reference.host, reference.repository, reference.number, comment.id
                    );
                    url::Url::parse(&expected).is_ok_and(|wanted| {
                        url == wanted && url.username().is_empty() && url.password().is_none()
                    })
                })
        })
}

fn valid_actor(actor: &IssueActor) -> bool {
    !actor.login.trim().is_empty()
        && actor.login.encode_utf16().count() <= 100
        && actor
            .name
            .as_ref()
            .is_none_or(|name| name.encode_utf16().count() <= 256)
        && actor.avatar_url.as_ref().is_none_or(|value| {
            value.len() <= 2048
                && url::Url::parse(value).is_ok_and(|url| {
                    url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
                })
        })
}
pub(super) fn valid_issue(issue: &IssueDetail, reference: &PullRequestRef) -> bool {
    if issue.host != reference.host
        || issue.repository != reference.repository
        || issue.number != reference.number
        || issue.title.trim().is_empty()
        || issue.title.encode_utf16().count() > 1024
        || issue.body.len() > 4096
        || issue
            .state_reason
            .as_ref()
            .is_some_and(|s| s.encode_utf16().count() > 100)
        || issue.labels.len() > 100
        || issue.assignees.len() > 100
        || issue
            .author
            .as_ref()
            .is_some_and(|actor| !valid_actor(actor))
        || issue.assignees.iter().any(|actor| !valid_actor(actor))
        || issue.labels.iter().any(|label| {
            label.name.trim().is_empty()
                || label.name.encode_utf16().count() > 256
                || label.color.len() != 6
                || !label.color.bytes().all(|ch| ch.is_ascii_hexdigit())
        })
        || issue.url.len() > 2048
    {
        return false;
    }
    let Ok(url) = url::Url::parse(&issue.url) else {
        return false;
    };
    let Ok(expected) = url::Url::parse(&format!("https://{}", reference.host)) else {
        return false;
    };
    if url.scheme() != "https"
        || url.host_str() != expected.host_str()
        || url.port_or_known_default() != expected.port_or_known_default()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || expected.path() != "/"
        || !expected.username().is_empty()
        || expected.password().is_some()
    {
        return false;
    }
    let path = format!("/{}/issues/{}", reference.repository, reference.number);
    url.path().eq_ignore_ascii_case(&path)
}

pub(super) fn valid_issue_list_item(
    item: &goat2_contracts::IssueListItem,
    reference: &PullRequestRef,
) -> bool {
    let detail = IssueDetail {
        host: item.host.clone(),
        repository: item.repository.clone(),
        number: item.number,
        url: item.url.clone(),
        title: item.title.clone(),
        state: item.state.clone(),
        state_reason: item.state_reason.clone(),
        body: String::new(),
        comment_count: item.comment_count,
        author: item.author.clone(),
        labels: item.labels.clone(),
        assignees: item.assignees.clone(),
        body_truncated: None,
    };
    item.updated_at.len() <= 64
        && chrono::DateTime::parse_from_rfc3339(&item.updated_at).is_ok()
        && valid_issue(&detail, reference)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn issue_identity_and_bounds_fail_closed() {
        let reference = PullRequestRef {
            host: "github.com".into(),
            repository: "owner/repo".into(),
            number: 42.try_into().unwrap(),
        };
        let value = json!({"host":"github.com","repository":"owner/repo","number":42,"url":"https://github.com/owner/repo/issues/42","title":"Title","state":"open","stateReason":null,"body":"Body","commentCount":0,"author":null,"labels":[],"assignees":[]});
        let issue: IssueDetail = serde_json::from_value(value.clone()).unwrap();
        assert!(valid_issue(&issue, &reference));
        for (field, invalid) in [
            ("url", json!("https://evil.example/owner/repo/issues/42")),
            ("number", json!(43)),
            ("body", json!("x".repeat(65537))),
            ("labels", json!([{ "name": "bug", "color": "bad" }])),
        ] {
            let mut bad = value.clone();
            bad[field] = invalid;
            let issue: IssueDetail = serde_json::from_value(bad).unwrap();
            assert!(!valid_issue(&issue, &reference), "{field}");
        }
    }
}
