//! Provider, machine, computer use and usage commands.

use super::*;

pub(super) fn summarize_provider(entry: &ServerProviderEntry) -> Value {
    let mut out = json!({
        "instanceId": entry.instance_id.as_str(),
        "driver": entry.driver,
        "enabled": entry.enabled,
        "displayName": entry.display_name,
        "state": entry.probe.status,
        "authStatus": entry.probe.auth.status,
        "modelCount": entry.probe.models.len(),
    });
    if let Some(code_mode) = entry.code_mode {
        out["codeMode"] = json!(code_mode);
    }
    if let Some(note) = &entry.code_mode_note {
        out["codeModeNote"] = json!(note);
    }
    out
}

pub(super) async fn execute_provider_list(data_dir: &Path) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let res = client.get_providers().await;
    let secrets = client.secrets.clone();
    client.close().await;

    let providers = match res {
        Ok(p) => p,
        Err(err) => return err,
    };

    let summaries: Vec<Value> = providers.iter().map(summarize_provider).collect();
    let mut payload = json!({ "providers": summaries });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}

pub(super) async fn execute_provider_toggle(
    data_dir: &Path,
    instance_id: &str,
    enabled: bool,
) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let providers = match client.get_providers().await {
        Ok(p) => p,
        Err(err) => {
            client.close().await;
            return err;
        }
    };

    let Some(entry) = providers
        .into_iter()
        .find(|p| p.instance_id.as_str() == instance_id)
    else {
        let secrets = client.secrets.clone();
        client.close().await;
        return CliOutcome::error(
            "provider_not_found",
            scrub_text(
                &format!("provider instance not found: {instance_id}"),
                &secrets,
            ),
        );
    };

    let req_id = client.next_id("provider-set");
    let client_request_id = client.next_id("req");
    let frame = ClientFrame::SetProviderInstance {
        req_id: req_id.clone(),
        client_request_id,
        instance_id: entry.instance_id,
        driver: entry.driver,
        acp_agent_id: entry.acp_agent_id,
        enabled,
        display_name: entry.display_name,
        config: ProviderConfigPatch::default(),
        environment: Vec::new(),
        machine: None,
    };

    let res = client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await;
    client.close().await;

    if let Err(err) = res {
        return err;
    }

    CliOutcome::Applied(json!({
        "instanceId": instance_id,
        "enabled": enabled,
    }))
}

pub(super) async fn execute_provider_update(
    data_dir: &Path,
    instance_id: &str,
    enabled: Option<bool>,
    code_mode: Option<goat2_contracts::ProviderCodeMode>,
) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let providers = match client.get_providers().await {
        Ok(p) => p,
        Err(err) => {
            client.close().await;
            return err;
        }
    };

    let Some(entry) = providers
        .into_iter()
        .find(|p| p.instance_id.as_str() == instance_id)
    else {
        let secrets = client.secrets.clone();
        client.close().await;
        return CliOutcome::error(
            "provider_not_found",
            scrub_text(
                &format!("provider instance not found: {instance_id}"),
                &secrets,
            ),
        );
    };

    let next_enabled = enabled.unwrap_or(entry.enabled);
    let mut config = ProviderConfigPatch::default();
    if let Some(mode) = code_mode {
        let val = match mode {
            goat2_contracts::ProviderCodeMode::Auto => "auto",
            goat2_contracts::ProviderCodeMode::Off => "off",
        };
        config.0.insert(
            crate::providers::settings::CODE_MODE.to_owned(),
            Some(val.to_owned()),
        );
    }

    let req_id = client.next_id("provider-update");
    let client_request_id = client.next_id("req");
    let frame = ClientFrame::SetProviderInstance {
        req_id: req_id.clone(),
        client_request_id,
        instance_id: entry.instance_id,
        driver: entry.driver,
        acp_agent_id: entry.acp_agent_id,
        enabled: next_enabled,
        display_name: entry.display_name,
        config,
        environment: Vec::new(),
        machine: None,
    };

    let res = client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await;
    client.close().await;

    if let Err(err) = res {
        return err;
    }

    let effective_code_mode = code_mode
        .or(entry.code_mode)
        .unwrap_or(goat2_contracts::ProviderCodeMode::Auto);
    CliOutcome::Applied(json!({
        "instanceId": instance_id,
        "enabled": next_enabled,
        "codeMode": effective_code_mode,
    }))
}

