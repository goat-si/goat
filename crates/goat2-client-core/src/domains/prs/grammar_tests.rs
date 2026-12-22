//! Links, the search grammar, action gates and the checks rollup. Query and gate cases are ported from
//! `pullRequestQuery.test.ts`, `pullRequestSearch.logic.test.ts`, `pullRequestActions.test.ts` and
//! `gitActions.test.ts`.

use goat2_contracts::{
    GitStackedAction, GitStatusResult, MergeCapabilities, PullRequestAction, PullRequestCheck,
    PullRequestCheckStatus, PullRequestChecksState, PullRequestDetail, PullRequestMergeMethod,
    PullRequestMergeability, PullRequestPermissionsResult, PullRequestState,
    PullRequestUpdateMethod,
};
use serde_json::json;

use super::*;

fn pr_link(raw: &str) -> (String, String, u32, String) {
    let link = parse_pull_request_url(raw).unwrap_or_else(|error| panic!("{raw}: {error}"));
    let pr = link.reference;
    (pr.host, pr.repository, pr.number.get(), link.canonical_url)
}

#[test]
fn pull_request_links_of_every_forge_read_as_identity_and_canonical_url() {
    for (raw, host, repository, number, canonical) in [
        (
            " https://GitHub.com/acme/goat/pull/42/files?w=1#diff ",
            "github.com",
            "acme/goat",
            42,
            "https://github.com/acme/goat/pull/42",
        ),
        (
            "https://gitlab.example.com/group/sub/repo/-/merge_requests/19",
            "gitlab.example.com",
            "group/sub/repo",
            19,
            "https://gitlab.example.com/group/sub/repo/-/merge_requests/19",
        ),
        (
            "http://user:secret@git.local:3000/acme/goat/pulls/7",
            "git.local:3000",
            "acme/goat",
            7,
            "http://git.local:3000/acme/goat/pulls/7",
        ),
        (
            "https://bitbucket.org/acme/goat/pull-requests/3/diff",
            "bitbucket.org",
            "acme/goat",
            3,
            "https://bitbucket.org/acme/goat/pull-requests/3",
        ),
    ] {
        assert_eq!(
            pr_link(raw),
            (host.into(), repository.into(), number, canonical.into())
        );
    }
}

#[test]
fn issue_links_read_apart_from_pull_requests() {
    let issue = parse_issue_url("https://github.com/acme/goat/issues/10#issuecomment-1").unwrap();
    assert_eq!(issue.reference.repository, "acme/goat");
    assert_eq!(issue.reference.number.get(), 10);
    assert_eq!(
        issue.canonical_url,
        "https://github.com/acme/goat/issues/10"
    );
    let item = parse_issue_url("https://gitlab.com/group/sub/repo/-/work_items/8").unwrap();
    assert_eq!(item.reference.repository, "group/sub/repo");
    assert_eq!(
        item.canonical_url,
        "https://gitlab.com/group/sub/repo/-/work_items/8"
    );
    assert_eq!(
        parse_issue_url("https://github.com/acme/goat/pull/10"),
        Err(ForgeUrlError::UnsupportedPath)
    );
    assert_eq!(
        parse_pull_request_url("https://github.com/acme/goat/issues/10"),
        Err(ForgeUrlError::UnsupportedPath)
    );
}

#[test]
fn links_that_name_no_pull_request_are_refused_with_their_reason() {
    for (raw, error) in [
        ("  ", ForgeUrlError::Empty),
        ("not-a-url", ForgeUrlError::Malformed),
        ("acme/goat#42", ForgeUrlError::Malformed),
        (
            "ftp://github.com/acme/goat/pull/42",
            ForgeUrlError::UnsupportedScheme,
        ),
        ("https://github.com", ForgeUrlError::UnsupportedPath),
        (
            "https://github.com/acme/pull/42",
            ForgeUrlError::UnsupportedPath,
        ),
        (
            "https://github.com/acme/goat/pull",
            ForgeUrlError::UnsupportedPath,
        ),
        (
            "https://github.com/acme/goat/pull/0",
            ForgeUrlError::InvalidNumber,
        ),
        (
            "https://github.com/acme/goat/pull/4294967296",
            ForgeUrlError::InvalidNumber,
        ),
        (
            "https://github.com/acme/goat/pull/new",
            ForgeUrlError::InvalidNumber,
        ),
    ] {
        assert_eq!(parse_pull_request_url(raw), Err(error), "{raw}");
    }
}

