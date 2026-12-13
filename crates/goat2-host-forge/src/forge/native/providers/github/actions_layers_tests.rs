use crate::forge::ForgeError;
use crate::forge::native::{
    providers::github::{backend::GitHubBackend, testkit},
    replay::{Exchange, ReplayServer},
};
use crate::secrets::SecretValue;
use serde_json::{Value, json};

const CHILD: &str = "1111111111111111111111111111111111111111";
const PARENT: &str = "2222222222222222222222222222222222222222";
const MERGE: &str = "3333333333333333333333333333333333333333";
const BLOB: &str = "f2ba8f84ab5c1bce84a7b441cb1959cfc7093b7f";
const BEFORE: &str = "4444444444444444444444444444444444444444";
const AFTER: &str = "5555555555555555555555555555555555555555";

fn state(action: &str) -> Value {
    let layer = |number, branch, sha, base, tree| {
        json!({
            "number":number,"state":"OPEN","isDraft":false,"headRefName":branch,
            "headRefOid":sha,"headRepository":{"id":"repo"},"baseRefName":base,
            "headRef":{"id":branch,"prefix":"refs/heads/","name":branch,"target":{"oid":sha,"tree":{"oid":tree}}},
            "body":"","labels":{"totalCount":0,"nodes":[]},
            "isMergeQueueEnabled":false,"autoMergeRequest":null,"viewerCanUpdate":true,
        })
    };
    let mut repo = json!({
        "id":"repo","nameWithOwner":"acme/repo","viewerPermission":"WRITE","defaultBranchRef":{"name":"main"},
        "child":layer(42,"top",CHILD,if action=="retarget" {"old"} else {"base"},AFTER),
        "parent":layer(41,"base",PARENT,"main",BEFORE),
        "fromChild":{"totalCount":1},"fromParent":{"totalCount":1},"dependents":{"totalCount":0},
        "squashMergeAllowed":true
    });
    let child = &mut repo["child"];
    child["baseRefOid"] = json!(PARENT);
    child["viewerCanUpdateBranch"] = json!(true);
    child["mergeStateStatus"] = json!("CLEAN");
    child["potentialMergeCommit"] =
        json!({"oid":MERGE,"parents":{"totalCount":2,"nodes":[{"oid":PARENT},{"oid":CHILD}]}});
    repo["parent"]["headRef"]["compare"] = json!({"aheadBy":2,"behindBy":if action=="restack" {1} else {0},"baseTarget":{"oid":PARENT},"headTarget":{"oid":CHILD}});
    repo
}
fn read(repo: Value) -> Exchange {
    Exchange::new("POST", "/graphql", 200).json(json!({"data":{"repository":repo}}))
}
async fn run(action: &str, exchanges: Vec<Exchange>) -> (Result<Value, ForgeError>, Vec<Value>) {
    let server = ReplayServer::start(exchanges, testkit::TOKEN).await;
    let cx = testkit::backend(server.origin(), None)
        .test_context(
            &testkit::identity("github.com", "octocat"),
            &SecretValue::new(testkit::TOKEN),
            "github.com",
        )
        .unwrap()
        .with_fence(testkit::fence().0);
    let args = json!({"host":"github.com","repository":"acme/repo","number":42,"action":action,
        "headSha":CHILD,"headRefName":"top","expectedBaseRefName":if action=="retarget" {"old"} else {"base"},
        "parentNumber":41,"parentHeadSha":PARENT,"parentRefName":"base"});
    let result = GitHubBackend::call(cx, "pr.stack_action", args).await;
    server.finish().unwrap();
    let bodies = server
        .received()
        .iter()
        .filter(|r| !r.body.is_empty())
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect();
    (result, bodies)
}

#[tokio::test]
async fn stack_actions_restack_only_the_checked_child_ref() {
    let (result, bodies) = run(
        "restack",
        vec![
            read(state("restack")),
            Exchange::new("POST", "/graphql", 200)
                .json(json!({"data":{"updateRefs":{"clientMutationId":"restack"}}})),
        ],
    )
    .await;
    assert_eq!(result, Ok(json!({})));
    assert_eq!(bodies.len(), 2);
    assert_eq!(
        bodies[1]["variables"]["input"],
        json!({"repositoryId":"repo","clientMutationId":"restack","refUpdates":[{"name":"refs/heads/top","beforeOid":CHILD,"afterOid":MERGE,"force":false}]})
    );
}
#[tokio::test]
async fn stack_actions_retarget_only_child_and_verify_result() {
    for sha in [CHILD, MERGE] {
        let (result,bodies)=run("retarget",vec![read(state("retarget")),Exchange::new("PATCH","/repos/acme/repo/pulls/42",200).expect_json(json!({"base":"base"})).json(json!({"number":42,"head":{"sha":sha,"ref":"top"},"base":{"ref":"base","sha":PARENT}}))]).await;
        assert_eq!(
            result,
            if sha == CHILD {
                Ok(json!({}))
            } else {
                Err(ForgeError::Transport)
            }
        );
        assert_eq!(bodies.len(), 2);
    }
}
#[tokio::test]
async fn stack_actions_reject_unsafe_provider_state_before_mutation() {
    for (action, path, bad) in [
        ("fold", "/defaultBranchRef/name", json!("base")),
        ("fold", "/dependents/totalCount", json!(1)),
        ("fold", "/parent/headRef/compare/behindBy", json!(1)),
        ("fold", "/child/mergeStateStatus", json!("BLOCKED")),
        (
            "restack",
            "/child/potentialMergeCommit/parents/nodes/0/oid",
            json!(CHILD),
        ),
        ("restack", "/child/baseRefName", json!("main")),
        ("retarget", "/parent/baseRefName", json!("top")),
        ("retarget", "/dependents/totalCount", json!(1)),
        ("retarget", "/parent/state", json!("CLOSED")),
        ("fold", "/parent/headRepository/id", json!("fork")),
        ("fold", "/fromParent/totalCount", json!(2)),
        ("fold", "/child/headRefOid", json!(MERGE)),
        ("fold", "/parent/headRefOid", json!(MERGE)),
        ("fold", "/parent/body", json!("HOLD")),
        ("fold", "/child/labels/totalCount", json!(1)),
        (
            "fold",
            "/child/labels",
            json!({"totalCount":1,"nodes":[{"name":"do not merge"}]}),
        ),
        ("fold", "/child/isDraft", json!(true)),
        ("fold", "/viewerPermission", json!("READ")),
    ] {
        let mut repo = state(action);
        *repo.pointer_mut(path).unwrap() = bad;
        let (result, _) = run(action, vec![read(repo)]).await;
        assert_eq!(result, Err(ForgeError::WritePrecondition), "{path}");
    }
}

