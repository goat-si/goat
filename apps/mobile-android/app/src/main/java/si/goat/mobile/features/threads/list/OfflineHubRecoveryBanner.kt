package si.goat.mobile.features.threads.list

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatPrimaryPillButton
import si.goat.mobile.designsystem.components.GoatSecondaryPillButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** RN `QUIET_RESUME_MS` (`features/home/workspace-connection-status.ts:9`). */
internal const val OFFLINE_HUB_QUIET_RESUME_MS: Long = 5_000L

/** RN `OfflineHubBannerEnvironment` (`features/connection/OfflineHubRecoveryBanner.tsx:16-23`). */
data class OfflineHubBannerEnvironment(
    val environmentId: String,
    val label: String,
    val isOnline: Boolean,
    val isEnabled: Boolean = true,
    val connectionState: String = if (isOnline) "connected" else "error",
    val machineKind: String? = null,
    val serverUpdateRequired: Boolean = false,
)

enum class OfflineHubRecoveryKind {
    NONE,
    HUB_OFFLINE_STANDBY_AVAILABLE,
    HUB_OFFLINE_NO_STANDBY,
    FAILED_OVER_TO_STANDBY,
}

enum class StandbyHubRecovery {
    OFFLINE,
    CHECKING,
    BACK,
}

data class OfflineHubRecoveryState(
    val kind: OfflineHubRecoveryKind,
    val offlineHubId: String? = null,
    val offlineHubLabel: String? = null,
    val activeStandby: OfflineHubBannerEnvironment? = null,
    val recommendedStandby: OfflineHubBannerEnvironment? = null,
    val onlineAlternatives: List<OfflineHubBannerEnvironment> = emptyList(),
)

private val LAPTOP_PATTERN = Regex(
    """\b(macbook|laptop|notebook|thinkpad|xps|ultrabook|surface\s*laptop|chromebook|zenbook|gram)\b""",
    RegexOption.IGNORE_CASE,
)

/** RN `isSleepProneMachine` (`packages/goat2-client/src/hubPolicy.ts:20-42`). */
internal fun isSleepProneMachine(name: String, machineKind: String? = null): Boolean {
    val normalizedKind = machineKind.orEmpty().trim().lowercase()
    if (normalizedKind == "laptop") return true
    if (normalizedKind in setOf("desktop", "imac", "studio", "mini", "server", "linux", "cloud", "vm")) {
        return false
    }
    return LAPTOP_PATTERN.containsMatchIn(name.trim())
}

/** RN `selectHubEnvironmentId` (`features/connection/connectHubIntent.ts:37-47`). */
internal fun selectHubEnvironmentId(
    environments: List<OfflineHubBannerEnvironment>,
    storedHubId: String?,
): String? = environments.firstOrNull { it.environmentId == storedHubId }?.environmentId
    ?: environments.firstOrNull()?.environmentId

/** RN `standbyHubRecovery` (`features/home/workspace-connection-status.ts:38-51`). */
internal fun standbyHubRecovery(
    preferredConnectionState: String?,
    probing: Boolean,
): StandbyHubRecovery = when {
    preferredConnectionState == "connected" -> StandbyHubRecovery.BACK
    probing || preferredConnectionState == "connecting" || preferredConnectionState == "reconnecting" ->
        StandbyHubRecovery.CHECKING
    else -> StandbyHubRecovery.OFFLINE
}

/**
 * Exact 1:1 port of RN `evaluateMobileOfflineHubRecovery`
 * (`packages/goat2-client/src/hubPolicy.ts:375-455`).
 */
