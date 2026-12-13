//! Explicit, single-edge GitHub operations. The ordinary PR merge endpoint
//! guards only the head, so a concurrent base edit could redirect a fold.
use super::super::{
    api, capabilities, review_writes,
    transport::{Ctx, Graphql, Rest},
};
use crate::forge::ForgeError;
use goat2_contracts::{PullRequestMcpAction as Action, PullRequestStackAction};
use serde_json::{Value, json};
use std::num::NonZeroU32;

#[path = "actions_layers_fold.rs"]
mod fold;

const REFUSED: ForgeError = ForgeError::WritePrecondition;

const STATE: &str = r#"query StackEdge($owner:String!, $name:String!, $child:Int!, $parent:Int!,
    $childBranch:String!, $parentBranch:String!, $headRef:String!) {
  goatRateLimit:rateLimit { cost }
  repository(owner:$owner,name:$name) {
    id nameWithOwner viewerPermission defaultBranchRef { name } squashMergeAllowed
    child:pullRequest(number:$child) {
      ...Layer baseRefOid mergeStateStatus viewerCanUpdateBranch
      potentialMergeCommit { oid parents(first:2) { totalCount nodes { oid } } }
    }
    parent:pullRequest(number:$parent) {
      ...Layer
      headRef { compare(headRef:$headRef) { aheadBy behindBy baseTarget { oid } headTarget { oid } } }
    }
    fromChild:pullRequests(states:[OPEN],headRefName:$childBranch,first:1) { totalCount }
    fromParent:pullRequests(states:[OPEN],headRefName:$parentBranch,first:1) { totalCount }
    dependents:pullRequests(states:[OPEN],baseRefName:$childBranch,first:1) { totalCount }
  }
}
fragment Layer on PullRequest {
  number state isDraft headRefName headRefOid baseRefName headRepository { id }
  headRef { id prefix name target { oid ... on Commit { tree { oid } } } }
  viewerCanUpdate isMergeQueueEnabled autoMergeRequest { mergeMethod }
  body labels(first:100) { totalCount nodes { name } }
}"#;

const RESTACK: &str = r#"mutation Restack($input:UpdateRefsInput!) {
    updateRefs(input:$input) { clientMutationId }
}"#;

struct Edge<'a> {
    repository: &'a str,
    child: NonZeroU32,
    stack: PullRequestStackAction,
}

fn oid(value: &Value) -> Result<&str, ForgeError> {
    value
        .as_str()
        .filter(|s| {
            matches!(s.len(), 40 | 64)
                && s.bytes().all(|b| b.is_ascii_hexdigit())
                && !s.bytes().all(|b| b == b'0')
        })
        .ok_or(REFUSED)
}

