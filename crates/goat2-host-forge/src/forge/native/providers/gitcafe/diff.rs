//! Revision-fenced GitCafe diff paging.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{http, json::GitCafeDiffFiles, mapping, read};
use crate::forge::native::{
    ForgeMethod,
    providers::v1_bridge::{Call, ClientPool, DiffInput, V1Result},
};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Cursor {
    version: u64,
    head_oid: String,
    base_oid: String,
    after: String,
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
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query
        .append_pair("expectedVersion", &version.to_string())
        .append_pair("limit", &limit.to_string());
    if let Some(c) = &cursor {
        query.append_pair("after", &c.after);
    }
    let path = format!(
        "{}/changes?{}",
        read::pull_path(call, input.number)?,
        query.finish()
    );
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
}