fn labels(query: &str) -> Vec<Vec<String>> {
    parse_pull_request_query(query).filters.labels
}

fn excluded(query: &str) -> Vec<String> {
    parse_pull_request_query(query).filters.excluded_labels
}

fn text_only(text: &str) -> ParsedPrQuery {
    ParsedPrQuery {
        text: text.into(),
        ..Default::default()
    }
}

#[test]
fn query_reads_scalar_qualifiers_and_keeps_unknown_values_as_text() {
    let parsed = parse_pull_request_query(
        "author:octocat DRAFT:false review:changes_requested status:failure",
    );
    assert_eq!(parsed.text, "");
    assert_eq!(
        parsed.filters,
        PrListFilters {
            author: Some("octocat".into()),
            draft: Some(PrDraftFilter::Hide),
            review: Some(PrReviewFilter::ChangesRequested),
            checks: Some(PrChecksFilter::Failing),
            ..Default::default()
        }
    );
    for (query, draft) in [
        ("-draft:true", PrDraftFilter::Hide),
        ("-draft:false", PrDraftFilter::Only),
    ] {
        assert_eq!(parse_pull_request_query(query).filters.draft, Some(draft));
    }
    for literal in [
        "review:constructor checks:__proto__ Status:toString",
        "-review:approved -checks:passing -author:bob",
        "https://github.com/goat-si/goat/pull/1",
        "\"size:XXL\"",
    ] {
        assert_eq!(parse_pull_request_query(literal), text_only(literal));
    }
    let parsed = parse_pull_request_query("milestone:v2 draft:maybe status: parser");
    assert_eq!(parsed.filters.labels, [["milestone:v2"]]);
    assert_eq!(parsed.text, "draft:maybe status: parser");
}

#[test]
fn query_reads_labels_quotes_lists_and_namespaces() {
    let parsed = parse_pull_request_query("label:\"needs design\" -label:wip Fix the parser");
    assert_eq!(parsed.text, "Fix the parser");
    assert_eq!(parsed.filters.labels, [["needs design"]]);
    assert_eq!(parsed.filters.excluded_labels, ["wip"]);

    assert_eq!(
        labels("label:\"needs design\",\"wip\""),
        [["needs design", "wip"]]
    );
    assert_eq!(
        labels("label:\"needs,triage\",wip"),
        [["needs,triage", "wip"]]
    );
    assert_eq!(labels("label:a,,b"), [["a", "b"]]);
    assert_eq!(labels("label:bug label:a,b"), [vec!["bug"], vec!["a", "b"]]);
    assert_eq!(labels("size:S,XS"), [["size:S", "size:XS"]]);
    assert_eq!(labels("size:S,size:XS"), [["size:S", "size:XS"]]);
    assert_eq!(
        labels("security:cve:critical,area:web,low"),
        [["security:cve:critical", "area:web", "security:low"]]
    );
    assert_eq!(labels("size:,area:web"), [["area:web"]]);
    assert_eq!(labels("priority-1:high"), [["priority-1:high"]]);
    assert_eq!(excluded("-size:S,XS"), ["size:S", "size:XS"]);
    assert_eq!(excluded("-size:,area:web"), ["area:web"]);
}

#[test]
fn query_ignores_the_forges_own_scope_qualifiers() {
    assert_eq!(
        parse_pull_request_query(
            "is:pr state:open archived:false repo:org/repo org:org user:alice sort:updated-desc \
             -repo:org/fork -state:closed type:pr fix"
        ),
        text_only("fix")
    );
    let parsed = parse_pull_request_query("type:bug -type:pr label:type:pr");
    assert_eq!(parsed.filters.labels, [["type:bug"], ["type:pr"]]);
    assert_eq!(parsed.filters.excluded_labels, ["type:pr"]);
}

