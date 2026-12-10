//! Revision-fenced GitCafe diff paging.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{http, json::GitCafeDiffFiles, mapping, read};
use crate::forge::native::{
    ForgeMethod,
    providers::v1_bridge::{Call, ClientPool, ContentsInput, DiffInput, V1Result},
};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Cursor {
    version: u64,
    head_oid: String,
    base_oid: String,
    after: String,
}

fn commit_oid(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `countLines` / `readLineStats`, GitCafePullRequestProvider.ts:635-703.
pub(super) async fn line_stats(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    version: u64,
) -> V1Result<Value> {
    let path = read::pull_path(call, number)?;
    let mut files = Vec::new();
    let mut after: Option<String> = None;
    let mut revision: Option<(u64, String, String)> = None;
    for _ in 0..20 {
        let query = {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            query
                .append_pair("expectedVersion", &version.to_string())
                .append_pair("limit", "500");
            if let Some(cursor) = &after {
                query.append_pair("after", cursor);
            }
            query.finish()
        };
        let response = http::request(
            pool,
            call,
            ForgeMethod::Get,
            &format!("{path}/changes?{query}"),
            None,
        )
        .await?;
        let batch = response["items"].as_array().ok_or_else(read::failed)?;
        serde_json::from_value::<GitCafeDiffFiles>(json!(batch)).map_err(|_| read::failed())?;
        let got_version = response["version"].as_u64().ok_or_else(read::failed)?;
        let head = response["headOid"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(read::failed)?;
        let base = response["comparisonBaseOid"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(read::failed)?;
        if revision.is_none() {
            revision = Some((got_version, head.to_owned(), base.to_owned()));
        }
        let next = match response.get("next") {
            Some(Value::Null) => None,
            Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
            _ => return Err(read::failed()),
        };
        let empty = batch.is_empty();
        files.extend(batch.iter().cloned());
        if next.is_none() || next == after || empty {
            break;
        }
        after = next;
    }
    let count = files.len();
    if files.iter().any(|f| f.get("additions").is_some()) {
        return Ok(
            json!({"changedFiles":count,"additions":files.iter().map(|f|f["additions"].as_f64().unwrap_or(0.0)).sum::<f64>(),"deletions":files.iter().map(|f|f["deletions"].as_f64().unwrap_or(0.0)).sum::<f64>()}),
        );
    }
    if count > 256 {
        return Ok(json!({"changedFiles":count}));
    }
    let Some((revision_version, head, base)) = revision else {
        return Ok(json!({"changedFiles":0,"additions":0,"deletions":0}));
    };
    let paths: Vec<Value> = files
        .iter()
        .filter(|f| f["binary"] != true && f["tooLarge"] != true)
        .map(|f| f["path"].clone())
        .collect();
    let mut details = Vec::new();
    for chunk in paths.chunks(64) {
        let result = http::request(
            pool,
            call,
            ForgeMethod::Post,
            &format!("{path}/diff-files"),
            Some(json!({"paths":chunk,"expectedVersion":revision_version})),
        )
        .await;
        let value = match result {
            Ok(v) => v,
            Err(crate::forge::native::providers::v1_bridge::V1Error::Provider(f))
                if !matches!(
                    f.reason,
                    crate::forge::native::providers::v1_bridge::FailureReason::Unauthenticated
                        | crate::forge::native::providers::v1_bridge::FailureReason::RateLimited
                ) =>
            {
                return Ok(json!({"changedFiles":count}));
            }
            Err(e) => return Err(e),
        };
        let matching = value["version"].as_u64() == Some(revision_version)
            && value["headOid"].as_str() == Some(head.as_str())
            && value["comparisonBaseOid"].as_str() == Some(base.as_str());
        let Some(batch) = value["items"].as_array().filter(|_| matching) else {
            return Ok(json!({"changedFiles":count}));
        };
        if serde_json::from_value::<GitCafeDiffFiles>(json!(batch)).is_err() {
            return Ok(json!({"changedFiles":count}));
        }
        details.extend(batch.iter().cloned());
    }
    Ok(
        json!({"changedFiles":count,"additions":details.iter().map(|f|f["additions"].as_f64().unwrap_or(0.0)).sum::<f64>(),"deletions":details.iter().map(|f|f["deletions"].as_f64().unwrap_or(0.0)).sum::<f64>()}),
    )
}

/// `readDiffSource`, GitCafePullRequestProvider.ts:297-338.
async fn source(
    pool: &ClientPool,
    call: &Call,
    repository: &str,
    revision: &str,
    file: &str,
) -> V1Result<String> {
    let base =
        super::admission::repository_path(&call.host, repository).ok_or_else(read::failed)?;
    let query = {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        query.append_pair("oid", revision).append_pair("path", file);
        query.finish()
    };
    let blob = http::request(
        pool,
        call,
        ForgeMethod::Get,
        &format!("{base}/blob?{query}"),
        None,
    )
    .await?;
    let size = blob["size"].as_u64().ok_or_else(read::failed)?;
    let binary = blob["binary"].as_bool().ok_or_else(read::failed)?;
    let contents = blob["content"].as_str().ok_or_else(read::failed)?;
    if !commit_oid(blob["commit"].as_str().ok_or_else(read::failed)?)
        || blob["commit"] != revision
        || blob["path"] != file
        || size > 1024 * 1024
        || contents.len() > 1024 * 1024
        || binary
        || contents.contains('\0')
    {
        return Err(read::failed());
    }
    Ok(contents.to_owned())
}

/// `getDiffFileContents`, GitCafePullRequestProvider.ts:1040-1086.
pub(super) async fn contents(
    pool: &ClientPool,
    call: &Call,
    input: &ContentsInput,
) -> V1Result<Value> {
    if input.commit.is_some() {
        return Err(read::failed());
    }
    let pull = read::pull(pool, call, input.number).await?;
    let head = pull["headOid"]
        .as_str()
        .filter(|s| commit_oid(s))
        .ok_or_else(read::failed)?;
    let version = pull["version"].as_u64().ok_or_else(read::failed)?;
    let path = format!(
        "{}/changes?expectedVersion={version}&limit=1",
        read::pull_path(call, input.number)?
    );
    let snapshot = http::request(pool, call, ForgeMethod::Get, &path, None).await?;
    let base = snapshot["comparisonBaseOid"]
        .as_str()
        .filter(|s| commit_oid(s))
        .ok_or_else(read::failed)?;
    if snapshot["version"].as_u64() != Some(version) || snapshot["headOid"].as_str() != Some(head) {
        return Err(read::failed());
    }
    let source_repo = if pull["sourceRepo"].is_null() {
        call.repository.clone()
    } else {
        format!(
            "{}/{}",
            pull["sourceRepo"]["owner"]
                .as_str()
                .ok_or_else(read::failed)?,
            pull["sourceRepo"]["name"]
                .as_str()
                .ok_or_else(read::failed)?
        )
    };
    let old = if input.change_type == "new" {
        String::new()
    } else {
        source(pool, call, &call.repository, base, &input.old_path).await?
    };
    let new = if input.change_type == "deleted" {
        String::new()
    } else {
        source(pool, call, &source_repo, head, &input.new_path).await?
    };
    Ok(json!({"oldContents":old,"newContents":new}))
}

struct Page {
    files: Vec<Value>,
    version: u64,
    head: String,
    base: String,
    next: Option<String>,
}

/// `readDiffPage`, GitCafePullRequestProvider.ts:528-564.
async fn page(pool: &ClientPool, call: &Call, input: &DiffInput, limit: usize) -> V1Result<Page> {
    if input.commit.is_some() {
        return Err(read::failed());
    }
    let cursor: Option<Cursor> = input
        .cursor
        .as_deref()
        .map(|s| serde_json::from_str(s).map_err(|_| read::failed()))
        .transpose()?;
    if cursor.as_ref().is_some_and(|c| {
        c.head_oid.trim().is_empty() || c.base_oid.trim().is_empty() || c.after.trim().is_empty()
    }) {
        return Err(read::failed());
    }
    let pull = if cursor.is_none() {
        Some(read::pull(pool, call, input.number).await?)
    } else {
        None
    };
    let version = match &cursor {
        Some(c) => c.version,
        None => pull
            .as_ref()
            .and_then(|p| p["version"].as_u64())
            .ok_or_else(read::failed)?,
    };
    let query = {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        query
            .append_pair("expectedVersion", &version.to_string())
            .append_pair("limit", &limit.to_string());
        if let Some(c) = &cursor {
            query.append_pair("after", &c.after);
        }
        query.finish()
    };
    let path = format!("{}/changes?{}", read::pull_path(call, input.number)?, query);
    let value = http::request(pool, call, ForgeMethod::Get, &path, None).await?;
    let files = value
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(read::failed)?
        .clone();
    serde_json::from_value::<GitCafeDiffFiles>(json!(files)).map_err(|_| read::failed())?;
    let got_version = value
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(read::failed)?;
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(read::failed)
    };
    let head = text("headOid")?;
    let base = text("comparisonBaseOid")?;
    let next = match value.get("next") {
        Some(Value::Null) => None,
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
        _ => return Err(read::failed()),
    };
    if got_version != version
        || cursor.as_ref().is_some_and(|c| {
            c.head_oid != head || c.base_oid != base || next.as_ref() == Some(&c.after)
        })
        || pull
            .as_ref()
            .and_then(|p| p["headOid"].as_str())
            .is_some_and(|s| s != head)
    {
        return Err(read::failed());
    }
    Ok(Page {
        files,
        version,
        head,
        base,
        next,
    })
}

fn next(page: &Page) -> V1Result<Value> {
    match &page.next {
        None => Ok(Value::Null),
        Some(after) => Ok(json!(
            serde_json::to_string(&Cursor {
                version: page.version,
                head_oid: page.head.clone(),
                base_oid: page.base.clone(),
                after: after.clone()
            })
            .map_err(|_| read::failed())?
        )),
    }
}

/// `getDiffFilePaths`, GitCafePullRequestProvider.ts:1030-1039.
pub(super) async fn paths(pool: &ClientPool, call: &Call, input: &DiffInput) -> V1Result<Value> {
    let page = page(pool, call, input, 500).await?;
    let files = page.files.iter().map(|f| json!({"oldPath":f.get("oldPath").filter(|x| !x.is_null()).unwrap_or(&f["path"]),"newPath":f["path"]})).collect::<Vec<_>>();
    Ok(json!({"files":files,"nextCursor":next(&page)?}))
}

/// `getDiff` and `readDiffFiles`, GitCafePullRequestProvider.ts:568-593,1022-1029.
pub(super) async fn diff(pool: &ClientPool, call: &Call, input: &DiffInput) -> V1Result<Value> {
    let mut page = page(pool, call, input, 64).await?;
    let paths = page
        .files
        .iter()
        .filter(|f| f["binary"] != true && f["tooLarge"] != true)
        .map(|f| f["path"].clone())
        .collect::<Vec<_>>();
    if !paths.is_empty() {
        let value = http::request(
            pool,
            call,
            ForgeMethod::Post,
            &format!("{}/diff-files", read::pull_path(call, input.number)?),
            Some(json!({"paths":paths,"expectedVersion":page.version})),
        )
        .await?;
        if value["version"].as_u64() != Some(page.version)
            || value["headOid"].as_str() != Some(page.head.as_str())
            || value["comparisonBaseOid"].as_str() != Some(page.base.as_str())
        {
            return Err(read::failed());
        }
        let details = value["items"].as_array().ok_or_else(read::failed)?;
        serde_json::from_value::<GitCafeDiffFiles>(json!(details)).map_err(|_| read::failed())?;
        for file in &mut page.files {
            if let Some(found) = details.iter().find(|d| d["path"] == file["path"]) {
                *file = found.clone();
            }
        }
    }
    let mut out = mapping::to_diff(&json!({"items":page.files})).map_err(|_| read::failed())?;
    out["nextCursor"] = next(&page)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::native::{
        ForgeHttpConfig,
        providers::v1_bridge::Clock,
        replay::{Exchange, ReplayServer},
    };
    use crate::secrets::SecretValue;

    #[tokio::test]
    async fn paths_pin_revision_and_reject_changed_head() {
        let server = ReplayServer::start(vec![
            Exchange::new("GET", "/api/repos/a/b/pulls/3/changes?expectedVersion=2&limit=500&after=first", 200).json(json!({"version":2,"headOid":"h","comparisonBaseOid":"b","items":[{"path":"new","oldPath":"old"}],"next":null})),
            Exchange::new("GET", "/api/repos/a/b/pulls/3/changes?expectedVersion=2&limit=500&after=first", 200).json(json!({"version":2,"headOid":"changed","comparisonBaseOid":"b","items":[],"next":null})),
        ], "test-token").await;
        let pool = ClientPool::new(ForgeHttpConfig {
            read_retries: 0,
            system_proxy: false,
            ..ForgeHttpConfig::default()
        })
        .with_transport(server.origin());
        let call = Call {
            cwd: String::new(),
            host: "git.cafe".into(),
            repository: "a/b".into(),
            origin: "https://git.cafe".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        let input = DiffInput {
            number: 3,
            cursor: Some(
                json!({"version":2,"headOid":"h","baseOid":"b","after":"first"}).to_string(),
            ),
            ..DiffInput::default()
        };
        assert_eq!(
            paths(&pool, &call, &input).await.unwrap(),
            json!({"files":[{"oldPath":"old","newPath":"new"}],"nextCursor":null})
        );
        assert!(paths(&pool, &call, &input).await.is_err());
        server.finish().unwrap();
    }

    #[tokio::test]
    async fn contents_use_immutable_base_and_source_repository() {
        let head = "1111111111111111111111111111111111111111";
        let base = "2222222222222222222222222222222222222222";
        let pull = json!({"id":"p","number":3,"title":"Title","state":"open","draft":false,"sourceBranch":"branch","targetBranch":"main","headOid":head,"author":{"kind":"local","actorId":"a","handle":"author","displayName":null,"avatarUrl":null},"createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-01T00:00:00Z","version":1,"description":null,"closedAt":null,"mergedAt":null,"sourceRepo":{"owner":"fork","name":"repo"},"capabilities":{"comment":true,"review":true,"merge":true,"edit":true,"moderate":false}});
        let server=ReplayServer::start(vec![
            Exchange::new("GET","/api/repos/a/b/pulls/3",200).json(pull),
            Exchange::new("GET","/api/repos/a/b/pulls/3/changes?expectedVersion=1&limit=1",200).json(json!({"version":1,"headOid":head,"comparisonBaseOid":base})),
            Exchange::new("GET",&format!("/api/repos/a/b/blob?oid={base}&path=old+file"),200).json(json!({"commit":base,"path":"old file","size":3,"binary":false,"content":"old"})),
            Exchange::new("GET",&format!("/api/repos/fork/repo/blob?oid={head}&path=new+file"),200).json(json!({"commit":head,"path":"new file","size":3,"binary":false,"content":"new"})),
        ],"test-token").await;
        let pool = ClientPool::new(ForgeHttpConfig {
            read_retries: 0,
            system_proxy: false,
            ..ForgeHttpConfig::default()
        })
        .with_transport(server.origin());
        let call = Call {
            cwd: String::new(),
            host: "git.cafe".into(),
            repository: "a/b".into(),
            origin: "https://git.cafe".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        let input = ContentsInput {
            number: 3,
            commit: None,
            change_type: "change".into(),
            old_path: "old file".into(),
            new_path: "new file".into(),
        };
        assert_eq!(
            contents(&pool, &call, &input).await.unwrap(),
            json!({"oldContents":"old","newContents":"new"})
        );
        server.finish().unwrap();
    }
}
