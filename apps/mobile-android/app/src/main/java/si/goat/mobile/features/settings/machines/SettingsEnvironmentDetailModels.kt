package si.goat.mobile.features.settings.machines

import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.account.machines
import si.goat.mobile.features.settings.pages.providers

/**
 * Pure models, hub candidacy policy, maintenance guards, and preview store for
 * SettingsEnvironmentDetail (RN SettingsEnvironmentDetailRouteScreen.tsx,
 * WorktreeCleanupSection.tsx, environment-maintenance.ts, hubPolicy.ts).
 */

enum class MachineFormFactor { LAPTOP, DESKTOP, SERVER, UNKNOWN }

enum class MobileHubDisabledReason { ALREADY_HUB, DISABLED, OUTDATED, OFFLINE }

data class EnvironmentDetailSummary(
    val environmentId: String,
    val label: String,
    val connected: Boolean,
    val enabled: Boolean,
    val machineKind: String? = null,
    val outdated: Boolean = false,
)

data class MobileHubCandidateEvaluation(
    val isCurrentHub: Boolean,
    val canSetAsHub: Boolean,
    val disabledReason: MobileHubDisabledReason?,
    val sleepProne: Boolean,
    val requiresHandoffConfirm: Boolean,
    val currentHubOffline: Boolean,
)

data class HubConfirmDialogCopy(
    val title: String,
    val message: String,
    val confirmLabel: String = "Set as main computer",
    val cancelLabel: String = "Cancel",
)

data class ServerUpdateConfirmCopy(
    val targetVersion: String,
    val title: String,
    val message: String,
    val confirmLabel: String = "Update",
    val cancelLabel: String = "Cancel",
)

data class EnvironmentCapabilities(
    val storageCleanup: Boolean = true,
    val serverSelfUpdate: String? = "binary",
    val desktopAppUpdate: Boolean = false,
    val serverUpdateThreadContinuation: Boolean = false,
)

data class EnvironmentServerUpdateState(
    val status: String = "idle", // idle | running | failed
    val stage: String? = null, // downloading | resuming
    val message: String? = null,
)

data class EnvironmentProviderAdvisory(
    val status: String, // up_to_date | behind_latest
    val latestVersion: String? = null,
    val canUpdate: Boolean = false,
)

data class EnvironmentProviderUpdateState(
    val status: String = "idle", // idle | queued | running | failed
    val message: String? = null,
)

data class EnvironmentProviderInfo(
    val instanceId: String,
    val driver: String,
    val displayName: String? = null,
    val enabled: Boolean = true,
    val installed: Boolean = true,
    val availability: String = "available", // available | unavailable
    val version: String? = null,
    val status: String = "ready",
    /** The computer's own answer: authenticated, unauthenticated or unknown. Null when it has not probed this provider. */
    val authStatus: String? = null,
    val authSourceInstanceId: String? = null,
    val versionAdvisory: EnvironmentProviderAdvisory? = null,
    val compatibilityLatestStatus: String? = null,
    val compatibilityMessage: String? = null,
    val unavailableReason: String? = null,
    val message: String? = null,
    val updateState: EnvironmentProviderUpdateState? = null,
) {
    /** Installed here, but the sign-in is missing or expired. */
    val needsSignIn: Boolean
        get() = installed && if (authSourceInstanceId != null && authSourceInstanceId != instanceId) {
            status != "ready"
        } else {
            authStatus == "unauthenticated"
        }
}

data class WorktreeCleanupSettings(
    val worktreeKeepRecent: Int? = null,
    val worktreeAfterDays: Int? = 14,
    val worktreeOnArchive: Boolean = true,
    val worktreeSnapshotChanges: Boolean = true,
    val worktreeSnapshotDays: Int? = 30,
    val worktreeCleanupPreview: Boolean = true,
)

