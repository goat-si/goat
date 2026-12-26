package si.goat.mobile.features.pairing.flow

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Lan
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.pairing.pairing.PairingHost
import si.goat.mobile.features.pairing.pairing.SavedEnvironment
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Port of RN `useConnectHubEntryLabel` (`features/connection/useConnectHubEntryLabel.ts`).
 * Label for entry points that open the pairing screen without an intent.
 */
fun connectHubEntryLabel(environments: List<SavedEnvironment>): String =
    if (environments.isEmpty()) "Connect computer" else "Pair another machine"

@Immutable
private data class PendingEnvironmentRemoval(
    val environmentId: String,
    val title: String,
    val message: String,
)

@Immutable
private data class ConnectionErrorAlert(
    val title: String,
    val message: String,
)

/**
 * Port of RN `ConnectionsRouteScreen` (`features/connection/ConnectionsRouteScreen.tsx`, Android branch).
 */
@Composable
fun ConnectionsRouteScreen(
    host: PairingHost,
    onBack: () -> Unit,
    onAddConnection: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    val snapshot by host.connections.collectAsStateWithLifecycle()
    val scope = rememberCoroutineScope()
    val colors = GoatTheme.colors

    var expandedEnvironmentId by remember { mutableStateOf<String?>(null) }
    var expandedRoutingId by remember { mutableStateOf<String?>(null) }
    var savingRouting by remember { mutableStateOf(false) }
    var pendingRemoval by remember { mutableStateOf<PendingEnvironmentRemoval?>(null) }
    var errorAlert by remember { mutableStateOf<ConnectionErrorAlert?>(null) }

    val navBottom = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
    val contentBottomPadding = maxOf(navBottom, 18.dp) + 18.dp

    fun showActionError(title: String, fallbackMessage: String, result: CoreActionResult) {
        val message = when (result) {
            is CoreActionResult.Unavailable -> result.reason.ifBlank { fallbackMessage }
            is CoreActionResult.Rejected -> result.message.ifBlank { fallbackMessage }
            CoreActionResult.Accepted,
            is CoreActionResult.QueuedOffline,
            -> return
        }
        errorAlert = ConnectionErrorAlert(title = title, message = message)
    }

    pendingRemoval?.let { removal ->
        AlertDialog(
            onDismissRequest = { pendingRemoval = null },
            containerColor = colors.card,
            titleContentColor = colors.foreground,
            textContentColor = colors.foregroundMuted,
            title = {
                Text(
                    text = removal.title,
                    style = PairingText.title,
                    color = colors.foreground,
                )
            },
            text = {
                Text(
                    text = removal.message,
                    style = PairingText.sm,
                    color = colors.foregroundMuted,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        pendingRemoval = null
                        scope.launch {
                            val result = host.removeEnvironment(removal.environmentId)
                            when (result) {
                                CoreActionResult.Accepted,
                                is CoreActionResult.QueuedOffline,
                                -> {
                                    if (expandedEnvironmentId == removal.environmentId) {
                                        expandedEnvironmentId = null
                                    }
                                    if (expandedRoutingId == removal.environmentId) {
                                        expandedRoutingId = null
                                    }
                                }
                                is CoreActionResult.Unavailable,
                                is CoreActionResult.Rejected,
                                -> showActionError(
                                    title = tr("Could not remove environment"),
                                    fallbackMessage = tr("The environment could not be removed."),
                                    result = result,
                                )
                            }
                        }
                    },
                ) {
                    Text(
                        text = tr("Remove"),
                        style = PairingText.smMedium,
                        color = colors.danger,
                    )
                }
            },
            dismissButton = {
                TextButton(onClick = { pendingRemoval = null }) {
                    Text(
                        text = tr("Cancel"),
                        style = PairingText.smMedium,
                        color = colors.foreground,
                    )
                }
            },
        )
    }

    errorAlert?.let { alert ->
        AlertDialog(
            onDismissRequest = { errorAlert = null },
            containerColor = colors.card,
            titleContentColor = colors.foreground,
            textContentColor = colors.foregroundMuted,
            title = {
                Text(
                    text = alert.title,
                    style = PairingText.title,
                    color = colors.foreground,
                )
            },
            text = {
                Text(
                    text = alert.message,
                    style = PairingText.sm,
                    color = colors.foregroundMuted,
                )
            },
            confirmButton = {
                TextButton(onClick = { errorAlert = null }) {
                    Text(
                        text = stringResource(R.string.action_ok),
                        style = PairingText.smMedium,
                        color = colors.foreground,
                    )
                }
            },
        )
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .imePadding(),
    ) {
        PairingPageHeader(
            title = tr("Environments"),
            onBack = onBack,
            bottomBorder = false,
            centered = true,
            actions = listOf(
                PairingHeaderAction(
                    contentDescription = tr(connectHubEntryLabel(snapshot.environments)),
                    icon = Icons.Rounded.Add,
                    circled = true,
                    onClick = onAddConnection,
                ),
            ),
        )

        Column(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(
                    start = 20.dp,
                    end = 20.dp,
                    top = 16.dp,
                    bottom = contentBottomPadding,
                ),
        ) {
            LocalEnvironmentList(
                environments = snapshot.environments,
                expandedId = expandedEnvironmentId,
                hubEnvironmentId = snapshot.storedHubId,
                onToggle = { environmentId ->
                    expandedEnvironmentId =
                        if (expandedEnvironmentId == environmentId) null else environmentId
                },
                onReconnect = { environmentId ->
                    scope.launch {
                        val result = host.reconnectEnvironment(environmentId)
                        showActionError(
                            title = tr("Could not reconnect environment"),
                            fallbackMessage = tr("The environment could not be reconnected."),
                            result = result,
                        )
                    }
                },
                onRemove = { environmentId ->
                    val environment = snapshot.environments.firstOrNull {
                        it.environmentId == environmentId
                    } ?: return@LocalEnvironmentList
                    scope.launch {
                        val dependents = host.hubDependentsNotice(
                            environmentId = environment.environmentId,
                            hubLabel = environment.label,
                        )
                        val dependentsParagraph =
                            if (dependents.isNullOrBlank()) "" else "\n\n$dependents"
                        val message =
                            tr("Forget ${environment.label} and its cached threads on this device.") + " " +
                                tr("Switch it off instead to keep it saved.") + dependentsParagraph
                        pendingRemoval = PendingEnvironmentRemoval(
                            environmentId = environment.environmentId,
                            title = tr("Remove from this device?"),
                            message = message,
                        )
                    }
                },
                onSetEnabled = { environmentId, enabled ->
                    scope.launch {
                        val result = host.setEnvironmentEnabled(environmentId, enabled)
                        showActionError(
                            title = tr("Could not update environment"),
                            fallbackMessage = tr("The environment could not be updated."),
                            result = result,
                        )
                    }
                },
                onUpdate = { environmentId, label, displayUrl ->
                    scope.launch {
                        val result = host.updateEnvironment(
                            environmentId = environmentId,
                            label = label,
                            url = displayUrl,
                        )
                        when (result) {
                            CoreActionResult.Accepted,
                            is CoreActionResult.QueuedOffline,
                            -> {
                                if (expandedEnvironmentId == environmentId) {
                                    expandedEnvironmentId = null
                                }
                            }
                            is CoreActionResult.Unavailable,
                            is CoreActionResult.Rejected,
                            -> showActionError(
                                title = tr("Could not update environment"),
                                fallbackMessage = tr("The environment could not be updated."),
                                result = result,
                            )
                        }
                    }
                },
            )

            PullRequestRoutingSection(
                environments = snapshot.environments,
                expandedEnvironmentId = expandedRoutingId,
                onToggleEnvironment = { environmentId ->
                    expandedRoutingId =
                        if (expandedRoutingId == environmentId) null else environmentId
                },
                isReady = snapshot.loaded,
                saving = savingRouting,
                onSelectRouting = { environmentId, routing ->
                    if (!savingRouting) {
                        savingRouting = true
                        scope.launch {
                            val result = try {
                                host.setPullRequestRouting(environmentId, routing)
                            } finally {
                                savingRouting = false
                            }
                            if (result is CoreActionResult.Unavailable ||
                                result is CoreActionResult.Rejected
                            ) {
                                errorAlert = ConnectionErrorAlert(
                                    title = tr("Could not save pull request routing permission"),
                                    message = tr("Try again before leaving this screen."),
                                )
                            }
                        }
                    }
                },
            )
        }
    }
}