#[test]
fn query_names_one_author_and_resolves_the_viewer() {
    let author = |query: &str| parse_pull_request_query(query).filters.author;
    assert_eq!(author("author:alice author:bob"), None);
    assert_eq!(author("author:alice author:bob author:alice"), None);
    assert_eq!(author("author:me author:@ME"), Some("me".into()));
    assert_eq!(resolve_pull_request_author(" @Me ", Some("jun")), "jun");
    assert_eq!(resolve_pull_request_author("me", None), "me");
    assert_eq!(resolve_pull_request_author("me", Some(" ")), "me");
    assert_eq!(resolve_pull_request_author("bob", Some("jun")), "bob");
}

#[test]
fn query_is_cut_to_the_contract_bounds_without_splitting_characters() {
    let many = (0..14).map(|index| format!("l{index}")).collect::<Vec<_>>();
    let long = "x".repeat(240);
    let parsed = parse_pull_request_query(&format!(
        "label:{} label:{long} author:{long}",
        many.join(",")
    ));
    assert_eq!(parsed.filters.labels[0].len(), 10);
    assert_eq!(parsed.filters.labels[1], ["x".repeat(200)]);
    assert_eq!(parsed.filters.author, Some("x".repeat(200)));
    assert_eq!(
        parse_pull_request_query(&"fix ".repeat(80)).text,
        "fix ".repeat(50).trim()
    );
    // 199 units, then an emoji of two: it does not fit whole, so it goes.
    let parsed = parse_pull_request_query(&format!("{}🐐", "가".repeat(199)));
    assert_eq!(parsed.text, "가".repeat(199));
}

#[test]
fn menu_choices_replace_the_typed_qualifier_and_nothing_else() {
    let draft = |draft| PrListFilters {
        draft: Some(draft),
        ..Default::default()
    };
    let checks = |checks| PrListFilters {
        checks: Some(checks),
        ..Default::default()
    };
    let none = PrListFilters::default();
    let change = apply_pull_request_filter_change(
        "draft:false fix label:\"needs design\"",
        &none,
        &draft(PrDraftFilter::Only),
    );
    assert_eq!(change.query, "fix label:\"needs design\"");
    assert_eq!(change.filters, draft(PrDraftFilter::Only));

    let change = apply_pull_request_filter_change(
        "draft:true \"draft:false\" fix",
        &draft(PrDraftFilter::Only),
        &none,
    );
    assert_eq!(change.query, "\"draft:false\" fix");
    assert_eq!(change.filters, none);

    // The stored draft survives a choice the typed one already shows.
    let next = PrListFilters {
        draft: Some(PrDraftFilter::Hide),
        checks: Some(PrChecksFilter::Passing),
        ..Default::default()
    };
    let change =
        apply_pull_request_filter_change("draft:false fix", &draft(PrDraftFilter::Only), &next);
    assert_eq!(change.query, "draft:false fix");
    assert_eq!(change.filters.draft, Some(PrDraftFilter::Only));
    assert_eq!(change.filters.checks, Some(PrChecksFilter::Passing));

    let failing = checks(PrChecksFilter::Failing);
    let change = apply_pull_request_filter_change("checks:passing \"size:XL", &none, &failing);
    assert_eq!(change.query, "\"size:XL");
    let approved = apply_pull_request_filter_change("fix  review:approved   wip", &none, &{
        PrListFilters {
            review: Some(PrReviewFilter::NoReviews),
            ..Default::default()
        }
    });
    assert_eq!(approved.query, "fix  wip");

    let typed = parse_pull_request_query("status:success review:none label:bug fix").filters;
    let shown = pull_request_menu_filters(&typed, &failing);
    assert_eq!(
        shown,
        PrListFilters {
            review: Some(PrReviewFilter::NoReviews),
            ..checks(PrChecksFilter::Passing)
        }
    );
}