data class WorktreeCleanupPatch(
    val hasWorktreeKeepRecent: Boolean = false,
    val worktreeKeepRecent: Int? = null,
    val hasWorktreeAfterDays: Boolean = false,
    val worktreeAfterDays: Int? = null,
    val worktreeOnArchive: Boolean? = null,
    val worktreeSnapshotChanges: Boolean? = null,
    val hasWorktreeSnapshotDays: Boolean = false,
    val worktreeSnapshotDays: Int? = null,
    val worktreeCleanupPreview: Boolean? = null,
) {
    fun applyTo(current: WorktreeCleanupSettings): WorktreeCleanupSettings = current.copy(
        worktreeKeepRecent = if (hasWorktreeKeepRecent) worktreeKeepRecent else current.worktreeKeepRecent,
        worktreeAfterDays = if (hasWorktreeAfterDays) worktreeAfterDays else current.worktreeAfterDays,
        worktreeOnArchive = worktreeOnArchive ?: current.worktreeOnArchive,
        worktreeSnapshotChanges = worktreeSnapshotChanges ?: current.worktreeSnapshotChanges,
        worktreeSnapshotDays = if (hasWorktreeSnapshotDays) worktreeSnapshotDays else current.worktreeSnapshotDays,
        worktreeCleanupPreview = worktreeCleanupPreview ?: current.worktreeCleanupPreview,
    )
}

/** Matches packages/contracts/src/storageCleanupSettings.ts:106-114. */
val WORKTREE_CLEANUP_OFF = WorktreeCleanupPatch(
    hasWorktreeKeepRecent = true,
    worktreeKeepRecent = null,
    hasWorktreeAfterDays = true,
    worktreeAfterDays = null,
    worktreeOnArchive = false,
)

data class WorktreeCleanupPreview(
    val id: String,
    val plannedCount: Int,
    val seenAt: String? = null,
)

enum class EnvironmentDirectMode(val label: String) {
    OFF("Off (relay only)"),
    TAILNET("Tailnet direct"),
    LAN_AND_TAILNET("LAN + Tailnet"),
}

data class EnvironmentDirectAddress(
    val address: String,
    val networkLabel: String = "LAN",
    val addedOnPhone: Boolean = true,
)

data class EnvironmentDirectConnectionState(
    val activePath: String = "Relay", // "Direct" | "Relay"
    val causeCode: String? = null,
    val relays: List<String> = emptyList(),
    val directMode: EnvironmentDirectMode = EnvironmentDirectMode.LAN_AND_TAILNET,
    val listenerError: String? = null,
    val listenerAddress: String? = null,
    val savedAddresses: List<EnvironmentDirectAddress> = emptyList(),
    /** Null while this phone cannot tell yet. */
    val diagnosis: DirectDiagnosis? = null,
    val zeroDirectCause: ZeroDirectCause? = null,
    val modeNotes: List<DirectModeNote> = emptyList(),
    /** False when the computer is connected and does not say which direct mode it uses. */
    val modeReported: Boolean = true,
)

data class EnvironmentDetailData(
    val environmentId: String,
    val label: String,
    val displayUrl: String? = null,
    val connected: Boolean = true,
    val enabled: Boolean = true,
    val isRelayManaged: Boolean = false,
    val outdated: Boolean = false,
    val machineKind: String? = null,
    val localEnvironmentCount: Int = 1,
    val currentHub: EnvironmentDetailSummary? = null,
    val sessionAuthenticated: Boolean = true,
    val sessionFailed: Boolean = false,
    val canMaintain: Boolean = true,
    val canManageProviders: Boolean = true,
    val canRead: Boolean = true,
    val canUpdateSettings: Boolean = true,
    /** What the computer lets this phone do. Null while it has not said. */
    val permissions: Set<PhonePermission>? = null,
    val memoryReachable: Boolean = false,
    val hasConfig: Boolean = true,
    val serverVersion: String = "",
    val capabilities: EnvironmentCapabilities = EnvironmentCapabilities(),
    val updateState: EnvironmentServerUpdateState = EnvironmentServerUpdateState(),
    val worktreeCleanup: WorktreeCleanupSettings = WorktreeCleanupSettings(),
    val worktreePreview: WorktreeCleanupPreview? = null,
    val providers: List<EnvironmentProviderInfo> = emptyList(),
    val directConnection: EnvironmentDirectConnectionState = EnvironmentDirectConnectionState(),
    /** The last update check of this machine, or null when none has run. */
    val updateReport: EnvironmentUpdateReport? = null,
) {
    fun toSummary(): EnvironmentDetailSummary = EnvironmentDetailSummary(
        environmentId = environmentId,
        label = label,
        connected = connected,
        enabled = enabled,
        machineKind = machineKind,
        outdated = outdated,
    )
}

