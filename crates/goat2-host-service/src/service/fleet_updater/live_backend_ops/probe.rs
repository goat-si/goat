use super::super::*;

fn server_update_selectability(
    current_version: Option<&str>,
    release_base_url_configured: bool,
    available_version: Option<&str>,
) -> (bool, Option<String>) {
    if current_version.is_none() {
        (
            false,
            Some("unable to determine running server version".to_string()),
        )
    } else if !release_base_url_configured {
        (false, Some("release base URL not configured".to_string()))
    } else if available_version.is_none() {
        (
            false,
            Some("unable to determine latest release version".to_string()),
        )
    } else if !is_update_available(current_version, available_version) {
        (false, Some("up_to_date".to_string()))
    } else {
        (true, None)
    }
}

impl LiveFleetBackend {
    pub(super) async fn discover_targets_impl(
        &self,
        hosts_filter: Option<&[String]>,
    ) -> Vec<FleetTarget> {
        let mut targets = vec![FleetTarget {
            id: "local".to_string(),
            host: "local".to_string(),
            machine_label: self.local_host_label.clone(),
            is_local: true,
            platform: current_platform_string(),
            aliases: vec![
                "local".to_string(),
                "localhost".to_string(),
                self.local_host_label.clone(),
            ],
        }];

        targets.extend((self.remote_peers)());

        // Pen members are the fleet; an `~/.ssh/config` host joins only when named exactly.
        let named: HashSet<_> = hosts_filter
            .unwrap_or_default()
            .iter()
            .flat_map(|h| normalize_alias(h))
            .collect();
        if !named.is_empty()
            && let Some(ref ssh_config_path) = self.ssh_config_path
            && let Ok(contents) = tokio::fs::read_to_string(ssh_config_path).await
        {
            let is_named = |a: &String| normalize_alias(a).is_some_and(|k| named.contains(&k));
            for alias in parse_ssh_config_hosts(&contents)
                .into_iter()
                .filter(is_named)
            {
                targets.push(FleetTarget {
                    id: alias.clone(),
                    host: alias.clone(),
                    machine_label: alias.clone(),
                    is_local: false,
                    platform: "unknown".to_string(),
                    aliases: vec![alias],
                });
            }
        }

        filter_targets(deduplicate_targets(targets), hosts_filter)
    }

    pub(super) async fn probe_server_impl(
        &self,
        target: &FleetTarget,
    ) -> Result<Vec<ServerProbeSnapshot>, String> {
        if target.is_local {
            let platform = current_platform_string();
            let mut snapshots = Vec::new();

            // Report this host's GOAT 2 desktop app only when an app actively owns this host
            // (`HostOwner::App` with an installed bundle, or `GOAT_DESKTOP_APP_VERSION` injected).
            // A headless `service` host must not emit a ghost DesktopApp row just because an
            // unopened `.app` bundle sits in `/Applications/`.
            let env_desktop_version = std::env::var("GOAT_DESKTOP_APP_VERSION").ok();
            if let Some(desktop_snap) = resolve_local_desktop_snapshot(
                self.host_owner,
                self.desktop_app_path.as_deref(),
                env_desktop_version,
                &platform,
            )
            .await
            {
                snapshots.push(desktop_snap);
            }

            let available_version = self.fetch_latest_server_version().await;
            let (selectable, reason) = server_update_selectability(
                Some(self.local_version.as_str()),
                self.release_base_url.is_some(),
                available_version.as_deref(),
            );

            snapshots.push(ServerProbeSnapshot {
                kind: FleetServerKind::HostServer,
                platform,
                current_version: Some(self.local_version.clone()),
                available_version,
                selectable,
                reason,
            });
            return Ok(snapshots);
        }

        let probe_cmd = "printf '%s\\n%s\\n' \"$(uname -s 2>/dev/null || true)\" \"$(uname -m 2>/dev/null || true)\"; \
                         if command -v goat2-host >/dev/null 2>&1; then goat2-host status 2>/dev/null; else ~/.local/bin/goat2-host status 2>/dev/null; fi";
        let (ok, stdout, stderr) = self
            .run_ssh_command(&target.host, probe_cmd, self.command_timeout)
            .await?;
        let mut lines = stdout.lines();
        let uname_s = lines.next().unwrap_or("");
        let uname_m = lines.next().unwrap_or("");
        let status_raw: String = lines.collect::<Vec<_>>().join("\n");
        let platform = normalize_uname_platform(uname_s, uname_m);
        let current_version = if ok {
            parse_answering_host_status(&status_raw)
        } else {
            Err(())
        };
        let Ok(current_version) = current_version else {
            let detail = failure_detail(&stderr);
            return Err(format!(
                "GOAT server unavailable or status invalid on `{}` (SSH login data directory){}",
                target.host,
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(": {detail}")
                }
            ));
        };
        let available_version = self.fetch_latest_server_version().await;
        let (selectable, reason) = server_update_selectability(
            current_version.as_deref(),
            self.release_base_url.is_some(),
            available_version.as_deref(),
        );