#[test]
fn search_text_splits_repository_and_organization_scopes() {
    let parsed = parse_pull_request_search_text(
        "  fix login repo:acme/web org:tools Repo:ACME/WEB owner:octo ",
    );
    assert_eq!(parsed.query.as_deref(), Some("fix login"));
    assert_eq!(parsed.repositories, ["acme/web"]);
    assert_eq!(parsed.organizations, ["tools", "octo"]);
    let malformed = "repo:acme org:-bad \"quoted\" repo:a/b/c";
    let parsed = parse_pull_request_search_text(malformed);
    assert_eq!(parsed.query.as_deref(), Some(malformed));
    assert!(parsed.repositories.is_empty() && parsed.organizations.is_empty());
    assert_eq!(
        parse_pull_request_search_text("   "),
        ParsedPrSearchText::default()
    );
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| (*name).to_owned()).collect()
}

/// An open pull request whose provider and viewer allow everything.
fn open_pr() -> PrActionContext {
    let actions = [
        "merge",
        "ready",
        "draft",
        "close",
        "reopen",
        "revert",
        "delete-branch",
        "update-branch",
        "enable-auto-merge",
        "disable-auto-merge",
        "approve-workflows",
    ];
    PrActionContext {
        state: PullRequestState::Open,
        is_draft: false,
        mergeability: Some(PullRequestMergeability::Mergeable),
        merge_capabilities: Some(MergeCapabilities {
            merge: true,
            squash: true,
            rebase: false,
            fast_forward: None,
        }),
        provider_actions: names(&actions),
        viewer_actions: names(&actions),
        provider_merge_methods: names(&["merge", "squash", "rebase", "fast-forward", "octopus"]),
        provider_update_methods: names(&["merge", "rebase"]),
        viewer_update_methods: names(&["rebase"]),
        can_delete_branch: true,
        auto_merge_enabled: Some(false),
        workflow_approvals_required: 0,
    }
}

#[test]
fn gates_offer_the_actions_the_state_allows() {
    use PullRequestAction as Action;
    let gates = pull_request_action_gates(&open_pr(), true);
    assert_eq!(
        gates.available_actions,
        [
            Action::Merge,
            Action::Draft,
            Action::Close,
            Action::UpdateBranch,
            Action::EnableAutoMerge
        ]
    );
    assert_eq!(
        gates.merge_methods,
        [
            PullRequestMergeMethod::Merge,
            PullRequestMergeMethod::Squash
        ]
    );
    assert_eq!(gates.update_methods, [PullRequestUpdateMethod::Rebase]);
    assert_eq!(gates.merge_block, None);
    assert!(gates.can_merge_now);

    let of = |change: fn(&mut PrActionContext)| {
        let mut context = open_pr();
        change(&mut context);
        pull_request_action_gates(&context, true)
    };
    let merged = of(|pr| pr.state = PullRequestState::Merged);
    assert_eq!(
        merged.available_actions,
        [Action::Revert, Action::DeleteBranch]
    );
    let closed = of(|pr| pr.state = PullRequestState::Closed);
    assert_eq!(
        closed.available_actions,
        [Action::Reopen, Action::DeleteBranch]
    );
    let draft = of(|pr| pr.is_draft = true);
    assert_eq!(
        draft.available_actions,
        [Action::Ready, Action::Close, Action::UpdateBranch]
    );
    let queued = of(|pr| pr.auto_merge_enabled = Some(true));
    assert!(queued.available_actions.contains(&Action::DisableAutoMerge));
    assert!(!queued.can_merge_now && queued.merge_block.is_none());
    let unknown = of(|pr| pr.state = PullRequestState::Unknown("locked".into()));
    assert!(unknown.available_actions.is_empty());
    let approvals = of(|pr| pr.workflow_approvals_required = 2);
    assert!(
        approvals
            .available_actions
            .contains(&Action::ApproveWorkflows)
    );
    assert!(
        pull_request_action_gates(&open_pr(), false)
            .available_actions
            .is_empty()
    );
}

