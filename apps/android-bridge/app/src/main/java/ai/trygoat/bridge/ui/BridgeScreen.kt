package ai.trygoat.bridge.ui

import androidx.annotation.StringRes
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.colorResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import ai.trygoat.bridge.R
import ai.trygoat.bridge.control.PausedBy
import ai.trygoat.bridge.diag.ExitCause
import ai.trygoat.bridge.net.LinkState

/** [sensitive] apps start out protected. The person can protect any other app too. */
data class ProtectedApp(val packageName: String, val label: String, val allowed: Boolean, val sensitive: Boolean)

data class BridgeUiState(
    val setup: SetupState,
    val link: LinkState = LinkState.OFF,
    val pausedBy: PausedBy = PausedBy.NOBODY,
    /** The computer refused the pairing, or it was revoked. */
    val needsPairing: Boolean = false,
    /** An address from a scanned or pasted code that waits for a yes. */
    val pendingAddress: String? = null,
    val replacesPairing: Boolean = false,
    val codeError: Boolean = false,
    val exitCause: ExitCause? = null,
    val apps: List<ProtectedApp> = emptyList(),
    /** Null when this phone cannot do it, or screen control is off. */
    val screenCovered: Boolean? = null,
    val volumePause: Boolean = false,
)

interface BridgeActions : SetupActions {
    fun confirmPairing()
    fun cancelPairing()
    fun pause()
    fun resume()
    fun revokeAll()
    fun setAppAllowed(packageName: String, allowed: Boolean)
    fun setScreenCovered(covered: Boolean)
    fun setVolumePause(on: Boolean)
    fun dismissExitCause()
    fun copyPhoneId()
}

@Composable
fun BridgeScreen(state: BridgeUiState, actions: BridgeActions) {
    Column(
        Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background).safeDrawingPadding()
            .verticalScroll(rememberScrollState()).padding(horizontal = 20.dp, vertical = 24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Column(Modifier.widthIn(max = 560.dp).fillMaxWidth()) {
            when {
                state.pendingAddress != null -> ConfirmPairing(state, actions)
                state.setup.paired -> StatusContent(state, actions)
                else -> {
                    ExitBanner(state, actions)
                    if (state.needsPairing) Notice(stringResource(R.string.needs_pairing))
                    OnboardingWizard(state.setup, state.codeError, actions)
                }
            }
        }
    }
}

@Composable
private fun ConfirmPairing(state: BridgeUiState, actions: BridgeActions) {
    Title(stringResource(R.string.confirm_title))
    Surface(shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surface, shadowElevation = 1.dp) {
        Column(Modifier.fillMaxWidth().padding(16.dp)) {
            Text(state.pendingAddress.orEmpty(), style = MaterialTheme.typography.titleMedium)
            Text(
                stringResource(R.string.confirm_body),
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(top = 12.dp, bottom = 16.dp),
            )
            if (state.replacesPairing) Notice(stringResource(R.string.confirm_replaces))
            PrimaryButton(stringResource(R.string.connect), actions::confirmPairing)
            QuietButton(stringResource(R.string.cancel), actions::cancelPairing)
        }
    }
}

@Composable
private fun StatusContent(state: BridgeUiState, actions: BridgeActions) {
    val paused = state.pausedBy != PausedBy.NOBODY
    ExitBanner(state, actions)
    Text(
        stringResource(if (paused) R.string.state_paused else linkText(state.link)),
        style = MaterialTheme.typography.headlineMedium,
        modifier = Modifier.semantics {
            heading()
            liveRegion = LiveRegionMode.Polite
        },
    )
    Text(
        stringResource(if (paused) R.string.status_paused_body else R.string.status_body),
        style = MaterialTheme.typography.bodyLarge,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(top = 4.dp, bottom = 20.dp),
    )
    if (paused) {
        PrimaryButton(stringResource(R.string.resume), actions::resume)
    } else {
        PrimaryButton(stringResource(R.string.pause), actions::pause)
    }
    OutlinedButton(
        onClick = actions::revokeAll,
        shape = RoundedCornerShape(12.dp),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.error),
        colors = ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.error),
        modifier = Modifier.fillMaxWidth().padding(top = 8.dp).heightIn(min = 52.dp),
    ) { Text(stringResource(R.string.revoke_all_access), style = MaterialTheme.typography.labelLarge) }

    Section(stringResource(R.string.health_title)) {
        HealthRow(R.string.step_screen, state.setup.screenControl, actions::openScreenControl)
        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        HealthRow(R.string.step_notifications, state.setup.notifications, actions::openNotificationAccess)
        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        HealthRow(R.string.step_battery, state.setup.batteryExempt, actions::openBatteryExemption)
    }
    Section(stringResource(R.string.working_title)) {
        if (state.screenCovered != null) {
            ChoiceRow(R.string.cover_screen, R.string.cover_screen_body, state.screenCovered, actions::setScreenCovered)
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        }
        ChoiceRow(R.string.volume_pause, R.string.volume_pause_body, state.volumePause, actions::setVolumePause)
    }
    if (state.apps.isNotEmpty()) Apps(state.apps, actions)
    QuietButton(stringResource(R.string.copy_phone_id), actions::copyPhoneId)
}