        Ok(vec![ServerProbeSnapshot {
            kind: FleetServerKind::HostServer,
            platform,
            current_version,
            available_version,
            selectable,
            reason,
        }])
    }

    pub(super) async fn probe_runtimes_impl(
        &self,
        target: &FleetTarget,
    ) -> Result<Vec<RuntimeProbeSnapshot>, String> {
        let (facts, login_path) = self.runtime_facts(target).await?;
        let platform = if target.is_local {
            local_platform()
        } else {
            facts.platform
        };
        let mut installs = runtime_install::installs(&facts);
        // An OpenCodex Desktop install whose own ocx updates headlessly here is offered with the
        // release that updater reports; any other stays the app's.
        let mut desktop_latest: HashMap<String, String> = HashMap::new();
        for install in &mut installs {
            let check = self
                .desktop_headless_check(target, install, login_path.as_deref())
                .await;
            if let Some(latest) = promote_desktop(install, check.as_ref()) {
                desktop_latest.insert(install.row.clone(), latest);
            }
        }
        let link_child = installs.iter().find_map(|i| match &i.kind {
            runtime_install::InstallKind::OpenCodexLinkChild(status)
                if i.row == OPENCODEX_RUNTIME =>
            {
                Some(*status)
            }
            _ => None,
        });
        let role = match (
            link_child,
            installs
                .iter()
                .find(|i| i.row == OPENCODEX_RUNTIME && runs_ocx(i)),
        ) {
            // OpenCodex Remote Link's agent is a Child while attached to a Home's link.
            (Some(status), _) => match status.attached {
                Some(true) => RoleRead::Role(OpenCodexRole::Child),
                Some(false) => RoleRead::Standalone,
                None => RoleRead::Unknown("ocx-child did not say whether it is attached".into()),
            },
            (None, Some(ocx)) => {
                self.opencodex_role(target, ocx, login_path.as_deref())
                    .await
            }
            (None, None) => RoleRead::Unknown("no OpenCodex command to ask".into()),
        };
        let mut snapshots = Vec::new();
        let diagnostic_deadline =
            tokio::time::Instant::now() + Duration::from_secs(8).min(self.command_timeout);
        for install in &installs {
            let current = (!install.version_text.is_empty())
                .then(|| extract_version_token(&install.version_text))
                .flatten();
            self.checked_installs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(
                    (target.id.clone(), install.row.clone()),
                    (current.clone(), install.identity()),
                );
            snapshots.push(
                self.build_probed_runtime_snapshot(
                    target,
                    install,
                    current,
                    platform,
                    login_path.as_deref(),
                    &desktop_latest,
                    &role,
                    diagnostic_deadline,
                )
                .await,
            );
        }
        Ok(snapshots)
    }
}

/// Resolves the local `DesktopApp` probe snapshot when this host is app-owned (`HostOwner::App`)
/// with an installed bundle on disk, or when `GOAT_DESKTOP_APP_VERSION` is explicitly injected.
/// Headless `HostOwner::Service` hosts ignore `desktop_app_path` so an unopened `.app` bundle on
/// disk never emits a ghost DesktopApp row.
pub(in super::super) async fn resolve_local_desktop_snapshot(
    host_owner: crate::config::HostOwner,
    desktop_app_path: Option<&std::path::Path>,
    env_desktop_version: Option<String>,
    platform: &str,
) -> Option<ServerProbeSnapshot> {
    let env_version = env_desktop_version
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty());
    let installed_app = if host_owner == crate::config::HostOwner::App {
        match desktop_app_path {
            Some(app) if tokio::fs::try_exists(app).await.unwrap_or(false) => Some(app),
            _ => None,
        }
    } else {
        None
    };
    let desktop_version = match (env_version, installed_app) {
        (None, Some(app)) => tokio::fs::read_to_string(app.join("Contents/Info.plist"))
            .await
            .ok()
            .and_then(|p| goat2_fleet::desktop_app::plist_short_version(&p)),
        (v, _) => v,
    };
    if desktop_version.is_some() || installed_app.is_some() {
        Some(ServerProbeSnapshot {
            kind: FleetServerKind::DesktopApp,
            platform: platform.to_owned(),
            current_version: desktop_version,
            available_version: None,
            selectable: false,
            reason: Some("managed by desktop app updater".to_string()),
        })
    } else {
        None
    }
}
