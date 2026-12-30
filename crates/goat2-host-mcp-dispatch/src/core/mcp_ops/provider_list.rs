//! The [McpHost::provider_list] effect: the providers and accounts of this machine, of another one, or of every
//! machine bound to this one.

use futures_util::StreamExt as _;
use goat2_contracts::{HostSettings, MachineRef, ServerProviderEntry};

use super::*;
use crate::providers::mcp_list::{
    McpProviderListInput, build_mcp_provider_list, mask_emails, mask_emails_in,
};

/// How many machines are asked at once.
const MACHINES_AT_ONCE: usize = 8;
/// How long one machine may take.
const MACHINE_DEADLINE: Duration = Duration::from_secs(10);

/// Caller context for projecting `provider.list`: either an active thread card or an outside client.
struct ListCaller<'a> {
    caller: &'a Caller,
    card: Option<&'a ThreadCard>,
    outside_mode: Option<&'a goat2_contracts::RuntimeMode>,
}

/// What one machine told about its providers.
struct Reading {
    providers: Vec<ServerProviderEntry>,
    /// None when they could not be read, so which account is the default is not known.
    settings: Option<HostSettings>,
}

impl McpSurface {
    pub(super) async fn mcp_provider_list(
        &self,
        caller: &Caller,
        args: crate::api::ProviderListArgs,
    ) -> SurfaceResult {
        let search = match args.search.as_deref() {
            Some(value) if value.trim().is_empty() || value.trim().encode_utf16().count() > 200 => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "search must contain 1 to 200 characters",
                );
            }
            Some(value) => value.trim().to_lowercase(),
            None => String::new(),
        };
        let all_hosts = args.all_hosts == Some(true);
        if all_hosts && args.host.is_some() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "allHosts cannot be combined with host",
            );
        }
        let remote_target =
            match crate::control::remote_settings::resolve_target(self, args.host.as_deref()) {
                Ok(target) => target,
                Err(res) => return res,
            };
        let outside_client = outside_client_for_caller(caller);
        let outside_mode = outside_client
            .as_ref()
            .and_then(|client| client.runtime_mode_ceiling());
        let card = match outside_client {
            Some(_) => None,
            None => match self.store().card(&caller.thread_id) {
                Some(card) => Some(card),
                None => {
                    return err(
                        ErrorCode::NotFound,
                        "thread_not_found",
                        "calling thread not found",
                    );
                }
            },
        };
        let list_caller = ListCaller {
            caller,
            card: card.as_ref(),
            outside_mode: outside_mode.as_ref(),
        };
        let compact = args.compact == Some(true);
        let answer = if all_hosts {
            self.everywhere(&list_caller, &search, compact).await
        } else {
            self.one_machine(&list_caller, &search, remote_target).await
        };
        match answer {
            SurfaceResult::Ok { value, .. } if compact => {
                let worker = caller.kind == ThreadKind::Worker;
                SurfaceResult::ok(super::provider_list_compact::compact(
                    &value,
                    !search.is_empty(),
                    worker,
                ))
            }
            answer => answer,
        }
    }

    async fn one_machine(
        &self,
        list_caller: &ListCaller<'_>,
        search: &str,
        remote_target: Option<MachineRef>,
    ) -> SurfaceResult {
        let (reading, machine) = match remote_target {
            Some(remote) => match self.read_machine(&remote).await {
                Ok((reading, machine)) => (reading, Some(machine)),
                Err(res) => return res,
            },
            None => match self.read_own().await {
                Ok(reading) => (reading, None),
                Err(res) => return res,
            },
        };
        SurfaceResult::ok(self.project(list_caller, search, &reading, machine.as_ref(), false))
    }

    fn project(
        &self,
        list_caller: &ListCaller<'_>,
        search: &str,
        reading: &Reading,
        machine: Option<&MachineRef>,
        counts_models_only: bool,
    ) -> Value {
        let card = list_caller.card;
        build_mcp_provider_list(
            McpProviderListInput {
                providers: &reading.providers,
                local_providers: self.provider_registry(),
                remote_machine: machine.map(|machine| json!(machine)),
                redaction_values: self.provider_registry().redaction_values(),
                parent_thread_id: card.map(|card| card.id.as_str()),
                inherited: card.map(|card| &card.engine.model_selection),
                runtime_mode: card
                    .map(|card| &card.engine.runtime_mode)
                    .or(list_caller.outside_mode),
                is_plan_mode: card.is_some_and(|card| self.is_thread_in_plan_mode(&card.id)),
                caller_kind: list_caller.caller.kind.clone(),
                search,
                settings: reading.settings.as_ref(),
                counts_models_only,
            },
            crate::worktree::redact::redact_log_text,
        )
    }

    async fn read_own(&self) -> Result<Reading, SurfaceResult> {
        let ready = self.providers_ready(crate::providers::FIRST_LIST_WAIT);
        let Some(providers) = ready.await else {
            return Err(SurfaceResult::err(
                ErrorCode::Unavailable,
                "providers_unavailable",
                "Provider checks are still running; call again in a minute",
                true,
            ));
        };
        Ok(Reading {
            providers,
            settings: Some(self.settings_store().get()),
        })
    }

    async fn read_machine(
        &self,
        machine: &MachineRef,
    ) -> Result<(Reading, MachineRef), SurfaceResult> {
        use crate::control::remote_settings::{fetch_remote_providers, fetch_remote_settings};
        let (providers, actual) = fetch_remote_providers(self, machine).await?;
        let settings = match fetch_remote_settings(self, machine).await {
            Ok((settings, _)) => Some(settings),
            Err(_) => {
                tracing::debug!(machine = %actual.node_id, "account settings of a machine not read");
                None
            }
        };
        let reading = Reading {
            providers,
            settings,
        };
        Ok((reading, actual))
    }

    /// Every bound machine, this one first. A machine that fails is a row that says why. The rows of other
    /// machines count their models, and name them when `name_models`.
    async fn everywhere(
        &self,
        list_caller: &ListCaller<'_>,
        search: &str,
        name_models: bool,
    ) -> SurfaceResult {
        let own = <Host as crate::api::WsHost>::this_machine(self).unwrap_or_else(|| MachineRef {
            node_id: "local".to_owned(),
            name: "This machine".to_owned(),
        });
        let dialer = <Host as crate::api::WsHost>::peer_dialer(self);
        let peers = crate::mcp::remote_dispatch::all_hosts_peers(self)
            .into_iter()
            .map(|peer| {
                let bound = dialer.as_ref().and_then(|d| d.bound_peer_identity(&peer));
                let (node_id, name) = bound.unwrap_or_else(|| (peer.clone(), String::new()));
                let name = if name.trim().is_empty() {
                    node_id.clone()
                } else {
                    name
                };
                MachineRef { node_id, name }
            });
        let mut reads = Vec::new();
        for machine in peers {
            reads.push(Box::pin(async move {
                let read = tokio::time::timeout(MACHINE_DEADLINE, self.read_machine(&machine));
                match read.await {
                    Ok(Ok((reading, actual))) => (actual, Ok(reading)),
                    Ok(Err(res)) => (machine, Err(res)),
                    Err(_) => {
                        let label = crate::control::remote_settings::safe_machine_label(&machine);
                        let late = SurfaceResult::err(
                            ErrorCode::Timeout,
                            "timeout",
                            format!(
                                "{label} did not answer within {} seconds",
                                MACHINE_DEADLINE.as_secs()
                            ),
                            true,
                        );
                        (machine, Err(late))
                    }
                }
            }));
        }
        let peers = futures_util::stream::iter(reads)
            .buffered(MACHINES_AT_ONCE)
            .collect::<Vec<_>>();
        let (mine, peers) = tokio::join!(self.read_own(), peers);

        // What the list says about the calling thread, from this machine's providers.
        let nothing = Reading {
            providers: Vec::new(),
            settings: None,
        };
        let known = mine.as_ref().unwrap_or(&nothing);
        let mut answer = self.project(list_caller, search, known, None, false);
        let listed = answer
            .as_object_mut()
            .and_then(|answer| answer.remove("providers"))
            .unwrap_or_default();
        let mut rows = vec![machine_row(&own, mine.map(|_| listed))];
        rows.extend(peers.into_iter().map(|(machine, reading)| {
            let providers = reading.map(|reading| {
                self.project(list_caller, search, &reading, Some(&machine), !name_models)
                    ["providers"]
                    .take()
            });
            machine_row(&machine, providers)
        }));
        answer["machines"] = Value::Array(rows);
        SurfaceResult::ok(answer)
    }
}

fn machine_row(machine: &MachineRef, providers: Result<Value, SurfaceResult>) -> Value {
    let mut row = json!({ "machine": machine });
    match providers {
        Ok(providers) => {
            row["status"] = json!("ok");
            row["providers"] = providers;
        }
        Err(failed) => {
            row["status"] = json!("error");
            if let SurfaceResult::Error { error } = failed {
                row["reason"] = json!(error.reason);
                row["message"] = json!(mask_emails(&error.message));
            }
        }
    }
    mask_emails_in(&mut row["machine"]);
    row
}