#[test]
fn merge_block_names_the_first_reason() {
    let block = |can_write: bool, change: fn(&mut PrActionContext)| {
        let mut context = open_pr();
        change(&mut context);
        pull_request_merge_block(&context, can_write)
    };
    for (can_write, change, expected) in [
        (
            false,
            (|pr| pr.state = PullRequestState::Merged) as fn(&mut PrActionContext),
            PrMergeBlock::Merged,
        ),
        (
            true,
            |pr| pr.state = PullRequestState::Closed,
            PrMergeBlock::Closed,
        ),
        (
            true,
            |pr| pr.state = PullRequestState::Unknown("locked".into()),
            PrMergeBlock::UnknownState,
        ),
        (false, |_| {}, PrMergeBlock::ReadOnlyConnection),
        (
            true,
            |pr| pr.provider_actions.clear(),
            PrMergeBlock::UnsupportedByProvider,
        ),
        (
            true,
            |pr| pr.viewer_actions.clear(),
            PrMergeBlock::NotPermitted,
        ),
        (true, |pr| pr.is_draft = true, PrMergeBlock::Draft),
        (
            true,
            |pr| pr.mergeability = Some(PullRequestMergeability::Conflicting),
            PrMergeBlock::Conflicting,
        ),
        (
            true,
            |pr| pr.merge_capabilities = None,
            PrMergeBlock::NoMergeMethod,
        ),
    ] {
        assert_eq!(block(can_write, change), Some(expected));
    }
    assert_eq!(block(true, |_| {}), None);
}

#[test]
fn merge_method_prefers_the_persons_choice_then_squash_then_the_first() {
    use PullRequestMergeMethod::{Merge, Rebase, Squash};
    let mut context = open_pr();
    assert_eq!(resolve_merge_method(&context, &[Merge]), Some(Merge));
    assert_eq!(
        resolve_merge_method(&context, &[Rebase, Merge]),
        Some(Merge)
    );
    assert_eq!(resolve_merge_method(&context, &[Rebase]), Some(Squash));
    context.provider_merge_methods = names(&["merge"]);
    assert_eq!(resolve_merge_method(&context, &[]), Some(Merge));
    context.merge_capabilities = None;
    assert_eq!(resolve_merge_method(&context, &[Merge]), None);
}

fn summary_json() -> serde_json::Value {
    json!({
        "host": "github.com", "repository": "acme/goat", "number": 7,
        "url": "https://github.com/acme/goat/pull/7", "state": "open", "title": "PR 7",
        "headBranch": "feat/7", "baseBranch": "main", "isDraft": false,
        "updatedAt": null, "syncedAt": "2026-12-22T00:00:00Z", "mergeability": "mergeable",
    })
}

#[test]
fn pull_request_context_reads_the_contract_detail_and_permissions() {
    let detail: PullRequestDetail = serde_json::from_value(json!({
        "summary": summary_json(),
        "mergeCapabilities": { "merge": false, "squash": true, "rebase": false },
    }))
    .unwrap();
    let review = json!({ "inlineComment": true, "reply": true, "resolve": true, "verdicts": [] });
    let permissions: PullRequestPermissionsResult = serde_json::from_value(json!({
        "capabilities": {
            "diff": true, "comment": true, "actions": ["merge", "delete-branch"],
            "mergeMethods": ["merge", "squash"], "deleteBranch": true, "search": true,
            "review": review,
            "reviewers": { "request": true, "listCandidates": true },
            "edit": { "changeRequest": true, "comment": true },
        },
        "viewerPermissions": {
            "actions": ["merge"], "comment": true, "resolve": true, "verdicts": [],
            "requestReviewers": true,
        },
        "autoMergeEnabled": false,
        "workflowApprovalsRequired": 1,
    }))
    .unwrap();
    let context = PrActionContext::new(&detail, &permissions);
    assert!(context.can_delete_branch);
    assert_eq!(context.workflow_approvals_required, 1);
    let gates = pull_request_action_gates(&context, true);
    assert_eq!(gates.available_actions, [PullRequestAction::Merge]);
    assert_eq!(gates.merge_methods, [PullRequestMergeMethod::Squash]);
    assert!(gates.can_merge_now);
}

