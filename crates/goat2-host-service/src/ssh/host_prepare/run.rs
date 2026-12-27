//! The host preparation run and its per-run state.

use super::*;

/// Prepares a remote host using [`SshHostPrepareConfig::default`].
pub async fn prepare_host<T: SshTransport + ?Sized>(
    transport: &T,
    request: &SshHostPrepareRequest,
) -> SshHostPrepareResult {
    prepare_host_with_config(transport, request, &SshHostPrepareConfig::default()).await
}

/// End-to-end SSH host preparation orchestrator with injectable transport and config.
pub async fn prepare_host_with_config<T: SshTransport + ?Sized>(
    transport: &T,
    request: &SshHostPrepareRequest,
    config: &SshHostPrepareConfig,
) -> SshHostPrepareResult {
    let mut state = RunState::new(request.host.clone(), request.join_code.clone());

    // Stage 1: Validate
    let validated = match validate_request(request).await {
        Ok(v) => v,
        Err((stage, msg)) => return state.fail(stage, msg),
    };
    state.host = validated.host.clone();

    // Stage 2: Probe (POSIX first; a host whose sh cannot start is asked through PowerShell)
    let probe_cmd = build_probe_command(&validated.data_dir, validated.port);
    let probe_output = match exec_on(
        transport,
        &validated.host,
        &probe_cmd,
        config.command_timeout,
        validated.join_code.as_deref(),
    )
    .await
    {
        Ok(out) => out,
        Err(err) => return state.fail(SshHostPrepareStage::Probe, err.to_string()),
    };
    let (platform, probe) =
        match windows::native_probe(transport, &validated, config, &probe_output).await {
            Some(Ok(info)) => (Platform::Windows, info),
            Some(Err(msg)) => return state.fail(SshHostPrepareStage::Probe, msg),
            None if probe_output.exit_code != 0 => {
                return state.fail(
                    SshHostPrepareStage::Probe,
                    format_exec_failure(
                        "remote host probe",
                        &probe_output,
                        validated.join_code.as_deref(),
                    ),
                );
            }
            None => {
                match parse_probe_output(&probe_output.stdout, validated.join_code.as_deref()) {
                    Ok(info) => (Platform::Posix, info),
                    Err(msg) => return state.fail(SshHostPrepareStage::Probe, msg),
                }
            }
        };
    state.os = Some(probe.os.clone());
    state.arch = Some(probe.arch.clone());
    state.version = probe.installed_version.clone();
    state.server_healthy = probe.healthy;

    let version_matches = match validated.version.as_deref() {
        None | Some("latest") => true,
        Some(target) => probe.installed_version.as_deref() == Some(target),
    };

    let already_ready = probe.installed_bin.is_some()
        && probe.healthy
        && !validated.force_upgrade
        && version_matches;

    if !already_ready {
        if !probe.writable {
            return state.fail(SshHostPrepareStage::Probe, platform.not_writable());
        }

        if validated.artifact.is_none() && validated.base_url.is_none() {
            return state.fail(
                SshHostPrepareStage::Transfer,
                "remote host requires installation or upgrade, but no archive, binary, or base_url was provided",
            );
        }

        // A host feed given without a version (fleet join over SSH sends this build's channel feed): the installer
        // installs the release the feed names now, by its tag (live Nightly report 2026-12-12).
        let pinned;
        let install_request = match (&validated.artifact, &validated.version_feed) {
            (None, Some(feed)) => match (config.release_feed_tag)(feed.clone()).await {
                Ok(tag) => match validate_version(&tag).and_then(|tag| {
                    // The installer reads "latest" as a request to resolve it, the 404 this pin avoids.
                    if tag.eq_ignore_ascii_case("latest") {
                        Err("the feed names no release tag".to_owned())
                    } else {
                        Ok(tag)
                    }
                }) {
                    Ok(tag) => {
                        pinned = ValidatedRequest {
                            version: Some(tag),
                            ..validated.clone()
                        };
                        &pinned
                    }
                    Err(e) => {
                        return state.fail(
                            SshHostPrepareStage::Install,
                            format!("the release feed {feed} names an unusable release: {e}"),
                        );
                    }
                },
                Err(e) => {
                    return state.fail(
                        SshHostPrepareStage::Install,
                        format!("could not read the release to install from the release feed {feed}: {e}"),
                    );
                }
            },
            _ => &validated,
        };

        // Stage 3: Transfer
        let remote_stage_dir = match platform
            .create_staging_dir(
                transport,
                &validated.host,
                config.command_timeout,
                validated.join_code.as_deref(),
            )
            .await
        {
            Ok(dir) => dir,
            Err(msg) => return state.fail(SshHostPrepareStage::Transfer, msg),
        };
        let cleanup = |stage: &str| {
            let cmd = platform.cleanup_command(stage);
            let host = validated.host.clone();
            let join_code = validated.join_code.clone();
            async move {
                if let Ok(cmd) = cmd {
                    let _ = exec_on(
                        transport,
                        &host,
                        &cmd,
                        config.command_timeout,
                        join_code.as_deref(),
                    )
                    .await;
                }
            }
        };

        let remote_script_path = format!("{remote_stage_dir}/{}", platform.install_script_name());
        let script_source = platform.install_script(config);
        let upload_script_res = upload_script_content(
            transport,
            &validated.host,
            script_source,
            &remote_script_path,
            config.transfer_timeout,
        )
        .await;
        if let Err(msg) = upload_script_res {
            cleanup(&remote_stage_dir).await;
            return state.fail(SshHostPrepareStage::Transfer, msg);
        }
        // It was sent from a file that agents on this machine could change.
        if goat2_engine_api::vault_fence::active().is_some() {
            let expected = goat2_host_kit::delta_ota::encode_sha256_hex(
                &<sha2::Sha256 as sha2::Digest>::digest(script_source.as_bytes()).into(),
            );
            let is_same = is_uploaded_as(
                transport,
                platform,
                &validated,
                &remote_script_path,
                &expected,
                config.command_timeout,
            );
            if let Err(msg) = is_same.await {
                cleanup(&remote_stage_dir).await;
                return state.fail(SshHostPrepareStage::Verify, msg);
            }
        }

        let staged_artifact = if let Some(ref artifact) = validated.artifact {
            let remote_name = platform.artifact_name(artifact.kind);
            let remote_artifact_path = format!("{remote_stage_dir}/{remote_name}");
            if let Err(err) = transport
                .upload_file(
                    &validated.host,
                    &artifact.path,
                    &remote_artifact_path,
                    config.transfer_timeout,
                )
                .await
            {
                cleanup(&remote_stage_dir).await;
                return state.fail(
                    SshHostPrepareStage::Transfer,
                    format!("failed to upload artifact: {err}"),
                );
            }

            // Stage 4: Verify remote SHA-256 against local expected digest
            let is_same = is_uploaded_as(
                transport,
                platform,
                &validated,
                &remote_artifact_path,
                &artifact.sha256,
                config.command_timeout,
            );
            if let Err(msg) = is_same.await {
                cleanup(&remote_stage_dir).await;
                return state.fail(SshHostPrepareStage::Verify, msg);
            }

            Some((artifact.kind, remote_artifact_path, artifact.sha256.clone()))
        } else {
            None
        };

        // Stage 5: Install
        // An upgrade installs the files only (--no-service): Stage 5b switches the running service.
        let is_upgrade = probe.installed_bin.is_some();
        let install_res = match platform.install_command(
            &remote_script_path,
            staged_artifact.as_ref(),
            install_request,
            is_upgrade,
        ) {
            Ok(install_cmd) => {
                exec_on(
                    transport,
                    &validated.host,
                    &install_cmd,
                    config.install_timeout,
                    validated.join_code.as_deref(),
                )
                .await
            }
            Err(msg) => Err(SshTransportError::Io(msg)),
        };

        // A timeout ends the wait for the installer, not the host's work: the host is asked before the timeout is
        // reported (goat2-releases#3). It proves a first install only, on a host where nothing answered before.
        let late_health = match &install_res {
            Err(SshTransportError::TimedOut(_)) if !is_upgrade && !probe.healthy => {
                match platform.health_command(validated.port, &validated.data_dir) {
                    Ok(cmd) => wait_for_remote_health(
                        transport,
                        &validated.host,
                        &cmd,
                        config,
                        validated.join_code.as_deref(),
                        false,
                    )
                    .await
                    .ok(),
                    Err(_) => None,
                }
            }
            _ => None,
        };

        // Always clean up remote staging directory after install completes or fails.
        cleanup(&remote_stage_dir).await;

        // None: the installer's own answer is lost, but the host it started answers.
        let install_out = match (install_res, late_health) {
            (Ok(out), _) => Some(out),
            (Err(err), Some(version)) => {
                state.server_healthy = true;
                if version.is_some() {
                    state.version = version;
                }
                if validated.join_code.is_some() {
                    // The installer joins Pen after it starts the service, so health does not prove the join. The
                    // fleet does, and the caller can ask it ([ended_in_timeout] with server_healthy).
                    return state.fail(SshHostPrepareStage::Install, err.to_string());
                }
                None
            }
            (Err(err), None) => {
                state.server_healthy = false;
                return state.fail(SshHostPrepareStage::Install, err.to_string());
            }
        };
        if let Some(install_out) = install_out.as_ref().filter(|out| out.exit_code != 0) {
            return state.fail(
                SshHostPrepareStage::Install,
                format_exec_failure(
                    "remote installer",
                    install_out,
                    validated.join_code.as_deref(),
                ),
            );
        }

        // Stage 5b: ServiceStart
        let printed = |line: &str| {
            install_out
                .as_ref()
                .is_some_and(|out| out.stdout.contains(line) || out.stderr.contains(line))
        };
        // #5900: a Linux host without a systemd user manager runs under the installer's keepalive, which the
        // installer saw answer; a service install there can only fail, so the health wait decides instead.
        let keepalive_running = !is_upgrade && printed(KEEPALIVE_RUNNING_CONFIRMATION);
        if keepalive_running {
            state.service_mode = Some(SshHostServiceMode::Keepalive);
        }
        let installer_confirmed_running =
            install_out.is_none() || printed(SERVICE_RUNNING_CONFIRMATION) || keepalive_running;
        // Set when the SSH session closed while the activation ran (its Pen 2 route ends with the
        // host): the activation's run id and the transport error.
        let mut detached: Option<(String, String)> = None;
        // The run id of an activation that answered in the session and left a receipt to remove.
        let mut receipt: Option<String> = None;

        if is_upgrade {
            let run_id = uuid::Uuid::new_v4().simple().to_string();
            let activation = match platform.activation_command(&validated.data_dir, &run_id) {
                Ok(cmd) => {
                    exec_on(
                        transport,
                        &validated.host,
                        &cmd,
                        config.command_timeout,
                        validated.join_code.as_deref(),
                    )
                    .await
                }
                Err(msg) => Err(SshTransportError::Io(msg)),
            };
            match activation {
                Ok(out) if out.exit_code == 0 => {
                    receipt = Some(run_id);
                }
                Ok(out) => {
                    state.server_healthy = false;
                    return state.fail(
                        SshHostPrepareStage::ServiceStart,
                        format_exec_failure(
                            "remote service activation",
                            &out,
                            validated.join_code.as_deref(),
                        ),
                    );
                }
                Err(err) if upgrade::may_be_restart_drop(&err) => {
                    detached = Some((run_id, err.to_string()));
                }
                Err(err) => {
                    state.server_healthy = false;
                    return state.fail(SshHostPrepareStage::ServiceStart, err.to_string());
                }
            }
        } else if !installer_confirmed_running {
            let service_out = match platform.service_command("install", &validated.data_dir) {
                Ok(service_cmd) => {
                    exec_on(
                        transport,
                        &validated.host,
                        &service_cmd,
                        config.command_timeout,
                        validated.join_code.as_deref(),
                    )
                    .await
                }
                Err(msg) => Err(SshTransportError::Io(msg)),
            };
            let service_out = match service_out {
                Ok(out) => out,
                Err(err) => {
                    state.server_healthy = false;
                    return state.fail(SshHostPrepareStage::ServiceStart, err.to_string());
                }
            };
            if service_out.exit_code != 0 {
                state.server_healthy = false;
                return state.fail(
                    SshHostPrepareStage::ServiceStart,
                    format_exec_failure(
                        "remote service install",
                        &service_out,
                        validated.join_code.as_deref(),
                    ),
                );
            }
        }

        // Stage 6: HealthWait
        state.server_healthy = false;
        let health_cmd = match platform.health_command(validated.port, &validated.data_dir) {
            Ok(cmd) => cmd,
            Err(msg) => return state.fail(SshHostPrepareStage::HealthWait, msg),
        };
        let health = wait_for_remote_health(
            transport,
            &validated.host,
            &health_cmd,
            config,
            validated.join_code.as_deref(),
            is_upgrade,
        )
        .await;
        // A closed session proves nothing: only the activation's receipt with exit code 0 does.
        if let Some((run_id, drop)) = &detached {
            if let Err(why) = prove_detached_activation(
                transport,
                &validated.host,
                platform,
                run_id,
                drop,
                &health,
                config,
                validated.join_code.as_deref(),
            )
            .await
            {
                state.server_healthy = false;
                return state.fail(SshHostPrepareStage::ServiceStart, why);
            }
        } else if let Some(run_id) = &receipt {
            // The activation answered in the session; its receipt only needs removing.
            let _ = read_activation_result(
                transport,
                &validated.host,
                platform,
                run_id,
                0,
                config,
                validated.join_code.as_deref(),
            )
            .await;
        }
        match health {
            Ok(reported_version) => {
                state.server_healthy = true;
                if let Some(ver) = reported_version {
                    state.version = Some(ver);
                } else if let Some(requested_ver) = validated.version.as_deref()
                    && requested_ver != "latest"
                {
                    state.version = Some(requested_ver.to_owned());
                }
            }
            Err(msg) => {
                state.server_healthy = false;
                return state.fail(SshHostPrepareStage::HealthWait, msg);
            }
        }
    } else if let Some(ref join_code) = validated.join_code {
        // Host binary and service are already healthy, but caller explicitly requested Pen 2 join.
        let join_cmd = match platform.pen_join_command(join_code, &validated.data_dir) {
            Ok(cmd) => cmd,
            Err(msg) => return state.fail(SshHostPrepareStage::Install, msg),
        };
        let join_out = match exec_on(
            transport,
            &validated.host,
            &join_cmd,
            config.command_timeout,
            validated.join_code.as_deref(),
        )
        .await
        {
            Ok(out) => out,
            Err(err) => return state.fail(SshHostPrepareStage::Install, err.to_string()),
        };
        if join_out.exit_code != 0 {
            return state.fail(
                SshHostPrepareStage::Install,
                format_exec_failure(
                    "remote Pen 2 join",
                    &join_out,
                    validated.join_code.as_deref(),
                ),
            );
        }
    }

    // Stage 7: ProviderDiagnosis
    let diag_cmd = match platform.provider_diagnosis_command() {
        Ok(cmd) => cmd,
        Err(msg) => return state.fail(SshHostPrepareStage::ProviderDiagnosis, msg),
    };
    let diag_out = match exec_on(
        transport,
        &validated.host,
        &diag_cmd,
        config.command_timeout,
        validated.join_code.as_deref(),
    )
    .await
    {
        Ok(out) => out,
        Err(err) => return state.fail(SshHostPrepareStage::ProviderDiagnosis, err.to_string()),
    };
    if diag_out.exit_code != 0 {
        return state.fail(
            SshHostPrepareStage::ProviderDiagnosis,
            format_exec_failure(
                "remote provider diagnosis",
                &diag_out,
                validated.join_code.as_deref(),
            ),
        );
    }

    let providers_diagnosed =
        parse_provider_diagnosis_output(&diag_out.stdout, validated.join_code.as_deref());
    state.providers_diagnosed = providers_diagnosed.clone();

    SshHostPrepareResult {
        host: state.host,
        status: SshHostPrepareStatus::Ready,
        stage: SshHostPrepareStage::Complete,
        version: state.version,
        os: state.os,
        arch: state.arch,
        server_healthy: true,
        providers_diagnosed,
        error: None,
        service_mode: state.service_mode,
    }
}
