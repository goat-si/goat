package si.goat.mobile.features.settings.account

import java.util.Locale
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.pages.ENVIRONMENT_DETAIL_EXTERNAL_PREFIX
import si.goat.mobile.features.settings.SettingsAccountBusyAction
import si.goat.mobile.features.settings.SettingsAccountDeletion
import si.goat.mobile.features.settings.SettingsAccountState
import si.goat.mobile.features.settings.pages.SettingsActionEffect
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.SettingsDeletionStep
import si.goat.mobile.features.settings.SettingsHubFailoverState
import si.goat.mobile.features.settings.SettingsMachine
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.SettingsPage
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.SettingsPullRequestRouting
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.about.LegalDocumentUrl
import si.goat.mobile.features.settings.pages.choice
import si.goat.mobile.features.settings.pages.info
import si.goat.mobile.features.settings.pages.page
import si.goat.mobile.features.settings.pages.section
import si.goat.mobile.features.settings.pages.selected

// Account, deletion, machines and hub devices pages (RN SettingsAccountRouteScreen, SettingsAccountDeleteRouteScreen, SettingsEnvironmentsRouteScreen, SettingsHubNodesRouteScreen).

/** Formatting and state helpers matching RN SettingsAccountRouteScreen.tsx:40-108,261-266. */
internal object SettingsAccountFormat {
    fun providerLabel(provider: String): String = when (provider.trim().lowercase(Locale.ROOT)) {
        "google" -> "Google"
        "github" -> "GitHub"
        "apple" -> "Apple"
        else -> "Google"
    }

    fun afterDeletionUnbindOnly(account: SettingsAccountState): Boolean =
        account.statusLoaded &&
            !account.signedIn &&
            !account.deletionPending &&
            account.meshBound &&
            account.deleted &&
            account.deletedMeshStillBound

    fun warningLine(step: SettingsDeletionStep): String {
        val label = SettingsAccountDeletion.stepLabel(step.step)
        val detail = step.detail?.takeIf { it.isNotBlank() } ?: SettingsAccountDeletion.stepStatus(step.status)
        return "$label: $detail"
    }
}

internal const val PR_ROUTING_CONTROL_PREFIX = "machines.prRouting."

internal fun handleAccountAreaMutation(
    snapshot: SettingsSuiteSnapshot,
    mutation: SettingsMutation,
): M4CResult<SettingsSuiteSnapshot>? = when (mutation) {
    is SettingsMutation.Choose -> {
        if (mutation.id.startsWith(PR_ROUTING_CONTROL_PREFIX)) {
            val machineId = mutation.id.removePrefix(PR_ROUTING_CONTROL_PREFIX)
            val permission = SettingsPullRequestRouting.entries.getOrNull(mutation.index)
                ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Choice ${mutation.id} is outside the available options."))
            if (snapshot.machines.none { it.id == machineId }) {
                M4CResult.Failure(M4CServiceError.NotFound("Machine"))
            } else {
                M4CResult.Success(
                    snapshot.copy(
                        machines = snapshot.machines.map {
                            if (it.id == machineId) it.copy(pullRequestRouting = permission) else it
                        },
                    ),
                )
            }
        } else {
            null
        }
    }
    is SettingsMutation.Act -> when (mutation.id) {
        SettingsControlIds.ACCOUNT_REFRESH -> M4CResult.Success(
            snapshot.copy(
                account = snapshot.account.copy(statusLoading = false, statusLoaded = true, statusError = null),
            ),
        )
        else -> null
    }
    is SettingsMutation.RunConfirmed -> when (mutation.confirmation) {
        is SettingsConfirmation.UnbindMesh -> M4CResult.Success(
            snapshot.copy(
                account = snapshot.account.copy(
                    signedIn = false,
                    meshBound = false,
                    deletedMeshStillBound = false,
                ),
            ),
        )
        is SettingsConfirmation.PromoteHub -> {
            val machineId = mutation.confirmation.machineId
            if (snapshot.machines.none { it.id == machineId }) {
                M4CResult.Failure(M4CServiceError.NotFound("Machine"))
            } else {
                M4CResult.Success(
                    snapshot.copy(
                        machines = snapshot.machines.map { it.copy(isHub = it.id == machineId) },
                        hubFailover = SettingsHubFailoverState(),
                    ),
                )
            }
        }
        else -> null
    }
    else -> null
}