/// A clean, pushed feature branch without a pull request.
fn branch() -> GitActionContext {
    GitActionContext {
        provider_kind: Some("github".into()),
        has_branch: true,
        is_default_branch: false,
        has_changes: false,
        has_upstream: true,
        has_origin_remote: true,
        ahead_count: 0,
        behind_count: 0,
        ahead_of_default_count: 0,
        has_open_pull_request: false,
        is_busy: false,
    }
}

#[test]
fn git_quick_action_follows_the_checkout() {
    use GitQuickAction::{Blocked, OpenPullRequest, Pull, Run};
    type Case = (fn(&mut GitActionContext), GitQuickAction);
    let cases: [Case; 19] = [
        (|git| git.is_busy = true, Blocked(GitActionBlock::Busy)),
        (
            |git| git.has_branch = false,
            Blocked(GitActionBlock::DetachedHead),
        ),
        (
            |git| git.has_changes = true,
            Run(GitStackedAction::CommitPushPr),
        ),
        (
            |git| (git.has_changes, git.is_default_branch) = (true, true),
            Run(GitStackedAction::CommitPush),
        ),
        (
            |git| (git.has_changes, git.has_open_pull_request) = (true, true),
            Run(GitStackedAction::CommitPush),
        ),
        (
            |git| (git.has_changes, git.behind_count) = (true, 1),
            Run(GitStackedAction::Commit),
        ),
        (
            |git| {
                git.has_changes = true;
                (git.has_upstream, git.has_origin_remote) = (false, false);
            },
            Run(GitStackedAction::Commit),
        ),
        (
            |git| (git.has_upstream, git.has_origin_remote) = (false, false),
            Blocked(GitActionBlock::MissingOrigin),
        ),
        (
            |git| {
                (git.has_upstream, git.has_origin_remote) = (false, false);
                git.has_open_pull_request = true;
            },
            OpenPullRequest,
        ),
        (
            |git| git.has_upstream = false,
            Blocked(GitActionBlock::NoLocalCommits),
        ),
        (
            |git| (git.has_upstream, git.ahead_count) = (false, 1),
            Run(GitStackedAction::CreatePr),
        ),
        (
            |git| (git.ahead_count, git.behind_count) = (1, 1),
            Blocked(GitActionBlock::Diverged),
        ),
        (|git| git.behind_count = 1, Pull),
        (|git| git.ahead_count = 1, Run(GitStackedAction::CreatePr)),
        (
            |git| (git.ahead_count, git.has_open_pull_request) = (1, true),
            Run(GitStackedAction::Push),
        ),
        (
            |git| {
                git.ahead_count = 1;
                git.provider_kind = Some("unknown".into());
            },
            Run(GitStackedAction::Push),
        ),
        (|git| git.has_open_pull_request = true, OpenPullRequest),
        (
            |git| git.ahead_of_default_count = 2,
            Run(GitStackedAction::CreatePr),
        ),
        (|_| {}, Blocked(GitActionBlock::UpToDate)),
    ];
    for (index, (change, expected)) in cases.into_iter().enumerate() {
        let mut context = branch();
        change(&mut context);
        assert_eq!(
            git_action_gates(&context).quick_action,
            expected,
            "case {index}"
        );
    }
}