@StringRes
private fun linkText(link: LinkState): Int = when (link) {
    LinkState.CONNECTED -> R.string.state_connected
    LinkState.OFFLINE -> R.string.state_offline
    LinkState.NOT_VERIFIED -> R.string.state_not_verified
    LinkState.OFF -> R.string.state_not_connected
    LinkState.NEEDS_PAIRING -> R.string.needs_pairing_title
    LinkState.CONNECTING, LinkState.WAITING -> R.string.state_connecting
}

@Composable
private fun HealthRow(@StringRes title: Int, on: Boolean, fix: () -> Unit) {
    val base = Modifier.fillMaxWidth().heightIn(min = 52.dp)
    Row(
        if (on) base.semantics(mergeDescendants = true) {} else base.clickable(role = Role.Button, onClick = fix),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(stringResource(title), style = MaterialTheme.typography.bodyLarge, modifier = Modifier.weight(1f))
        Text(
            stringResource(if (on) R.string.on else R.string.turn_on),
            style = MaterialTheme.typography.bodyLarge,
            color = if (on) MaterialTheme.colorScheme.onSurfaceVariant else colorResource(R.color.bridge_warning),
        )
    }
}

@Composable
private fun ChoiceRow(@StringRes title: Int, @StringRes body: Int, on: Boolean, change: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 52.dp).toggleable(on, role = Role.Switch, onValueChange = change)
            .padding(vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f).padding(end = 16.dp)) {
            Text(stringResource(title), style = MaterialTheme.typography.bodyLarge)
            Text(
                stringResource(body),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Switch(checked = on, onCheckedChange = null)
    }
}

@Composable
private fun Apps(apps: List<ProtectedApp>, actions: BridgeActions) {
    var showAll by rememberSaveable { mutableStateOf(false) }
    Section(stringResource(R.string.protected_title), stringResource(R.string.protected_body)) {
        apps.filter { showAll || it.sensitive || !it.allowed }.forEachIndexed { index, app ->
            if (index > 0) HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
            Row(
                Modifier.fillMaxWidth().heightIn(min = 52.dp).toggleable(app.allowed, role = Role.Switch) {
                    actions.setAppAllowed(app.packageName, it)
                },
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(app.label, style = MaterialTheme.typography.bodyLarge, modifier = Modifier.weight(1f))
                Switch(checked = app.allowed, onCheckedChange = null)
            }
        }
        if (!showAll) QuietButton(stringResource(R.string.protect_more)) { showAll = true }
    }
}

@Composable
private fun Section(title: String, body: String? = null, content: @Composable () -> Unit) {
    Column(Modifier.padding(top = 32.dp)) {
        Text(title, style = MaterialTheme.typography.titleMedium, modifier = Modifier.semantics { heading() })
        if (body != null) {
            Text(
                body,
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(top = 4.dp),
            )
        }
        Column(Modifier.padding(top = 4.dp), verticalArrangement = Arrangement.Center) { content() }
    }
}

@Composable
private fun ExitBanner(state: BridgeUiState, actions: BridgeActions) {
    val message = when (state.exitCause ?: return) {
        ExitCause.STOPPED_BY_SYSTEM -> R.string.exit_system
        ExitCause.STOPPED_BY_PERSON -> R.string.exit_person
        ExitCause.CRASHED -> R.string.exit_crash
    }
    Surface(
        shape = RoundedCornerShape(12.dp),
        color = colorResource(R.color.bridge_warning_surface),
        modifier = Modifier.fillMaxWidth().padding(bottom = 20.dp),
    ) {
        Column(Modifier.padding(start = 16.dp, top = 12.dp, end = 16.dp)) {
            Text(
                stringResource(message),
                style = MaterialTheme.typography.bodyMedium,
                color = colorResource(R.color.bridge_warning),
            )
            Row {
                if (state.exitCause == ExitCause.STOPPED_BY_SYSTEM) {
                    TextButton(onClick = actions::openAppInfo) { Text(stringResource(R.string.open_app_info)) }
                }
                TextButton(onClick = actions::dismissExitCause) { Text(stringResource(R.string.dismiss)) }
            }
        }
    }
}

@Composable
private fun Notice(text: String) {
    Surface(
        shape = RoundedCornerShape(12.dp),
        color = colorResource(R.color.bridge_warning_surface),
        modifier = Modifier.fillMaxWidth().padding(bottom = 16.dp),
    ) {
        Text(
            text,
            style = MaterialTheme.typography.bodyMedium,
            color = colorResource(R.color.bridge_warning),
            modifier = Modifier.padding(16.dp, 12.dp),
        )
    }
}

@Composable
private fun Title(text: String) = Text(
    text,
    style = MaterialTheme.typography.headlineMedium,
    modifier = Modifier.padding(bottom = 20.dp).semantics { heading() },
)

@Composable
fun PrimaryButton(text: String, onClick: () -> Unit) = Button(
    onClick = onClick,
    shape = RoundedCornerShape(12.dp),
    modifier = Modifier.fillMaxWidth().heightIn(min = 52.dp),
) { Text(text, style = MaterialTheme.typography.labelLarge) }

@Composable
fun QuietButton(text: String, onClick: () -> Unit) = TextButton(
    onClick = onClick,
    shape = RoundedCornerShape(12.dp),
    modifier = Modifier.fillMaxWidth().padding(top = 4.dp).heightIn(min = 48.dp),
) { Text(text, style = MaterialTheme.typography.bodyLarge) }