internal fun evaluateOfflineHubRecovery(
    catalogReady: Boolean,
    environments: List<OfflineHubBannerEnvironment>,
    preferredHubId: String?,
    activeHubId: String? = null,
    failedOver: Boolean = false,
): OfflineHubRecoveryState {
    if (!catalogReady || environments.isEmpty()) {
        return OfflineHubRecoveryState(OfflineHubRecoveryKind.NONE)
    }

    val preferred = environments.firstOrNull { it.environmentId == preferredHubId }
        ?: environments.firstOrNull()
        ?: return OfflineHubRecoveryState(OfflineHubRecoveryKind.NONE)

    // If the phone itself is offline (all connections report "offline"), no machine is at fault.
    if (environments.all { it.connectionState == "offline" }) {
        return OfflineHubRecoveryState(OfflineHubRecoveryKind.NONE)
    }

    val preferredOnline = preferred.isEnabled && preferred.connectionState == "connected"
    if (preferredOnline && !failedOver) {
        return OfflineHubRecoveryState(OfflineHubRecoveryKind.NONE)
    }

    val onlineAlternatives = environments.filter { env ->
        env.environmentId != preferred.environmentId &&
            env.isEnabled &&
            env.connectionState == "connected" &&
            !env.serverUpdateRequired
    }

    // Prefer desktop/server over sleep-prone laptop for the recommended standby.
    val sortedStandbys = onlineAlternatives.sortedBy { env ->
        if (isSleepProneMachine(env.label, env.machineKind)) 1 else 0
    }

    val activeStandby = if (failedOver && activeHubId != null && activeHubId != preferred.environmentId) {
        onlineAlternatives.firstOrNull { it.environmentId == activeHubId }
    } else {
        null
    }

    if (activeStandby != null) {
        return OfflineHubRecoveryState(
            kind = OfflineHubRecoveryKind.FAILED_OVER_TO_STANDBY,
            offlineHubId = preferred.environmentId,
            offlineHubLabel = preferred.label,
            activeStandby = activeStandby,
            recommendedStandby = activeStandby,
            onlineAlternatives = sortedStandbys,
        )
    }

    if (sortedStandbys.isNotEmpty()) {
        return OfflineHubRecoveryState(
            kind = OfflineHubRecoveryKind.HUB_OFFLINE_STANDBY_AVAILABLE,
            offlineHubId = preferred.environmentId,
            offlineHubLabel = preferred.label,
            activeStandby = null,
            recommendedStandby = sortedStandbys.first(),
            onlineAlternatives = sortedStandbys,
        )
    }

    return OfflineHubRecoveryState(
        kind = OfflineHubRecoveryKind.HUB_OFFLINE_NO_STANDBY,
        offlineHubId = preferred.environmentId,
        offlineHubLabel = preferred.label,
    )
}