private val LAPTOP_PATTERN = Regex(
    """\b(macbook|laptop|notebook|thinkpad|xps|ultrabook|surface\s*laptop|chromebook|zenbook|gram)\b""",
    RegexOption.IGNORE_CASE,
)
private val DESKTOP_PATTERN = Regex(
    """\b(mac\s*studio|mac\s*mini|mac\s*pro|imac|desktop|workstation|studio)\b""",
    RegexOption.IGNORE_CASE,
)
private val SERVER_PATTERN = Regex(
    """\b(server|linux|ubuntu|debian|fedora|arch|nixos|vm|vps|cloud|node|box|rack|homelab|nas|docker|lidge|pen-cc)\b""",
    RegexOption.IGNORE_CASE,
)

/** Matches packages/goat2-client/src/hubPolicy.ts:20-42. */
fun classifyMachineFormFactor(name: String, machineKind: String? = null): MachineFormFactor {
    val normalized = machineKind?.trim()?.lowercase().orEmpty()
    if (normalized == "laptop") return MachineFormFactor.LAPTOP
    if (normalized in setOf("desktop", "imac", "studio", "mini")) return MachineFormFactor.DESKTOP
    if (normalized in setOf("server", "linux", "cloud", "vm")) return MachineFormFactor.SERVER
    val trimmed = name.trim()
    return when {
        LAPTOP_PATTERN.containsMatchIn(trimmed) -> MachineFormFactor.LAPTOP
        DESKTOP_PATTERN.containsMatchIn(trimmed) -> MachineFormFactor.DESKTOP
        SERVER_PATTERN.containsMatchIn(trimmed) -> MachineFormFactor.SERVER
        else -> MachineFormFactor.UNKNOWN
    }
}

fun isSleepProneMachine(name: String, machineKind: String? = null): Boolean =
    classifyMachineFormFactor(name, machineKind) == MachineFormFactor.LAPTOP

/** Matches packages/goat2-client/src/hubPolicy.ts:339-369. */
fun evaluateMobileHubCandidate(
    target: EnvironmentDetailSummary,
    currentHub: EnvironmentDetailSummary?,
): MobileHubCandidateEvaluation {
    val isCurrentHub = currentHub != null && currentHub.environmentId == target.environmentId
    val sleepProne = isSleepProneMachine(target.label, target.machineKind)
    val currentHubOffline = currentHub != null && (!currentHub.enabled || !currentHub.connected)
    val disabledReason = when {
        isCurrentHub -> MobileHubDisabledReason.ALREADY_HUB
        !target.enabled -> MobileHubDisabledReason.DISABLED
        target.outdated -> MobileHubDisabledReason.OUTDATED
        !target.connected -> MobileHubDisabledReason.OFFLINE
        else -> null
    }
    return MobileHubCandidateEvaluation(
        isCurrentHub = isCurrentHub,
        canSetAsHub = disabledReason == null,
        disabledReason = disabledReason,
        sleepProne = sleepProne,
        requiresHandoffConfirm = currentHub != null && !isCurrentHub,
        currentHubOffline = currentHubOffline,
    )
}

const val HUB_LAPTOP_WARNING =
    "Laptops sleep when closed. The main computer works best when it is always on, like a Mac Studio, Mac mini, or Linux server."

