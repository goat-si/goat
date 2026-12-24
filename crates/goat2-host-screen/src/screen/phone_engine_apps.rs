//! `phone.listApps`, and the app a display name given to `phone.openApp` stands for.

use goat2_phone::app_catalog::{AppKind, AppLookup, InstalledApp};
use serde_json::{Value, json};

use super::super::{PHONE_RESULT_WRAPPER_BYTES, PhoneAppCandidate};
use super::*;

/// Time kept back from the cell's deadline so the reply still reaches the cell.
const REPLY_MARGIN: std::time::Duration = std::time::Duration::from_millis(500);
/// Room for the fields around the `apps` list.
const LIST_FIELDS_BYTES: usize = 64;
const MAX_QUERY_CHARS: usize = 256;

/// The app `phone.openApp` will launch.
pub(super) struct OpenTarget {
    pub(super) bundle_id: String,
    /// How a display name led to it: `{ query, name, matchedBy }`.
    pub(super) resolved_from: Option<Value>,
}

/// How many dot-separated parts `raw` has when it is shaped like a bundle or package ID, else 0.
fn id_segments(raw: &str) -> usize {
    let part_ok = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    };
    if raw.contains('.') && raw.split('.').all(part_ok) {
        raw.split('.').count()
    } else {
        0
    }
}

fn candidates(apps: Vec<InstalledApp>) -> Vec<PhoneAppCandidate> {
    apps.into_iter()
        .map(|app| PhoneAppCandidate {
            bundle_id: app.bundle_id,
            name: app.name,
        })
        .collect()
}

fn optional_text(args: &Value, key: &str) -> Result<Option<String>, PhoneError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.trim().is_empty() && s.chars().count() <= MAX_QUERY_CHARS => {
            Ok(Some(s.trim().to_owned()))
        }
        Some(_) => Err(invalid_arg(
            "phone.listApps query and filter must be nonempty strings of at most 256 characters.",
        )),
    }
}

/// A read of the app list never sends input, so no failure of it is an unknown outcome.
fn lookup_error(err: &AdapterError) -> PhoneError {
    match err {
        AdapterError::Unimplemented(_) | AdapterError::Transport(_) => {
            refusal("app_list_unavailable")
        }
        other => map_adapter_error(other, Effect::NotSent),
    }
}

impl Goat2PhoneEngine {
    async fn within_cell<T>(
        ctx: &PhoneCallCtx,
        work: impl std::future::Future<Output = Result<T, AdapterError>>,
    ) -> Result<T, PhoneError> {
        let until = ctx
            .deadline
            .checked_sub(REPLY_MARGIN)
            .unwrap_or(ctx.deadline);
        tokio::time::timeout_at(until, work)
            .await
            .map_err(|_| refusal("deadline_exceeded"))?
            .map_err(|err| lookup_error(&err))
    }

    pub(super) async fn handle_list_apps(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_explicit_privacy_curtain(&binding.device_id)?;
        let query = optional_text(args, "query")?;
        let filter = optional_text(args, "filter")?;
        let keep: fn(&InstalledApp) -> bool = match filter.as_deref() {
            None => |app| !app.hidden,
            Some("all") => |_| true,
            Some("user") => |app| !app.hidden && app.kind != Some(AppKind::System),
            Some("system") => |app| !app.hidden && app.kind == Some(AppKind::System),
            Some(_) => {
                return Err(invalid_arg(
                    "phone.listApps filter must be \"user\", \"system\" or \"all\".",
                ));
            }
        };
        let catalog =
            Self::within_cell(ctx, self.adapter.installed_apps(&binding.device_id)).await?;
        let found = match &query {
            Some(query) => catalog.search(query),
            None => catalog.apps,
        };
        let rows: Vec<Value> = found
            .iter()
            .filter(|app| keep(app))
            .map(|app| self.app_row(app))
            .collect();
        let total = rows.len();
        let mut left = (ctx.limits.return_bytes as usize)
            .saturating_sub(PHONE_RESULT_WRAPPER_BYTES + LIST_FIELDS_BYTES);
        let apps: Vec<Value> = rows
            .into_iter()
            .take_while(|row| {
                let size = row.to_string().len() + 1;
                let fits = size <= left;
                left = left.saturating_sub(size);
                fits
            })
            .collect();
        let truncated = apps.len() < total || !catalog.complete;
        Ok(PhoneReply {
            value: json!({ "apps": apps, "total": total, "truncated": truncated }),
            effect: Effect::NotSent,
            image: None,
        })
    }

    fn app_row(&self, app: &InstalledApp) -> Value {
        let mut row = json!({ "bundleId": app.bundle_id, "name": app.name });
        if let Some(version) = &app.version {
            row["version"] = json!(version);
        }
        if let Some(kind) = app.kind {
            row["kind"] = json!(match kind {
                AppKind::User => "user",
                AppKind::System => "system",
            });
        }
        if self.adapter.is_protected_app(&app.bundle_id) {
            row["protected"] = json!(true);
        }
        row
    }

    /// Refuses before the phone is asked anything for an input that could not be sent now.
    async fn require_clear_for_lookup(
        &self,
        ctx: &PhoneCallCtx,
        device_id: &str,
    ) -> Result<(), PhoneError> {
        if self.is_emergency_stopped() || self.is_device_stopped(device_id) {
            return Err(refusal("emergency_stopped"));
        }
        self.check_privacy_curtain(device_id)?;
        self.require_mutation(&ctx.thread, device_id).await?;
        if self.adapter.is_tainted(device_id).await.unwrap_or(true) {
            return Err(refusal("tainted_session"));
        }
        Ok(())
    }

    /// The app `query` stands for. An ID of three or more parts is taken as it is; one of two parts
    /// may also be a name like "Travel.com", so the list decides when the phone has one.
    pub(super) async fn resolve_open_target(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        query: &str,
    ) -> Result<OpenTarget, PhoneError> {
        let as_id = || OpenTarget {
            bundle_id: query.to_owned(),
            resolved_from: None,
        };
        let segments = id_segments(query);
        if segments >= 3 {
            return Ok(as_id());
        }
        self.require_clear_for_lookup(ctx, &binding.device_id)
            .await?;
        let looked_up =
            Self::within_cell(ctx, self.adapter.lookup_app(&binding.device_id, query)).await;
        match looked_up {
            Ok(AppLookup::Match { app, matched_by }) => Ok(OpenTarget {
                resolved_from: Some(
                    json!({ "query": query, "name": app.name, "matchedBy": matched_by }),
                ),
                bundle_id: app.bundle_id,
            }),
            Ok(AppLookup::Ambiguous(apps)) => {
                Err(refusal("ambiguous_app").with_app_candidates(candidates(apps)))
            }
            Ok(AppLookup::NotFound(_)) | Err(_) if segments == 2 => Ok(as_id()),
            Ok(AppLookup::NotFound(apps)) => {
                Err(refusal("app_not_found").with_app_candidates(candidates(apps)))
            }
            Err(err) => Err(err),
        }
    }
}

#[cfg(all(test, unix))]
#[path = "phone_fast_path_tests.rs"]
mod tests;