#[test]
fn git_menu_blocks_name_their_reason() {
    let gates = |change: fn(&mut GitActionContext)| {
        let mut context = branch();
        change(&mut context);
        let gates = git_action_gates(&context);
        (
            gates.commit_block,
            gates.push_block,
            gates.pull_request_block,
        )
    };
    use GitActionBlock as Block;
    let clean = Some(Block::CleanWorktree);
    assert_eq!(
        gates(|git| git.is_busy = true),
        (Some(Block::Busy), Some(Block::Busy), Some(Block::Busy))
    );
    assert_eq!(
        gates(|git| (git.ahead_count, git.ahead_of_default_count) = (1, 1)),
        (clean, None, None)
    );
    assert_eq!(
        gates(|git| git.has_branch = false),
        (clean, Some(Block::DetachedHead), Some(Block::DetachedHead))
    );
    assert_eq!(
        gates(|git| (git.has_changes, git.ahead_of_default_count) = (true, 1)),
        (None, Some(Block::UncommittedChanges), None)
    );
    assert_eq!(
        gates(|git| (git.behind_count, git.ahead_of_default_count) = (1, 1)),
        (
            clean,
            Some(Block::BehindUpstream),
            Some(Block::BehindUpstream)
        )
    );
    assert_eq!(
        gates(|git| (git.has_upstream, git.has_origin_remote) = (false, false)),
        (
            clean,
            Some(Block::MissingOrigin),
            Some(Block::MissingOrigin)
        )
    );
    assert_eq!(
        gates(|git| {
            git.ahead_of_default_count = 1;
            git.provider_kind = Some("unknown".into());
        }),
        (
            clean,
            Some(Block::NoLocalCommits),
            Some(Block::UnsupportedProvider)
        )
    );
    // An open pull request can always be opened.
    assert_eq!(gates(|git| git.has_open_pull_request = true).2, None);
}

#[test]
fn git_context_reads_the_contract_status_and_default_branch_needs_confirmation() {
    let status: GitStatusResult = serde_json::from_value(json!({
        "isRepo": true, "hasPrimaryRemote": true, "isDefaultRef": false, "refName": "feat/7",
        "sourceControlProvider": { "kind": "github", "name": "GitHub", "baseUrl": "https://github.com" },
        "hasUpstream": true, "aheadCount": 1, "behindCount": 0, "aheadOfDefaultCount": 3,
        "hasWorkingTreeChanges": false,
        "workingTree": { "files": [], "insertions": 0, "deletions": 0 },
        "pr": summary_json(),
    }))
    .unwrap();
    assert_eq!(
        GitActionContext::new(&status, false),
        GitActionContext {
            ahead_count: 1,
            ahead_of_default_count: 3,
            has_open_pull_request: true,
            ..branch()
        }
    );
    assert!(requires_default_branch_confirmation(
        GitStackedAction::Push,
        true
    ));
    assert!(!requires_default_branch_confirmation(
        GitStackedAction::Push,
        false
    ));
    assert!(!requires_default_branch_confirmation(
        GitStackedAction::Commit,
        true
    ));
}

fn rollup(statuses: &[PullRequestCheckStatus]) -> PullRequestChecksRollup {
    let checks: Vec<_> = statuses
        .iter()
        .map(|status| PullRequestCheck {
            name: "ci".into(),
            status: status.clone(),
            description: None,
            url: None,
            required: None,
            placeholder: None,
        })
        .collect();
    rollup_pull_request_checks(&checks)
}

#[test]
fn contract_checks_roll_up_like_the_host() {
    use PullRequestCheckStatus::{
        ActionRequired, Cancelled, Failure, Neutral, Pending, Skipped, Success, Unknown,
    };
    use PullRequestChecksState as State;
    for (statuses, state) in [
        (vec![], None),
        (vec![Success, Skipped, Neutral], Some(State::Passing)),
        (vec![Success, Pending], Some(State::Pending)),
        (vec![Success, ActionRequired], Some(State::Pending)),
        (vec![Pending, Failure], Some(State::Failing)),
        (vec![Success, Cancelled], Some(State::Failing)),
        (vec![Skipped, Neutral], None),
        (vec![Success, Unknown("paused".into())], None),
    ] {
        assert_eq!(rollup(&statuses).state, state, "{statuses:?}");
    }
    let counts = rollup(&[
        Success,
        Success,
        Failure,
        Cancelled,
        Pending,
        ActionRequired,
        Skipped,
    ]);
    assert_eq!((counts.total, counts.passed, counts.failed), (7, 2, 1));
    assert_eq!((counts.cancelled, counts.pending), (1, 1));
    assert_eq!((counts.action_required, counts.skipped), (1, 1));
}