/** Matches RN SettingsEnvironmentDetailRouteScreen.tsx:148-167. */
fun hubConfirmDialogCopy(
    targetName: String,
    currentHubName: String?,
    evaluation: MobileHubCandidateEvaluation,
): HubConfirmDialogCopy {
    val current = currentHubName ?: "your current main computer"
    val base = if (evaluation.currentHubOffline) {
        "$current is currently offline. Make $targetName your main computer? $current stays saved on this phone and will reconnect when it returns."
    } else {
        "Change your main computer from $current to $targetName? $current stays saved on this phone and active threads finish where they started."
    }
    val body = if (evaluation.sleepProne) "$base\n\n$HUB_LAPTOP_WARNING" else base
    return HubConfirmDialogCopy(
        title = "Set $targetName as main computer?",
        message = body,
    )
}

/** Matches RN SettingsEnvironmentDetailRouteScreen.tsx:332-336. */
fun hubDisabledReasonCopy(reason: MobileHubDisabledReason): String = when (reason) {
    MobileHubDisabledReason.DISABLED -> "Enable this machine before setting it as main computer."
    MobileHubDisabledReason.OUTDATED -> "Update GOAT on this machine before setting it as main computer."
    MobileHubDisabledReason.OFFLINE, MobileHubDisabledReason.ALREADY_HUB ->
        "Connect this machine before setting it as main computer."
}

/** Matches packages/shared/src/authScopeOptions.ts:116-129. */
fun sessionPermissionsUnavailableMessage(
    connected: Boolean,
    failed: Boolean,
    rejected: Boolean,
): String = when {
    !connected -> "Connect to this environment to view this session\u2019s permissions."
    rejected -> "This environment did not accept your session. Reconnect to try again."
    failed -> "Could not verify your permissions. Retrying automatically."
    else -> "Checking permissions\u2026"
}

/** Matches RN features/settings/environment-maintenance.ts:17-39. */
fun supportsEnvironmentUpdate(capabilities: EnvironmentCapabilities): Boolean =
    capabilities.serverSelfUpdate != null &&
        (capabilities.serverSelfUpdate != "desktop-managed" || capabilities.desktopAppUpdate)

fun canUpdateEnvironmentProvider(provider: EnvironmentProviderInfo): Boolean {
    val compatibility = provider.compatibilityLatestStatus
    val advisory = provider.versionAdvisory
    val updateStatus = provider.updateState?.status
    return provider.installed &&
        provider.availability != "unavailable" &&
        advisory?.status == "behind_latest" &&
        advisory.canUpdate &&
        advisory.latestVersion != null &&
        compatibility != "broken" &&
        compatibility != "unsupported" &&
        updateStatus != "running" &&
        updateStatus != "queued"
}

/** Matches RN WorktreeCleanupSection.tsx:54-65: blank -> null; otherwise integer in 1..maximum. */
fun parseWorktreeCleanupNumber(raw: String, maximum: Int): Result<Int?> {
    val trimmed = raw.trim()
    if (trimmed.isEmpty()) return Result.success(null)
    val parsed = trimmed.toIntOrNull()
    return if (parsed != null && parsed in 1..maximum) {
        Result.success(parsed)
    } else {
        Result.failure(IllegalArgumentException("Enter a whole number between 1 and $maximum."))
    }
}