internal fun deletion(snapshot: SettingsSuiteSnapshot): SettingsPage {
    val pending = snapshot.account.deletionPending
    val runs = snapshot.account.activeRunsCount
    // RN SettingsAccountDeleteRouteScreen.tsx:222-276: warning, deleted, kept and active-run blocks.
    // Info labels are the bullet lines; the delete form draws them as a list.
    val blocks = buildList {
        if (SettingsAccountDeletion.needsWebsite(snapshot.environments)) add(deletionOnWebsite())
        add(
            section(
                title = "Before you delete",
                footer = if (pending) {
                    "Your previous cloud account deletion did not finish. Confirm below to retry completing it."
                } else {
                    "Deleting your GOAT Cloud account is permanent and cannot be undone."
                },
            ),
        )
        add(
            section(
                info("account.delete.deleted.identity", "GOAT Cloud account and linked sign-in identity", ""),
                info("account.delete.deleted.entitlement", "Early Access and managed E2EE relay entitlement", ""),
                info("account.delete.deleted.push", "Remote push tokens and mesh account binding", ""),
                info(
                    "account.delete.deleted.offline",
                    "Offline computers may keep local sessions until they reconnect or you sign out locally.",
                    "",
                ),
                title = "Permanently deleted",
            ),
        )
        add(
            section(
                info("account.delete.kept.projects", "Local projects and git repositories", ""),
                info(
                    "account.delete.kept.history",
                    "Local thread history in ~/.goat2 (unless you delete local files separately)",
                    "",
                ),
                title = "Stays on your computer",
            ),
        )
        if (runs > 0) {
            add(
                section(
                    title = "$runs active agent run(s) on this computer",
                    footer = "Active runs will keep working locally, but cloud relay and remote sync will disconnect immediately.",
                ),
            )
        }
        if (snapshot.account.deletionSteps.isNotEmpty()) {
            val stepRows = snapshot.account.deletionSteps.mapIndexed { idx, step ->
                info(
                    "account.delete.step.$idx.${step.step}",
                    SettingsAccountDeletion.stepLabel(step.step),
                    SettingsAccountDeletion.stepDetailText(step),
                )
            }
            add(section(*stepRows.toTypedArray(), title = "Deletion steps"))
        }
    }
    return SettingsPage(SettingsRoute.ACCOUNT_DELETE, SettingsAccountDeletion.title(pending), blocks)
}

/** The whole deletion on trygoat.ai, which needs no computer. */
internal fun deletionOnWebsite() = section(
    SettingsControl.Action(
        id = SettingsControlIds.ACCOUNT_DELETE_WEBSITE,
        label = "Delete account",
        subtitle = "Permanently delete your GOAT Cloud account, relay access, and bindings.",
        destructive = true,
        effect = SettingsActionEffect.External("url:" + LegalDocumentUrl.ACCOUNT_DELETION_URL),
    ),
)

internal fun account(snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi): SettingsPage =
    accountModel(snapshot, ui, busyAction = null)

