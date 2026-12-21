package si.goat.mobile.features.settings.pages

import si.goat.mobile.features.settings.formatBytes
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.SettingsDefaultPermissions
import si.goat.mobile.features.settings.SettingsDefaultWorkspace
import si.goat.mobile.features.settings.about.SettingsLicenseCopy
import si.goat.mobile.features.settings.SettingsResponseStreaming
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSearch
import si.goat.mobile.features.settings.SettingsSuiteSnapshot

// Provider, server, about, storage, licenses and legal pages.

// RN SettingsProviderAccountsRouteScreen.tsx:84-198 (V2: supports both GOAT 2 and V1 connected hosts).
internal fun providers(snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi = SettingsPageUi()): SettingsPage {
    val selectedIds = ui.scope.selectedEnvironmentIds
    val connectedEnvs = snapshot.environments.filter { env ->
        env.connected && (selectedIds == null || env.id in selectedIds)
    }
    if (connectedEnvs.isEmpty()) {
        return page(
            SettingsRoute.PROVIDER_ACCOUNTS,
            emptyList(),
            emptyTitle = "No connected environment",
            emptyDetail = "Select a connected environment.",
        )
    }
    val firstEnvId = connectedEnvs.first().id
    val connectedIds = connectedEnvs.map { it.id }.toSet()
    val scopedProviders = snapshot.providers.filter { p ->
        p.environmentId == null || p.environmentId in connectedIds
    }
    if (scopedProviders.isEmpty()) {
        val goat2Connected = connectedEnvs.filter { it.kind == si.goat.mobile.features.settings.SettingsEnvironmentKind.GOAT2 }
        val refreshSections = goat2Connected.map { env ->
            section(
                SettingsControl.Action(
                    id = SettingsControlIds.PROVIDERS_REFRESH_PREFIX + env.id,
                    label = "Refresh providers",
                    subtitle = "Re-check signed-in provider accounts and available models",
                    effect = SettingsActionEffect.Mutate,
                ),
                title = env.label,
            )
        }
        return page(
            SettingsRoute.PROVIDER_ACCOUNTS,
            refreshSections,
            emptyTitle = "Other providers can be configured in web or desktop Settings.",
        )
    }
    val sections = connectedEnvs.mapNotNull { env ->
        val envProviders = scopedProviders.filter { (it.environmentId ?: firstEnvId) == env.id }
        if (envProviders.isEmpty()) return@mapNotNull null
        val rows = envProviders.map { provider ->
            info(
                id = "provider.${env.id}.${provider.id}",
                label = provider.providerName,
                value = if (provider.signedIn) provider.accountLabel else "Not signed in",
            )
        } + SettingsControl.Action(
            id = SettingsControlIds.PROVIDERS_REFRESH_PREFIX + env.id,
            label = "Refresh providers",
            subtitle = "Re-check signed-in provider accounts and available models",
            effect = SettingsActionEffect.Mutate,
        )
        section(*rows.toTypedArray(), title = env.label)
    }
    return page(SettingsRoute.PROVIDER_ACCOUNTS, sections)
}

internal fun newThreads(snapshot: SettingsSuiteSnapshot) = page(
    SettingsRoute.NEW_THREADS,
    listOf(
        section(
choice(SettingsControlIds.SERVER_WORKSPACE, "Default workspace", SettingsDefaultWorkspace.entries.map { it.label }, selected(SettingsDefaultWorkspace.entries, snapshot.server.defaultWorkspace)),
title = "Default workspace"
),
        section(
choice(SettingsControlIds.SERVER_PERMISSIONS, "Default permissions", SettingsDefaultPermissions.entries.map { it.label }, selected(SettingsDefaultPermissions.entries, snapshot.server.defaultPermissions)),
title = "Default permissions"
),
    ),
)

internal fun sourceControl(snapshot: SettingsSuiteSnapshot) = page(
    SettingsRoute.SOURCE_CONTROL,
    listOf(
        section(
toggle(SettingsControlIds.SERVER_CREDITS, "Remove agent credits when merging", snapshot.server.removeAgentCredits, "Remove recognized agent credits from merge and squash messages on hosts that support it, keeping human co-authors. Includes auto-merge. Excludes merge queues, stack merges, and existing commits."),
title = "Pull requests"
),
        section(
toggle(SettingsControlIds.SERVER_PULL, "Automatically pull", snapshot.server.automaticallyPull, "Keep the default branch current when there are no local changes."),
title = "Default branch"
),
    ),
)

internal fun agentBehavior(snapshot: SettingsSuiteSnapshot) = page(
    SettingsRoute.AGENT_BEHAVIOR,
    listOf(
        section(
choice(SettingsControlIds.SERVER_STREAMING, "Response streaming", SettingsResponseStreaming.entries.map { it.label }, selected(SettingsResponseStreaming.entries, snapshot.server.responseStreaming)),
title = "Response streaming"
),
    ),
)