fn tree(oid: &str, entries: Value) -> Exchange {
    Exchange::new(
        "GET",
        &format!("/repos/acme/repo/git/trees/{oid}?recursive=1"),
        200,
    )
    .json(json!({"sha":oid,"truncated":false,"tree":entries}))
}

#[tokio::test]
async fn stack_actions_fold_pins_the_parent_and_squashes_the_leaf_tree() {
    let repo = state("fold");
    let file = |path: &str| json!({"path":path,"type":"blob","mode":"100644","sha":BLOB,"size":3});
    let (result,bodies)=run("fold",vec![
        read(repo.clone()),tree(BEFORE,json!([file("old")])),tree(AFTER,json!([file("new")])),
        Exchange::new("GET",&format!("/repos/acme/repo/git/blobs/{BLOB}"),200)
            .json(json!({"sha":BLOB,"size":3,"encoding":"base64","content":"YWJj\n"})),
        read(repo),
        Exchange::new("POST","/graphql",200).json(json!({"data":{"createCommitOnBranch":{
            "commit":{"oid":MERGE,"tree":{"oid":AFTER},"parents":{"totalCount":1,"nodes":[{"oid":PARENT}]}},
            "ref":{"id":"base","target":{"oid":MERGE}}
        }}}))
    ]).await;
    assert_eq!(result, Ok(json!({})));
    assert_eq!(bodies.len(), 3);
    let input = &bodies[2]["variables"]["input"];
    assert_eq!(input["branch"], json!({"id":"base"}));
    assert_eq!(input["expectedHeadOid"], PARENT);
    assert_eq!(
        input["fileChanges"],
        json!({"additions":[{"path":"new","contents":"YWJj"}],"deletions":[{"path":"old"}]})
    );
}

#[tokio::test]
async fn stack_actions_fold_aborts_if_parent_moves_while_preparing() {
    let mut stale = state("fold");
    stale["parent"]["headRefOid"] = json!(MERGE);
    let (result, _) = run(
        "fold",
        vec![
            read(state("fold")),
            tree(
                BEFORE,
                json!([{"path":"removed","type":"blob","mode":"100644","sha":BLOB,"size":3}]),
            ),
            tree(AFTER, json!([])),
            read(stale),
        ],
    )
    .await;
    assert_eq!(result, Err(ForgeError::WritePrecondition));
}

#[tokio::test]
async fn stack_actions_fold_refuses_incomplete_or_unrepresentable_changes() {
    let truncated = Exchange::new(
        "GET",
        &format!("/repos/acme/repo/git/trees/{BEFORE}?recursive=1"),
        200,
    )
    .json(json!({"sha":BEFORE,"truncated":true,"tree":[]}));
    let file = |mode: &str, size: u64| json!([{"path":"file","mode":mode,"type":"blob","sha":BLOB,"size":size}]);
    for extra in [
        vec![truncated],
        vec![tree(BEFORE, json!([])), tree(AFTER, file("100755", 3))],
        vec![
            tree(BEFORE, json!([])),
            tree(AFTER, file("100644", 512 * 1024 + 1)),
        ],
        vec![
            tree(BEFORE, json!([])),
            tree(AFTER, file("100644", 3)),
            Exchange::new("GET", &format!("/repos/acme/repo/git/blobs/{BLOB}"), 200)
                .json(json!({"sha":BLOB,"size":3,"encoding":"base64","content":"YmFk"})),
        ],
    ] {
        let mut exchanges = vec![read(state("fold"))];
        exchanges.extend(extra);
        let (result, _) = run("fold", exchanges).await;
        assert_eq!(result, Err(ForgeError::WritePrecondition));
    }
}

#[tokio::test]
async fn stack_actions_never_retry_an_uncertain_mutation() {
    let (result, bodies) = run(
        "restack",
        vec![
            read(state("restack")),
            Exchange::new("POST", "/graphql", 502).json(json!({})),
        ],
    )
    .await;
    assert_eq!(result, Err(ForgeError::Transport));
    assert_eq!(bodies.len(), 2);
}