impl Edge<'_> {
    async fn read(&self, cx: &Ctx) -> Result<Value, ForgeError> {
        let s = &self.stack;
        let (owner, name) = api::split_repository(self.repository).ok_or(REFUSED)?;
        let data = cx
            .graphql(Graphql::new(
                "runPullRequestAction",
                STATE,
                "StackEdge",
                json!({
                    "owner":owner,"name":name,"child":self.child,"parent":s.parent_number,
                    "childBranch":s.head_ref_name,"parentBranch":s.parent_ref_name,
                    "headRef":format!("refs/pull/{}/head",self.child)
                }),
            ))
            .await
            .map_err(|_| REFUSED)?;
        let repo = &data["repository"];
        let default = repo["defaultBranchRef"]["name"]
            .as_str()
            .filter(|name| !name.is_empty())
            .ok_or(REFUSED)?;
        if !repo["nameWithOwner"]
            .as_str()
            .is_some_and(|n| n.eq_ignore_ascii_case(self.repository))
            || !matches!(
                repo["viewerPermission"].as_str(),
                Some("WRITE" | "MAINTAIN" | "ADMIN")
            )
            || repo["id"].as_str().is_none_or(str::is_empty)
            || repo["fromChild"]["totalCount"] != 1
            || repo["fromParent"]["totalCount"] != 1
            || (s.action != Action::Restack && repo["dependents"]["totalCount"] != 0)
        {
            return Err(REFUSED);
        }
        let child = &repo["child"];
        let parent = &repo["parent"];
        for (pr, number, branch, sha) in [
            (child, self.child, &s.head_ref_name, &s.head_sha),
            (
                parent,
                s.parent_number,
                &s.parent_ref_name,
                &s.parent_head_sha,
            ),
        ] {
            if s.action == Action::Fold {
                let labels = pr["labels"]["nodes"].as_array().ok_or(REFUSED)?;
                if pr["labels"]["totalCount"] != labels.len()
                    || labels.iter().any(|v| !v["name"].is_string())
                    || capabilities::merge_hold(labels, pr["body"].as_str().ok_or(REFUSED)?)
                        .is_some()
                {
                    return Err(REFUSED);
                }
            }
            let head = &pr["headRef"];
            if pr["number"] != number.get()
                || pr["state"] != "OPEN"
                || pr["isDraft"] != false
                || pr["headRepository"]["id"] != repo["id"]
                || pr["headRefName"] != branch.as_str()
                || pr["headRefOid"] != sha.as_str()
                || head["target"]["oid"] != sha.as_str()
                || head["name"] != branch.as_str()
                || head["prefix"] != "refs/heads/"
                || head["id"].as_str().is_none_or(str::is_empty)
                || branch == default
                || pr["isMergeQueueEnabled"] != false
                || pr.get("autoMergeRequest") != Some(&Value::Null)
                || pr["viewerCanUpdate"] != true
            {
                return Err(REFUSED);
            }
        }
        if parent["baseRefName"].as_str().is_none_or(str::is_empty)
            || parent["baseRefName"] == s.head_ref_name
            || parent["baseRefName"] == s.parent_ref_name
            || child["baseRefName"] != s.expected_base_ref_name
            || child["headRef"]["id"] == parent["headRef"]["id"]
        {
            return Err(REFUSED);
        }
        if s.action != Action::Retarget {
            let compare = &parent["headRef"]["compare"];
            if child["baseRefOid"] != s.parent_head_sha
                || compare["baseTarget"]["oid"] != s.parent_head_sha
                || compare["headTarget"]["oid"] != s.head_sha
                || compare["aheadBy"].as_u64().unwrap_or_default() == 0
            {
                return Err(REFUSED);
            }
            if s.action == Action::Fold {
                if repo["squashMergeAllowed"] != true
                    || child["mergeStateStatus"] != "CLEAN"
                    || compare["behindBy"] != 0
                {
                    return Err(REFUSED);
                }
            } else if child["viewerCanUpdateBranch"] != true
                || compare["behindBy"].as_u64().unwrap_or_default() == 0
            {
                return Err(REFUSED);
            }
        }
        Ok(repo.clone())
    }

    async fn restack(&self, cx: &Ctx, repo: &Value) -> Result<(), ForgeError> {
        let s = &self.stack;
        // GitHub's test merge must have precisely the two admitted parents.
        // A fast-forward to it retains both histories even if the PR is retargeted.
        let merge = &repo["child"]["potentialMergeCommit"];
        let after = oid(&merge["oid"])?;
        if merge["parents"]["totalCount"] != 2
            || merge["parents"]["nodes"] != json!([{"oid":s.parent_head_sha},{"oid":s.head_sha}])
        {
            return Err(REFUSED);
        }
        let input = json!({"repositoryId":repo["id"],"clientMutationId":"restack","refUpdates":[{
            "name":format!("refs/heads/{}",s.head_ref_name),"beforeOid":s.head_sha,"afterOid":after,"force":false
        }]});
        let reply = cx
            .graphql(Graphql::new(
                "runPullRequestAction",
                RESTACK,
                "Restack",
                json!({"input":input}),
            ))
            .await
            .map_err(|_| ForgeError::Transport)?;
        if reply["updateRefs"]["clientMutationId"] != "restack" {
            return Err(ForgeError::Transport);
        }
        Ok(())
    }

    async fn retarget(&self, cx: &Ctx) -> Result<(), ForgeError> {
        let s = &self.stack;
        // GitHub offers no compare-and-swap for PR metadata. The endpoint names
        // only this child and sets only the approved new base. Verify both tips
        // in the receipt, treating a race after dispatch as an unknown outcome.
        let pr = review_writes::change_base(
            cx,
            self.repository,
            u64::from(self.child.get()),
            &s.parent_ref_name,
        )
        .await?;
        if pr["head"]["ref"] != s.head_ref_name
            || pr["head"]["sha"] != s.head_sha
            || pr["base"]["sha"] != s.parent_head_sha
        {
            return Err(ForgeError::Transport);
        }
        Ok(())
    }
}

pub(crate) async fn run(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    if cx.host != "github.com" || params["host"] != cx.host {
        return Err(REFUSED);
    }
    let repository = params["repository"].as_str().ok_or(REFUSED)?;
    let child = serde_json::from_value(params["number"].clone()).map_err(|_| REFUSED)?;
    let mut args = params.as_object().ok_or(REFUSED)?.clone();
    for key in ["host", "repository", "number", "cwd"] {
        args.remove(key);
    }
    let stack = serde_json::from_value::<PullRequestStackAction>(Value::Object(args))
        .map_err(|_| REFUSED)?;
    if !stack.valid_for(child) {
        return Err(REFUSED);
    }
    let edge = Edge {
        repository,
        child,
        stack,
    };
    let repo = edge.read(cx).await?;
    match edge.stack.action {
        Action::Restack => edge.restack(cx, &repo).await?,
        Action::Fold => fold::run(cx, &edge, &repo).await?,
        Action::Retarget => edge.retarget(cx).await?,
        _ => return Err(REFUSED),
    }
    Ok(json!({}))
}