internal fun maintenance(snapshot: SettingsSuiteSnapshot) = page(
    SettingsRoute.MAINTENANCE,
    listOf(
        section(
toggle(SettingsControlIds.SERVER_AWAKE, "Keep awake while agents work", snapshot.server.keepAwake, "Prevent idle sleep during active runs on the selected servers. Closing a laptop lid can still put it to sleep."),
title = "Power"
),
        section(
toggle(SettingsControlIds.SERVER_UPDATES, "Automatic server updates", snapshot.server.automaticServerUpdates, "When this server runs as a background service, install new releases from its channel while no threads are running. A failed update rolls back."),
title = "Updates"
),
        section(
toggle(SettingsControlIds.SERVER_USAGE, "Share usage data", snapshot.server.shareUsageData, "Send GOAT which providers, models and features you use, turn results, durations and token counts. Never prompts, responses, code or credentials."),
title = "Privacy"
),
    ),
)

// RN SettingsAboutRouteScreen.tsx:147-160 (app-update rows excluded by owner exception).
internal fun about(snapshot: SettingsSuiteSnapshot) = page(
    SettingsRoute.ABOUT,
    listOf(
        section(
            SettingsControl.Navigate("about.storage", "Storage on this device", SettingsRoute.CLIENT_STORAGE),
            SettingsControl.Action(SettingsControlIds.ABOUT_DIAGNOSTICS, "Diagnostics", effect = SettingsActionEffect.External("about.diagnostics")),
            SettingsControl.Navigate("about.licenses", "Open source licenses", SettingsRoute.OPEN_SOURCE_LICENSES),
            SettingsControl.Navigate("about.legal", "Legal", SettingsRoute.LEGAL),
            info("about.version", "Version", snapshot.about.versionLabel),
            title = "App",
        ),
    ),
)

// RN SettingsClientStorageRouteScreen.tsx:83-160.
internal fun storage(snapshot: SettingsSuiteSnapshot): SettingsPage {
    val rows = snapshot.caches.map { cache ->
        val label = cache.label.ifBlank { "Saved machine" }
        SettingsControl.Action(
            id = "storage.clear." + cache.id,
            label = label,
            subtitle = "Clear ${formatBytes(cache.bytes)} of cached data",
            destructive = true,
            enabled = cache.bytes > 0,
            effect = SettingsActionEffect.Confirm(SettingsConfirmation.ClearEnvironmentCache(cache.id, cache.label)),
        )
    }
    val total = snapshot.caches.sumOf { it.bytes }
    val actionsSection = section(
        SettingsControl.Action(
            SettingsControlIds.STORAGE_CLEAR_ALL,
            if (total > 0) "Clear ${formatBytes(total)}" else "Clear caches",
            destructive = true,
            enabled = total > 0,
            effect = SettingsActionEffect.Confirm(SettingsConfirmation.ClearAllCaches),
        ),
        title = "Actions",
        footer = "Clearing caches never removes environment connections, credentials, account data, or appearance preferences.",
    )
    if (rows.isEmpty()) {
        return page(
            SettingsRoute.CLIENT_STORAGE,
            listOf(actionsSection),
            emptyTitle = "No cached data",
            emptyDetail = "Offline cache records will appear here after environments are used.",
        )
    }
    return page(
        SettingsRoute.CLIENT_STORAGE,
        listOf(
            section(*rows.toTypedArray(), title = "Environment caches"),
            actionsSection,
        ),
    )
}

// RN SettingsOpenSourceLicensesRouteScreen.tsx:113-184.
internal fun licenses(snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi): SettingsPage {
    if (snapshot.licenses.isEmpty()) {
        return page(
            SettingsRoute.OPEN_SOURCE_LICENSES,
            emptyList(),
            emptyTitle = SettingsLicenseCopy.BUILD_UNAVAILABLE,
        )
    }
    val query = SettingsSearch.fold(ui.licenseQuery)
    val matched = snapshot.licenses.filter { license ->
        query.isEmpty() ||
            SettingsSearch.fold(license.packageName).contains(query) ||
            SettingsSearch.fold(license.license).contains(query) ||
            SettingsSearch.fold(license.group).contains(query)
    }
    if (matched.isEmpty()) {
        return page(
            SettingsRoute.OPEN_SOURCE_LICENSES,
            emptyList(),
            emptyTitle = SettingsLicenseCopy.NO_MATCH,
        )
    }
    val grouped = LinkedHashMap<String, MutableList<SettingsControl>>()
    matched.forEach { license ->
        val groupKey = license.group.trim().ifEmpty { "Packages" }
        grouped.getOrPut(groupKey) { mutableListOf() }
            .add(info("license." + license.packageName, license.packageName, license.license))
    }
    val sections = grouped.entries.map { (groupTitle, controls) ->
        section(*controls.toTypedArray(), title = groupTitle)
    }
    return page(SettingsRoute.OPEN_SOURCE_LICENSES, sections)
}
