//! Materialize a bounded squash from immutable Git trees. This requires an
//! up-to-date leaf. Never approximate a tree from a truncated PR files list.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::collections::BTreeMap;

const FOLD: &str = r#"mutation Fold($input:CreateCommitOnBranchInput!) {
    createCommitOnBranch(input:$input) {
        commit { oid tree { oid } parents(first:1) { totalCount nodes { oid } } }
        ref { id target { oid } }
    }
}"#;
const MAX_CHANGES: usize = 32;
const MAX_BYTES: u64 = 512 * 1024;

#[derive(PartialEq, Eq)]
struct Entry {
    mode: String,
    sha: String,
    size: Option<u64>,
}
type Tree = BTreeMap<String, Entry>;

async fn get(cx: &Ctx, path: String) -> Result<Value, ForgeError> {
    cx.rest(Rest::get("runPullRequestAction", path))
        .await
        .map_err(|_| REFUSED)?
        .json()
        .ok_or(REFUSED)
}

async fn tree(cx: &Ctx, route: &str, sha: &str) -> Result<Tree, ForgeError> {
    let value = get(cx, format!("{route}/git/trees/{sha}?recursive=1")).await?;
    if value["sha"] != sha || value["truncated"] != false {
        return Err(REFUSED);
    }
    let mut entries = Tree::new();
    for item in value["tree"].as_array().ok_or(REFUSED)? {
        let path = item["path"].as_str().ok_or(REFUSED)?;
        if path
            .split('/')
            .any(|part| matches!(part, "" | "." | "..") || part.eq_ignore_ascii_case(".git"))
            || path.contains('\\')
            || path.chars().any(char::is_control)
        {
            return Err(REFUSED);
        }
        let mode = item["mode"].as_str().ok_or(REFUSED)?;
        match (item["type"].as_str(), mode) {
            (Some("tree"), "040000") => continue,
            (Some("blob"), "100644" | "100755" | "120000") | (Some("commit"), "160000") => {}
            _ => return Err(REFUSED),
        }
        let entry = Entry {
            mode: mode.into(),
            sha: oid(&item["sha"])?.into(),
            size: item["size"].as_u64(),
        };
        if entries.insert(path.to_owned(), entry).is_some() {
            return Err(REFUSED);
        }
    }
    Ok(entries)
}

async fn contents(cx: &Ctx, route: &str, file: &Entry) -> Result<String, ForgeError> {
    let value = get(cx, format!("{route}/git/blobs/{}", file.sha)).await?;
    if value["encoding"] != "base64"
        || value["sha"] != file.sha
        || value["size"].as_u64() != file.size
    {
        return Err(REFUSED);
    }
    let encoded = value["content"]
        .as_str()
        .ok_or(REFUSED)?
        .replace(['\r', '\n'], "");
    let bytes = STANDARD.decode(&encoded).map_err(|_| REFUSED)?;
    if Some(bytes.len() as u64) != file.size {
        return Err(REFUSED);
    }
    let algorithm = if file.sha.len() == 40 {
        &ring::digest::SHA1_FOR_LEGACY_USE_ONLY
    } else {
        &ring::digest::SHA256
    };
    let mut digest = ring::digest::Context::new(algorithm);
    digest.update(format!("blob {}\0", bytes.len()).as_bytes());
    digest.update(&bytes);
    if !digest
        .finish()
        .as_ref()
        .iter()
        .zip(file.sha.as_bytes().chunks_exact(2))
        .all(|(b, pair)| {
            std::str::from_utf8(pair)
                .ok()
                .and_then(|v| u8::from_str_radix(v, 16).ok())
                == Some(*b)
        })
    {
        return Err(REFUSED);
    }
    Ok(encoded)
}

async fn changes(cx: &Ctx, route: &str, before: &str, after: &str) -> Result<Value, ForgeError> {
    let old = tree(cx, route, before).await?;
    let new = tree(cx, route, after).await?;
    let mut deletions = Vec::new();
    let mut additions = Vec::new();
    let mut remaining = MAX_BYTES;
    for (path, file) in &old {
        if new.get(path) == Some(file) {
            continue;
        }
        if file.mode != "100644" {
            return Err(REFUSED);
        }
        if !new.contains_key(path) {
            if deletions.len() == MAX_CHANGES {
                return Err(REFUSED);
            }
            deletions.push(json!({"path":path}));
        }
    }
    for (path, file) in &new {
        if old.get(path) == Some(file) {
            continue;
        }
        if file.mode != "100644" || deletions.len() + additions.len() >= MAX_CHANGES {
            return Err(REFUSED);
        }
        remaining = remaining
            .checked_sub(file.size.ok_or(REFUSED)?)
            .ok_or(REFUSED)?;
        let encoded = contents(cx, route, file).await?;
        additions.push(json!({"path":path,"contents":encoded}));
    }
    if additions.is_empty() && deletions.is_empty() {
        return Err(REFUSED);
    }
    Ok(json!({"additions":additions,"deletions":deletions}))
}

pub(super) async fn run(cx: &Ctx, edge: &Edge<'_>, repo: &Value) -> Result<(), ForgeError> {
    let route = api::repo_route(edge.repository).ok_or(REFUSED)?;
    let parent = &repo["parent"]["headRef"];
    let before = oid(&parent["target"]["tree"]["oid"])?;
    let after = oid(&repo["child"]["headRef"]["target"]["tree"]["oid"])?;
    let files = changes(cx, &route, before, after).await?;
    let input = json!({
        "branch":{"id":parent["id"]},"expectedHeadOid":edge.stack.parent_head_sha,
        "message":{"headline":format!("Fold #{} into #{}",edge.child,edge.stack.parent_number),
                   "body":format!("Source commit {}",edge.stack.head_sha)},
        "fileChanges":files
    });
    // Revalidate both layers after the potentially slow blob reads. The only
    // mutation uses the immutable parent ref ID with an atomic OID condition.
    if edge.read(cx).await? != *repo {
        return Err(REFUSED);
    }
    let reply = cx
        .graphql(Graphql::new(
            "runPullRequestAction",
            FOLD,
            "Fold",
            json!({"input":input}),
        ))
        .await
        .map_err(|_| ForgeError::Transport)?;
    let result = &reply["createCommitOnBranch"];
    let commit = &result["commit"];
    if oid(&commit["oid"]).is_err()
        || result["ref"]["id"] != parent["id"]
        || result["ref"]["target"]["oid"] != commit["oid"]
        || commit["tree"]["oid"] != after
        || commit["parents"]["totalCount"] != 1
        || commit["parents"]["nodes"] != json!([{"oid":edge.stack.parent_head_sha}])
    {
        return Err(ForgeError::Transport);
    }
    Ok(())
}