/**
 * Honest offline-Hub recovery banner mounted on the Android phone Threads tab
 * (RN `features/home/HomeRouteScreen.tsx:379-396`, `features/connection/OfflineHubRecoveryBanner.tsx:36-214`).
 *
 * `HomeRouteScreen` omits `onRetryHub`, so Retry is never rendered here.
 * "Manage machines" is hidden when `onManageMachines` is null (i.e. `SettingsEnvironments` unregistered).
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun OfflineHubRecoveryBanner(
    catalogReady: Boolean,
    environments: List<OfflineHubBannerEnvironment>,
    preferredHubId: String?,
    onSwitchToMachine: ((String) -> Unit)?,
    onPromoteToHub: ((String) -> Unit)?,
    onManageMachines: (() -> Unit)?,
    modifier: Modifier = Modifier,
    activeHubId: String? = null,
    failedOver: Boolean = false,
    failbackProbeId: String? = null,
    immediate: Boolean = false,
) {
    val recovery = evaluateOfflineHubRecovery(
        catalogReady = catalogReady,
        environments = environments,
        preferredHubId = preferredHubId,
        activeHubId = activeHubId,
        failedOver = failedOver,
    )
    val active = recovery.kind != OfflineHubRecoveryKind.NONE
    val skipDelay = immediate || recovery.kind == OfflineHubRecoveryKind.FAILED_OVER_TO_STANDBY
    var delayElapsed by remember(active, skipDelay, recovery.kind, recovery.offlineHubId) {
        mutableStateOf(skipDelay)
    }
    LaunchedEffect(active, skipDelay, recovery.kind, recovery.offlineHubId) {
        if (!active) {
            delayElapsed = false
            return@LaunchedEffect
        }
        if (skipDelay) {
            delayElapsed = true
            return@LaunchedEffect
        }
        delayElapsed = false
        delay(OFFLINE_HUB_QUIET_RESUME_MS)
        delayElapsed = true
    }

    if (!active || !delayElapsed) return

    val colors = GoatTheme.colors
    val standby = recovery.recommendedStandby
    val offlineLabel = recovery.offlineHubLabel ?: stringResource(R.string.threads_hub_fallback_label)
    val onStandby = recovery.kind == OfflineHubRecoveryKind.FAILED_OVER_TO_STANDBY && standby != null

    var confirmStandby by remember { mutableStateOf<OfflineHubBannerEnvironment?>(null) }

    val preferredHub = environments.firstOrNull { it.environmentId == recovery.offlineHubId }
    val title = if (onStandby) {
        stringResource(R.string.threads_hub_standby_title, standby!!.label)
    } else {
        stringResource(R.string.threads_hub_offline_title, offlineLabel)
    }
    val detail = when {
        onStandby -> {
            val status = standbyHubRecovery(
                preferredConnectionState = preferredHub?.connectionState,
                probing = recovery.offlineHubId != null && failbackProbeId == recovery.offlineHubId,
            )
            when (status) {
                StandbyHubRecovery.OFFLINE -> stringResource(R.string.threads_hub_recovery_offline, offlineLabel)
                StandbyHubRecovery.CHECKING -> stringResource(R.string.threads_hub_recovery_checking, offlineLabel)
                StandbyHubRecovery.BACK -> stringResource(R.string.threads_hub_recovery_back, offlineLabel)
            }
        }
        standby != null -> stringResource(R.string.threads_hub_standby_available_detail, standby.label)
        else -> stringResource(R.string.threads_hub_no_standby_detail)
    }

    Surface(
        shape = RoundedCornerShape(16.dp),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 8.dp)
            .testTag("offline-hub-recovery-banner")
            .semantics { liveRegion = LiveRegionMode.Polite },
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Box(
                    modifier = Modifier
                        .padding(top = 6.dp)
                        .size(8.dp)
                        .clip(CircleShape)
                        .background(if (onStandby) colors.foregroundMuted else colors.attention),
                )
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Text(
                        text = title,
                        style = MaterialTheme.typography.titleSmall.copy(
                            fontSize = 14.sp,
                            fontWeight = FontWeight.SemiBold,
                        ),
                        color = colors.foreground,
                    )
                    Text(
                        text = detail,
                        style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp),
                        color = colors.foregroundMuted,
                    )
                }
            }

            val hasActions = if (standby != null) {
                (onSwitchToMachine != null && recovery.kind == OfflineHubRecoveryKind.HUB_OFFLINE_STANDBY_AVAILABLE) ||
                    onPromoteToHub != null
            } else {
                onManageMachines != null
            }

            if (hasActions) {
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    if (standby != null) {
                        if (onSwitchToMachine != null && recovery.kind == OfflineHubRecoveryKind.HUB_OFFLINE_STANDBY_AVAILABLE) {
                            GoatSecondaryPillButton(
                                label = stringResource(R.string.threads_hub_action_use, standby.label),
                                compact = true,
                                onClick = { onSwitchToMachine(standby.environmentId) },
                            )
                        }
                        if (onPromoteToHub != null) {
                            GoatPrimaryPillButton(
                                label = stringResource(R.string.threads_hub_action_set_as_hub, standby.label),
                                compact = true,
                                onClick = { confirmStandby = standby },
                            )
                        }
                    } else if (onManageMachines != null) {
                        GoatSecondaryPillButton(
                            label = stringResource(R.string.threads_hub_action_manage_machines),
                            compact = true,
                            onClick = onManageMachines,
                        )
                    }
                }
            }
        }
    }

    val pendingPromote = confirmStandby
    if (pendingPromote != null && onPromoteToHub != null) {
        val baseBody = stringResource(
            R.string.threads_hub_confirm_body,
            pendingPromote.label,
            offlineLabel,
        )
        val fullBody = if (isSleepProneMachine(pendingPromote.label, pendingPromote.machineKind)) {
            "$baseBody\n\n${stringResource(R.string.threads_hub_laptop_warning)}"
        } else {
            baseBody
        }
        AlertDialog(
            onDismissRequest = { confirmStandby = null },
            containerColor = colors.card,
            title = {
                Text(
                    text = stringResource(R.string.threads_hub_confirm_title, pendingPromote.label),
                    color = colors.foreground,
                )
            },
            text = {
                Text(
                    text = fullBody,
                    color = colors.foregroundMuted,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        val targetId = pendingPromote.environmentId
                        confirmStandby = null
                        onPromoteToHub(targetId)
                    },
                ) {
                    Text(
                        text = stringResource(R.string.threads_hub_action_confirm_set),
                        color = colors.foreground,
                        fontWeight = FontWeight.SemiBold,
                    )
                }
            },
            dismissButton = {
                TextButton(onClick = { confirmStandby = null }) {
                    Text(
                        text = stringResource(R.string.threads_hub_action_cancel),
                        color = colors.foregroundMuted,
                    )
                }
            },
        )
    }
}