/** RN SettingsAccountRouteScreen.tsx:269-548 model across unpaired, loading, error, pending-deletion, deleted, signed-in, and danger-zone states. */
internal fun accountModel(
    snapshot: SettingsSuiteSnapshot,
    ui: SettingsPageUi,
    busyAction: SettingsAccountBusyAction? = null,
): SettingsPage {
    val primaryEnv = SettingsAccountDeletion.primaryEnvironment(snapshot.environments)
    if (primaryEnv == null) {
        return page(
            SettingsRoute.ACCOUNT,
            listOf(
                section(
                    SettingsControl.Action(
                        id = "account.pairMachine",
                        label = "Pair a machine",
                        effect = SettingsActionEffect.Navigate(SettingsRoute.PAIRED_HOSTS),
                    ),
                ),
            ),
            emptyTitle = "No paired machine connected",
            emptyDetail = "Pair a GOAT 2 computer first to view your account or manage mesh binding. You can delete your account without one.",
        )
    }
    val account = snapshot.account
    val machineLabel = primaryEnv.label.ifBlank { account.machineName }
    val sections = buildList {
        if (account.statusLoading && !account.statusLoaded) {
            add(section(info("account.loading", "Checking account status\u2026", ""), title = "Account"))
        }
        account.statusError?.let { errorMsg ->
            add(
                section(
                    info("account.error", errorMsg.ifBlank { "Could not load account status." }, ""),
                    SettingsControl.Action(
                        id = SettingsControlIds.ACCOUNT_REFRESH,
                        label = "Retry",
                        enabled = !account.statusLoading,
                    ),
                ),
            )
        }
        if (account.statusLoaded && account.deletionPending) {
            val pendingControls = buildList {
                account.pendingDeletionEmail?.takeIf { it.isNotBlank() }?.let { email ->
                    add(info("account.pending.email", "Email", email))
                }
                account.pendingDeletionAccountId?.takeIf { it.isNotBlank() }?.let { rawId ->
                    add(info("account.pending.id", "Account ID", SettingsAccountState.maskAccountId(rawId)))
                }
                add(
                    SettingsControl.Action(
                        id = "account.retryDeletion",
                        label = "Retry completing deletion",
                        destructive = true,
                        effect = SettingsActionEffect.Navigate(SettingsRoute.ACCOUNT_DELETE),
                    ),
                )
            }
            add(
                section(
                    *pendingControls.toTypedArray(),
                    title = "Account deletion pending",
                    footer = "A previous account deletion did not finish remotely. Your local state was preserved so you can retry safely.",
                ),
            )
        }
        if (account.deleted && !account.signedIn && !account.deletionPending) {
            val warnings = account.partialWarnings.mapIndexed { idx, warn ->
                info("account.deleted.warn.$idx", SettingsAccountFormat.warningLine(warn), "")
            }
            add(
                section(
                    *warnings.toTypedArray(),
                    title = "Account deleted",
                    footer = "Your GOAT Cloud account has been permanently deleted. Local projects and threads on your computer were kept.",
                ),
            )
        }
        if (account.statusLoaded && account.signedIn && !account.deletionPending) {
            val identity = buildList {
                add(info("account.name", "Name", account.displayName))
                if (account.email.isNotBlank()) add(info("account.email", "Email", account.email))
                add(info("account.id", "Account ID", account.maskedAccountId(ui.revealAccountId)))
                add(info("account.provider", "Provider", SettingsAccountFormat.providerLabel(account.providerLabel)))
                if (account.hasEarlyAccess) {
                    add(info("account.earlyAccess", "Early access & relay", account.plan.label))
                }
                add(info("account.mesh", "Mesh binding", if (account.meshBound) "Bound to account" else "Not bound"))
                add(info("account.machine", "Paired machine", machineLabel))
            }
            add(section(*identity.toTypedArray()))

            val signOut = SettingsConfirmation.SignOut(account.displayName.ifBlank { account.email.ifBlank { "this account" } }, machineLabel)
            add(
                section(
                    SettingsControl.Action(
                        id = SettingsControlIds.ACCOUNT_SIGN_OUT,
                        label = if (busyAction == SettingsAccountBusyAction.LOGOUT) "Signing out\u2026" else "Sign out",
                        subtitle = "Signs out this machine only; local projects and threads stay.",
                        effect = SettingsActionEffect.Confirm(signOut),
                        destructive = true,
                        enabled = busyAction == null,
                    ),
                    SettingsControl.Action(
                        id = SettingsControlIds.ACCOUNT_REFRESH,
                        label = "Refresh status",
                        enabled = !account.statusLoading && busyAction == null,
                    ),
                    title = "Session",
                ),
            )

            add(
                section(
                    *webSessionControls(snapshot),
                    title = "Active web sessions",
                    footer = "Temporary read-only browser logins approved from this phone.",
                ),
            )

            add(
                section(
                    *deviceControls(snapshot),
                    title = "Paired devices",
                    footer = "1-tap revocation immediately removes a device and rotates account keys.",
                ),
            )
        } else if (account.statusLoaded && !account.signedIn && !account.deletionPending) {
            add(
                section(
                    info(
                        "account.signedOut",
                        "Not signed in",
                        "Sign in on your GOAT desktop app to connect your cloud account and relay.",
                    ),
                    footer = if (account.deletionHold) {
                        "Cloud relay remains disconnected on this machine until you sign in again."
                    } else {
                        null
                    },
                ),
            )
        }

        if (account.statusLoaded && !account.deletionPending && (account.signedIn || account.meshBound)) {
            val afterDeletionUnbindOnly = SettingsAccountFormat.afterDeletionUnbindOnly(account)
            val unbind = SettingsConfirmation.UnbindMesh(machineLabel)
            val dangerControls = buildList {
                if (account.meshBound) {
                    val unbindLabel = when {
                        busyAction == SettingsAccountBusyAction.UNBIND -> "Unbinding mesh\u2026"
                        afterDeletionUnbindOnly -> "Finish unbinding mesh"
                        else -> "Unbind mesh from account"
                    }
                    val unbindSubtitle = if (afterDeletionUnbindOnly) {
                        "Your cloud account is deleted. Finish clearing the remaining mesh binding on this computer."
                    } else {
                        "Detaches your mesh from this cloud account and signs out this machine."
                    }
                    add(
                        SettingsControl.Action(
                            id = SettingsControlIds.ACCOUNT_UNBIND,
                            label = unbindLabel,
                            subtitle = unbindSubtitle,
                            effect = SettingsActionEffect.Confirm(unbind),
                            destructive = true,
                            enabled = busyAction == null,
                        ),
                    )
                }
                if (!afterDeletionUnbindOnly) {
                    add(
                        SettingsControl.Navigate(
                            id = SettingsControlIds.ACCOUNT_DELETE,
                            label = "Delete account",
                            route = SettingsRoute.ACCOUNT_DELETE,
                            value = "Permanently delete your GOAT Cloud account, relay access, and bindings.",
                        ),
                    )
                }
            }
            if (dangerControls.isNotEmpty()) {
                add(section(*dangerControls.toTypedArray(), title = "Danger zone"))
            }
        }
    }
    return page(SettingsRoute.ACCOUNT, sections)
}