/**
 * Port of RN `LocalEnvironmentList` (`features/connection/LocalEnvironmentList.tsx`).
 */
@Composable
fun LocalEnvironmentList(
    environments: List<SavedEnvironment>,
    expandedId: String?,
    onToggle: (String) -> Unit,
    onReconnect: (String) -> Unit,
    onRemove: (String) -> Unit,
    onSetEnabled: (String, Boolean) -> Unit,
    onUpdate: (String, String, String) -> Unit,
    modifier: Modifier = Modifier,
    opensDetails: Boolean = false,
    hubEnvironmentId: String? = null,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors

    if (environments.isEmpty()) {
        Column(
            modifier = modifier
                .fillMaxWidth()
                .clip(PairingListShape)
                .background(colors.card)
                .padding(horizontal = 24.dp, vertical = 32.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(48.dp)
                    .clip(RoundedCornerShape(16.dp))
                    .background(colors.secondarySurface),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.Lan,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(20.dp),
                )
            }
            Text(
                text = tr("No environments connected yet.\nTap + to pair a machine."),
                style = PairingText.sm,
                color = colors.foregroundMuted,
                textAlign = TextAlign.Center,
            )
        }
        return
    }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(PairingListShape)
            .background(colors.card),
    ) {
        environments.forEachIndexed { index, environment ->
            if (index > 0) {
                PairingRowDivider()
            }
            ConnectionEnvironmentRow(
                environment = environment,
                expanded = expandedId == environment.environmentId,
                onToggle = { onToggle(environment.environmentId) },
                onReconnect = onReconnect,
                onRemove = onRemove,
                onSetEnabled = onSetEnabled,
                onUpdate = onUpdate,
                opensDetails = opensDetails,
                isHub = environments.size >= 2 && environment.environmentId == hubEnvironmentId,
            )
        }
    }
}