pub(super) async fn execute_provider_default(
    data_dir: &Path,
    instance_id: &str,
    explicit_model: Option<&str>,
) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let providers = match client.get_providers().await {
        Ok(p) => p,
        Err(err) => {
            client.close().await;
            return err;
        }
    };

    let Some(entry) = providers
        .into_iter()
        .find(|p| p.instance_id.as_str() == instance_id)
    else {
        let secrets = client.secrets.clone();
        client.close().await;
        return CliOutcome::error(
            "provider_not_found",
            scrub_text(
                &format!("provider instance not found: {instance_id}"),
                &secrets,
            ),
        );
    };

    let enable_req_id = client.next_id("provider-enable");
    let enable_frame = ClientFrame::SetProviderInstance {
        req_id: enable_req_id.clone(),
        client_request_id: client.next_id("req"),
        instance_id: entry.instance_id.clone(),
        driver: entry.driver,
        acp_agent_id: entry.acp_agent_id,
        enabled: true,
        display_name: entry.display_name,
        config: ProviderConfigPatch::default(),
        environment: Vec::new(),
        machine: None,
    };

    if let Err(err) = client
        .send_command(&enable_req_id, &enable_frame, COMMAND_TIMEOUT)
        .await
    {
        client.close().await;
        return err;
    }

    let resolved_model = match explicit_model {
        Some(m) => m.to_owned(),
        None => {
            let pick = |models: &[goat2_contracts::ServerProviderModel]| {
                models
                    .iter()
                    .find(|m| m.is_default == Some(true) && m.is_legacy != Some(true))
                    .or_else(|| models.iter().find(|m| m.is_legacy != Some(true)))
                    .or_else(|| models.first())
                    .map(|m| m.slug.clone())
            };
            let mut candidate = pick(&entry.probe.models);
            if candidate.is_none() {
                let refresh_req_id = client.next_id("provider-refresh");
                let refresh_frame = ClientFrame::RefreshProviders {
                    cwd: None,
                    req_id: refresh_req_id.clone(),
                    client_request_id: client.next_id("req"),
                    instance_id: Some(entry.instance_id.clone()),
                    refresh_models: Some(false),
                    machine: None,
                };
                if let Err(err) = client
                    .send_command(&refresh_req_id, &refresh_frame, REFRESH_PROVIDERS_TIMEOUT)
                    .await
                {
                    client.close().await;
                    return err;
                }
                match client.get_providers().await {
                    Ok(refreshed) => {
                        if let Some(updated) = refreshed
                            .into_iter()
                            .find(|p| p.instance_id.as_str() == instance_id)
                        {
                            candidate = pick(&updated.probe.models);
                        }
                    }
                    Err(err) => {
                        client.close().await;
                        return err;
                    }
                }
            }
            match candidate {
                Some(slug) => slug,
                None => {
                    client.close().await;
                    return CliOutcome::error(
                        "model_required",
                        format!(
                            "provider '{instance_id}' reports no models; specify a model explicitly"
                        ),
                    );
                }
            }
        }
    };

    let settings_req_id = client.next_id("settings-default-model");
    let settings_frame = update_settings_frame(
        settings_req_id.clone(),
        client.next_id("req"),
        None,
        Some(ModelSelection {
            instance_id: entry.instance_id,
            model: resolved_model.clone(),
            options: None,
        }),
    );

    let res = client
        .send_command(&settings_req_id, &settings_frame, COMMAND_TIMEOUT)
        .await;
    client.close().await;

    if let Err(err) = res {
        return err;
    }

    CliOutcome::Applied(json!({
        "instanceId": instance_id,
        "model": resolved_model,
        "enabled": true,
    }))
}

pub(super) async fn execute_provider_check(
    data_dir: &Path,
    instance_id: Option<&str>,
    refresh_models: bool,
) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let req_id = client.next_id("provider-check");
    let frame = ClientFrame::RefreshProviders {
        cwd: None,
        req_id: req_id.clone(),
        client_request_id: client.next_id("req"),
        instance_id: instance_id.map(ProviderInstanceId::from),
        refresh_models: refresh_models.then_some(true),
        machine: None,
    };

    if let Err(err) = client
        .send_command(&req_id, &frame, REFRESH_PROVIDERS_TIMEOUT)
        .await
    {
        client.close().await;
        return err;
    }

    let providers = match client.get_providers().await {
        Ok(p) => p,
        Err(err) => {
            client.close().await;
            return err;
        }
    };
    let secrets = client.secrets.clone();
    client.close().await;

    let filtered: Vec<Value> = providers
        .iter()
        .filter(|p| instance_id.is_none_or(|id| p.instance_id.as_str() == id))
        .map(summarize_provider)
        .collect();

    if let Some(id) = instance_id
        && filtered.is_empty()
    {
        return CliOutcome::error(
            "provider_not_found",
            format!("provider instance not found: {id}"),
        );
    }

    let mut payload = json!({ "providers": filtered });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}

pub(super) async fn execute_machines_status(data_dir: &Path, node_id: Option<&str>) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let res = client.get_fleet().await;
    let secrets = client.secrets.clone();
    client.close().await;

    let snapshot = match res {
        Ok(s) => s,
        Err(err) => return err,
    };

    let (machines, alerts) = if let Some(target) = node_id {
        let matched_machines: Vec<_> = snapshot
            .machines
            .into_iter()
            .filter(|m| m.status.machine.node_id == target)
            .collect();
        if matched_machines.is_empty() {
            return CliOutcome::error(
                "machine_not_found",
                scrub_text(&format!("machine not found: {target}"), &secrets),
            );
        }
        let matched_alerts: Vec<_> = snapshot
            .alerts
            .into_iter()
            .filter(|a| {
                a.machine.node_id == target
                    || a.holder.as_ref().is_some_and(|h| h.node_id == target)
            })
            .collect();
        (matched_machines, matched_alerts)
    } else {
        (snapshot.machines, snapshot.alerts)
    };

    let mut payload = json!({
        "machines": machines,
        "alerts": alerts,
    });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}