internal fun webSessionControls(snapshot: SettingsSuiteSnapshot): Array<SettingsControl> {
    snapshot.webSessionsError?.let { return arrayOf(info("account.webSessions.error", it, "")) }
    if (snapshot.webSessions.isEmpty()) {
        return arrayOf(info("account.webSessions.empty", "No active temporary web sessions.", ""))
    }
    return snapshot.webSessions.map { session ->
        val details = listOfNotNull(session.browserLabel, session.ipRegion)
            .filter { it.isNotBlank() }
            .joinToString(" \u00b7 ")
            .ifBlank { "Temporary browser" }
        val status = (if (session.connected) "Connected" else "Idle") + " \u00b7 " + session.remainingLabel
        info("account.webSession." + session.sessionId, session.origin, "$details \u00b7 $status")
    }.toTypedArray()
}

internal fun deviceControls(snapshot: SettingsSuiteSnapshot): Array<SettingsControl> {
    val active = snapshot.devices.filter { !it.isCurrent && !it.revoked }
    if (active.isEmpty()) {
        return arrayOf(info("account.devices.empty", "Paired devices", "No other paired phones or mesh computers listed."))
    }
    val ordered = active.filter { it.isMeshComputer } + active.filter { !it.isMeshComputer }
    return ordered.map { device ->
        SettingsControl.Action(
            id = "account.revoke." + device.id,
            label = "Revoke",
            subtitle = device.displayName + " \u00b7 " + device.subtitle(),
            destructive = true,
            enabled = true,
            effect = SettingsActionEffect.Confirm(SettingsConfirmation.RevokeDevice(device.id, device.displayName)),
        )
    }.toTypedArray()
}