/** Preview store backing the Preview machines for PreviewSettingsSuiteService. */
internal class SettingsEnvironmentDetailPreviewStore(
    private val snapshotProvider: () -> SettingsSuiteSnapshot,
    private val snapshotUpdater: (SettingsSuiteSnapshot) -> Unit,
) {
    private val details = linkedMapOf<String, EnvironmentDetailData>()
    private val availableUpdates = mutableMapOf(
        "env-studio" to null,
        "env-build" to "2.0.1",
    )
    private var initialized = false

    private fun ensureSeeded() {
        if (initialized) return
        initialized = true
        val snap = snapshotProvider()
        val hubId = snap.machines.firstOrNull { it.isHub }?.id ?: snap.environments.firstOrNull()?.id
        snap.environments.forEach { env ->
            val machine = snap.machines.firstOrNull { it.id == env.id }
            val isStudio = env.id == "env-studio"
            details[env.id] = EnvironmentDetailData(
                environmentId = env.id,
                label = env.label,
                displayUrl = env.displayUrl ?: machine?.displayUrl,
                connected = env.connected,
                enabled = true,
                machineKind = if (isStudio) "desktop" else "server",
                localEnvironmentCount = snap.environments.size,
                memoryReachable = env.memoryReachable,
                serverVersion = "2.0.0",
                capabilities = EnvironmentCapabilities(
                    storageCleanup = true,
                    serverSelfUpdate = "binary",
                    desktopAppUpdate = false,
                    serverUpdateThreadContinuation = true,
                ),
                worktreeCleanup = WorktreeCleanupSettings(
                    worktreeKeepRecent = if (isStudio) 10 else null,
                    worktreeAfterDays = 14,
                    worktreeOnArchive = true,
                    worktreeSnapshotChanges = true,
                    worktreeSnapshotDays = 30,
                    worktreeCleanupPreview = true,
                ),
                worktreePreview = if (isStudio) WorktreeCleanupPreview("preview-1", plannedCount = 2, seenAt = null) else null,
                providers = listOf(
                    EnvironmentProviderInfo(
                        instanceId = "codex",
                        driver = "codex",
                        displayName = "Codex",
                        enabled = true,
                        installed = true,
                        version = "1.2.0",
                        status = "ready",
                        versionAdvisory = if (isStudio) {
                            EnvironmentProviderAdvisory("behind_latest", latestVersion = "1.3.0", canUpdate = true)
                        } else {
                            EnvironmentProviderAdvisory("up_to_date", latestVersion = "1.2.0", canUpdate = false)
                        },
                    ),
                    EnvironmentProviderInfo(
                        instanceId = "claude",
                        driver = "claude",
                        displayName = "Claude",
                        enabled = true,
                        installed = true,
                        version = "2.1.0",
                        status = "ready",
                    ),
                ),
            )
        }
        syncCurrentHub(hubId)
    }

    private fun syncCurrentHub(hubId: String?) {
        val localCount = details.values.count { !it.isRelayManaged }
        val hubSummary = hubId?.let { details[it]?.toSummary() }
        details.keys.toList().forEach { id ->
            val entry = details[id] ?: return@forEach
            details[id] = entry.copy(localEnvironmentCount = localCount, currentHub = hubSummary)
        }
        val snap = snapshotProvider()
        val updatedMachines = snap.machines.map { m ->
            val detail = details[m.id]
            m.copy(
                isHub = m.id == hubId,
                online = detail?.let { it.connected && it.enabled } ?: m.online,
            )
        }.filter { it.id in details }
        val updatedEnvs = snap.environments.mapNotNull { e ->
            val detail = details[e.id] ?: return@mapNotNull null
            e.copy(connected = detail.connected && detail.enabled)
        }
        snapshotUpdater(
            snap.copy(
                machines = updatedMachines,
                environments = updatedEnvs,
                hubInputs = snap.hubInputs.copy(pairedCount = updatedEnvs.size, fleetCount = updatedEnvs.size),
            ),
        )
    }

    fun load(environmentId: String): M4CResult<EnvironmentDetailData?> {
        ensureSeeded()
        return M4CResult.Success(details[environmentId])
    }

    fun setAsHub(environmentId: String): M4CResult<EnvironmentDetailData> {
        ensureSeeded()
        val target = details[environmentId] ?: return M4CResult.Failure(M4CServiceError.NotFound("Environment"))
        val eval = evaluateMobileHubCandidate(target.toSummary(), target.currentHub)
        if (!eval.canSetAsHub) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed(hubDisabledReasonCopy(eval.disabledReason!!)))
        }
        syncCurrentHub(environmentId)
        return M4CResult.Success(details.getValue(environmentId))
    }

    fun reconnect(environmentId: String): M4CResult<EnvironmentDetailData> {
        ensureSeeded()
        val target = details[environmentId] ?: return M4CResult.Failure(M4CServiceError.NotFound("Environment"))
        details[environmentId] = target.copy(connected = true, enabled = true)
        syncCurrentHub(target.currentHub?.environmentId)
        return M4CResult.Success(details.getValue(environmentId))
    }

    fun setEnabled(environmentId: String, enabled: Boolean): M4CResult<EnvironmentDetailData> {
        ensureSeeded()
        val target = details[environmentId] ?: return M4CResult.Failure(M4CServiceError.NotFound("Environment"))
        details[environmentId] = target.copy(enabled = enabled, connected = if (enabled) target.connected else false)
        syncCurrentHub(target.currentHub?.environmentId)
        return M4CResult.Success(details.getValue(environmentId))
    }

    fun remove(environmentId: String): M4CResult<Unit> {
        ensureSeeded()
        if (details.remove(environmentId) == null) {
            return M4CResult.Failure(M4CServiceError.NotFound("Environment"))
        }
        val nextHub = details.values.firstOrNull { !it.isRelayManaged }?.environmentId
        syncCurrentHub(nextHub)
        return M4CResult.Success(Unit)
    }

    fun updateWorktreeCleanup(environmentId: String, patch: WorktreeCleanupPatch): M4CResult<EnvironmentDetailData> {
        ensureSeeded()
        val target = details[environmentId] ?: return M4CResult.Failure(M4CServiceError.NotFound("Environment"))
        val nextSettings = patch.applyTo(target.worktreeCleanup)
        val clearedPreview = if (patch == WORKTREE_CLEANUP_OFF) null else target.worktreePreview
        val updated = target.copy(worktreeCleanup = nextSettings, worktreePreview = clearedPreview)
        details[environmentId] = updated
        return M4CResult.Success(updated)
    }

    fun respondWorktreeCleanupPreview(
        environmentId: String,
        previewId: String,
        response: String,
    ): M4CResult<EnvironmentDetailData> {
        ensureSeeded()
        val target = details[environmentId] ?: return M4CResult.Failure(M4CServiceError.NotFound("Environment"))
        val preview = target.worktreePreview
        if (preview == null || preview.id != previewId) {
            return M4CResult.Success(target)
        }
        val updated = when (response) {
            "seen" -> target.copy(worktreePreview = preview.copy(seenAt = "2026-12-19T00:00:00Z"))
            "confirm" -> target.copy(worktreePreview = null)
            else -> target
        }
        details[environmentId] = updated
        return M4CResult.Success(updated)
    }

    fun checkUpdate(environmentId: String): M4CResult<String?> {
        ensureSeeded()
        if (environmentId !in details) return M4CResult.Failure(M4CServiceError.NotFound("Environment"))
        return M4CResult.Success(availableUpdates[environmentId])
    }

    fun updateServer(environmentId: String, targetVersion: String): M4CResult<EnvironmentDetailData> {
        ensureSeeded()
        val target = details[environmentId] ?: return M4CResult.Failure(M4CServiceError.NotFound("Environment"))
        val updated = target.copy(
            serverVersion = targetVersion,
            outdated = false,
            updateState = EnvironmentServerUpdateState(status = "idle"),
        )
        details[environmentId] = updated
        availableUpdates[environmentId] = null
        return M4CResult.Success(updated)
    }

    fun refreshProviders(environmentId: String): M4CResult<EnvironmentDetailData> {
        ensureSeeded()
        val target = details[environmentId] ?: return M4CResult.Failure(M4CServiceError.NotFound("Environment"))
        return M4CResult.Success(target)
    }

    fun updateProvider(environmentId: String, driver: String, instanceId: String): M4CResult<EnvironmentDetailData> {
        ensureSeeded()
        val target = details[environmentId] ?: return M4CResult.Failure(M4CServiceError.NotFound("Environment"))
        val providers = target.providers.map { provider ->
            if (provider.instanceId == instanceId && provider.driver == driver) {
                val nextVersion = provider.versionAdvisory?.latestVersion ?: provider.version
                provider.copy(
                    version = nextVersion,
                    versionAdvisory = EnvironmentProviderAdvisory("up_to_date", latestVersion = nextVersion, canUpdate = false),
                    updateState = EnvironmentProviderUpdateState(status = "idle"),
                )
            } else {
                provider
            }
        }
        val updated = target.copy(providers = providers)
        details[environmentId] = updated
        return M4CResult.Success(updated)
    }

    fun updateConnectionDetails(
        environmentId: String,
        label: String,
        displayUrl: String?,
    ): M4CResult<EnvironmentDetailData> {
        ensureSeeded()
        val target = details[environmentId] ?: return M4CResult.Failure(M4CServiceError.NotFound("Environment"))
        val cleanLabel = label.trim()
        if (cleanLabel.isEmpty()) return M4CResult.Failure(M4CServiceError.ValidationFailed("Enter a machine label."))
        val cleanUrl = displayUrl?.trim()?.takeIf { it.isNotEmpty() }
        val updated = target.copy(label = cleanLabel, displayUrl = cleanUrl)
        details[environmentId] = updated
        syncCurrentHub(target.currentHub?.environmentId)
        return M4CResult.Success(updated)
    }

    fun probeDirectConnection(environmentId: String): M4CResult<EnvironmentDetailData> {
        ensureSeeded()
        val target = details[environmentId] ?: return M4CResult.Failure(M4CServiceError.NotFound("Environment"))
        val hasSaved = target.directConnection.savedAddresses.isNotEmpty()
        val updated = target.copy(
            directConnection = target.directConnection.copy(
                activePath = if (hasSaved) "Direct" else "Relay",
                causeCode = if (hasSaved) null else target.directConnection.causeCode ?: "mdns_not_found",
            ),
        )
        details[environmentId] = updated
        return M4CResult.Success(updated)
    }

    fun addDirectAddress(environmentId: String, rawAddress: String): M4CResult<EnvironmentDetailData> {
        ensureSeeded()
        val target = details[environmentId] ?: return M4CResult.Failure(M4CServiceError.NotFound("Environment"))
        val trimmed = rawAddress.trim()
        if (trimmed.isEmpty()) return M4CResult.Failure(M4CServiceError.ValidationFailed("Enter an IP address or hostname."))
        if (trimmed.any { it.isWhitespace() } || trimmed.contains("://")) {
            return M4CResult.Failure(
                M4CServiceError.ValidationFailed(
                    "Enter an IP address or hostname without a scheme (for example 100.64.0.10 or studio.ts.net:47022).",
                ),
            )
        }
        if (target.directConnection.savedAddresses.any { it.address.equals(trimmed, ignoreCase = true) }) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("That address is already saved."))
        }
        val networkLabel = when {
            trimmed.contains(".ts.net", ignoreCase = true) -> "MagicDNS"
            trimmed.startsWith("100.") -> "Tailnet"
            else -> "LAN"
        }
        val next = target.directConnection.savedAddresses + EnvironmentDirectAddress(
            address = trimmed,
            networkLabel = networkLabel,
            addedOnPhone = true,
        )
        val updated = target.copy(directConnection = target.directConnection.copy(savedAddresses = next))
        details[environmentId] = updated
        return M4CResult.Success(updated)
    }

    fun removeDirectAddress(environmentId: String, address: String): M4CResult<EnvironmentDetailData> {
        ensureSeeded()
        val target = details[environmentId] ?: return M4CResult.Failure(M4CServiceError.NotFound("Environment"))
        val next = target.directConnection.savedAddresses.filterNot { it.address.equals(address.trim(), ignoreCase = true) }
        val updated = target.copy(directConnection = target.directConnection.copy(savedAddresses = next))
        details[environmentId] = updated
        return M4CResult.Success(updated)
    }
}