pub(super) async fn execute_machines_connect(
    data_dir: &Path,
    node_id: &str,
    explicit_name: Option<&str>,
    interest: Option<&goat2_contracts::MachineInterest>,
) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let display_name = match explicit_name {
        Some(name) => name.to_owned(),
        None => client
            .get_fleet()
            .await
            .ok()
            .and_then(|snap| {
                snap.machines
                    .into_iter()
                    .find(|m| m.status.machine.node_id == node_id)
                    .map(|m| m.status.machine.name)
            })
            .unwrap_or_else(|| node_id.to_owned()),
    };

    let machine = MachineRef {
        node_id: node_id.to_owned(),
        name: display_name.clone(),
    };

    let open_req_id = client.next_id("machine-open");
    let open_frame = ClientFrame::OpenMachine {
        req_id: open_req_id.clone(),
        client_request_id: client.next_id("req"),
        machine: machine.clone(),
    };

    if let Err(err) = client
        .send_command(&open_req_id, &open_frame, COMMAND_TIMEOUT)
        .await
    {
        client.close().await;
        return err;
    }

    if let Some(level) = interest {
        let interest_req_id = client.next_id("machine-interest");
        let interest_frame = ClientFrame::SetMachineInterest {
            req_id: interest_req_id.clone(),
            client_request_id: client.next_id("req"),
            machine,
            level: level.clone(),
        };
        if let Err(err) = client
            .send_command(&interest_req_id, &interest_frame, COMMAND_TIMEOUT)
            .await
        {
            client.close().await;
            return err;
        }
    }

    let secrets = client.secrets.clone();
    client.close().await;

    let mut payload = match interest {
        Some(level) => json!({
            "nodeId": node_id,
            "name": display_name,
            "interest": level.as_str(),
        }),
        None => json!({
            "nodeId": node_id,
            "name": display_name,
        }),
    };
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}

pub(super) async fn execute_machines_trust(
    data_dir: &Path,
    pen_node_id: &str,
    device_id: &str,
) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let req_id = client.next_id("machine-trust");
    let frame = ClientFrame::TrustMachine {
        req_id: req_id.clone(),
        client_request_id: client.next_id("req"),
        pen_node_id: pen_node_id.to_owned(),
        device_id: device_id.to_owned(),
    };

    let res = client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await;
    client.close().await;

    if let Err(err) = res {
        return err;
    }

    CliOutcome::Applied(json!({
        "penNodeId": pen_node_id,
        "deviceId": device_id,
    }))
}

pub(super) async fn execute_machines_forget(data_dir: &Path, node_id: &str) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let req_id = client.next_id("machine-forget");
    let frame = ClientFrame::ForgetMachine {
        req_id: req_id.clone(),
        client_request_id: client.next_id("req"),
        node_id: node_id.to_owned(),
    };

    let res = client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await;
    client.close().await;

    if let Err(err) = res {
        return err;
    }

    CliOutcome::Applied(json!({
        "nodeId": node_id,
    }))
}

pub(super) async fn execute_computer_use(data_dir: &Path, enabled: bool) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let req_id = client.next_id("computer-use");
    let frame = update_settings_frame(req_id.clone(), client.next_id("req"), Some(enabled), None);

    let res = client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await;
    client.close().await;

    if let Err(err) = res {
        return err;
    }

    CliOutcome::Applied(json!({
        "computerUseEnabled": enabled,
    }))
}

pub(super) async fn execute_usage(
    data_dir: &Path,
    window: UsageLedgerWindow,
    refresh: bool,
) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let res = client.query_usage(refresh).await;
    let secrets = client.secrets.clone();
    client.close().await;

    let snapshot = match res {
        Ok(s) => s,
        Err(err) => return err,
    };

    let bucket = match window {
        UsageLedgerWindow::Today => snapshot.today.clone(),
        UsageLedgerWindow::Week7d => snapshot.week_7d.clone(),
        UsageLedgerWindow::Month30d => snapshot.month_30d.clone(),
        UsageLedgerWindow::Quarter90d => snapshot.quarter_90d.clone().unwrap_or_else(|| {
            crate::providers::usage_ledger::empty_wire_bucket(UsageLedgerWindow::Quarter90d)
        }),
        UsageLedgerWindow::All => snapshot.all.clone(),
    };

    let mut payload = json!({
        "generatedAt": snapshot.generated_at,
        "window": window,
        "bucket": bucket,
    });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}