internal fun machines(snapshot: SettingsSuiteSnapshot): SettingsPage {
    // RN SettingsEnvironmentsRouteScreen.tsx:107-310: unpaired empty copy, Change machine, Hub card, machine rows, Advanced.
    if (snapshot.machines.isEmpty()) {
        return page(
            SettingsRoute.PAIRED_HOSTS,
            listOf(
                section(
                    SettingsControl.Action(
                        SettingsControlIds.PAIR_MACHINE,
                        "Pair a machine",
                        effect = SettingsActionEffect.External("pair.machine"),
                    ),
                ),
            ),
            emptyTitle = "No machine paired",
            emptyDetail = "Pair this phone with a computer running GOAT to reach its bots, threads, and approvals here.",
        )
    }
    val online = snapshot.machines.count { it.online }
    val hub = snapshot.machines.firstOrNull { it.isHub }
    val pairingLabel = if (hub != null) "Change machine" else "Pair a machine"
    val sections = buildList {
        add(
            section(
                SettingsControl.Action(
                    id = SettingsControlIds.PAIR_MACHINE,
                    label = pairingLabel,
                    subtitle = hub?.label,
                    effect = SettingsActionEffect.External("pair.machine"),
                ),
            ),
        )
        if (snapshot.machines.size > 1 || hub == null) {
            add(
                section(
                    info("machines.hub", "Main computer", hub?.label ?: "No main computer selected"),
                    info("machines.fleet", "Fleet", "Fleet $online/${snapshot.machines.size} online"),
                    title = "Main computer",
                    footer = "Always-on primary machine that coordinates your fleet, mobile sync, and bots.",
                ),
            )
        }
        val machineRows = snapshot.machines.map { machine ->
            SettingsControl.Action(
                id = "machines.env." + machine.id,
                label = machine.label,
                subtitle = machineRowSubtitle(machine, showHubBadge = snapshot.machines.size >= 2 && machine.isHub),
                effect = SettingsActionEffect.External(ENVIRONMENT_DETAIL_EXTERNAL_PREFIX + machine.id),
            )
        }
        add(section(*machineRows.toTypedArray()))
        add(
            section(
                SettingsControl.Action(
                    id = "machines.pairAnother",
                    label = "Pair another machine",
                    effect = SettingsActionEffect.External("pair.machine"),
                ),
                title = "Advanced",
            ),
        )
        val routingChoices = snapshot.machines.map { machine ->
            choice(
                id = PR_ROUTING_CONTROL_PREFIX + machine.id,
                label = machine.label,
                options = SettingsPullRequestRouting.entries.map { it.label },
                selected = selected(SettingsPullRequestRouting.entries, machine.pullRequestRouting),
            )
        }
        add(
            section(
                *routingChoices.toTypedArray(),
                title = "Pull request routing",
                footer = "Choose environments you trust to share PR data and use each other's source control access. Enable both environments. This applies only to this client.",
            ),
        )
    }
    return page(SettingsRoute.PAIRED_HOSTS, sections)
}

internal fun machineRowSubtitle(machine: SettingsMachine, showHubBadge: Boolean): String = buildList {
    if (showHubBadge) add("Main computer")
    machine.displayUrl?.takeIf { it.isNotBlank() }?.let(::add)
    add(if (machine.online) "Connected" else "Offline")
}.joinToString(" \u00b7 ")

internal fun hubDevices(snapshot: SettingsSuiteSnapshot): SettingsPage {
    // RN SettingsHubNodesRouteScreen.tsx:131-141,278,439-445: empty state copy when no hub or no devices.
    val rows = snapshot.hubDevices.map { device ->
        info("hub." + device.id, device.label, if (device.connected) "Connected" else "Not connected")
    }
    val hasConnectedHub = snapshot.environments.any { it.connected }
    return page(
        SettingsRoute.HUB_DEVICES,
        listOf(
            section(
                *rows.toTypedArray(),
            ),
        ),
        emptyTitle = if (rows.isEmpty()) "No devices added yet." else null,
        emptyDetail = if (rows.isEmpty()) {
            if (hasConnectedHub) {
                "Add devices from the computer's Settings on desktop or web."
            } else {
                "Select a connected computer in Settings to see its devices."
            }
        } else {
            null
        },
    )
}
