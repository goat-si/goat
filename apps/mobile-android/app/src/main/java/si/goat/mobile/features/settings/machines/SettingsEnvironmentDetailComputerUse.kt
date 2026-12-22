package si.goat.mobile.features.settings.machines

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import java.util.UUID
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc

internal enum class ComputerUseCheckStatus(@StringRes val label: Int) {
    READY(R.string.settings_cua_status_ready),
    ATTENTION(R.string.settings_cua_status_attention),
    WAITING(R.string.settings_cua_status_waiting),
    LIMITED(R.string.settings_cua_status_limited),
    UNAVAILABLE(R.string.settings_cua_status_unavailable),
    UNKNOWN(R.string.settings_cua_status_unknown),
}

internal data class ComputerUseCheck(@StringRes val label: Int, val status: ComputerUseCheckStatus)

/** What a machine says about computer use, ready to draw. */
internal data class ComputerUseReadiness(
    @StringRes val summary: Int,
    val checks: List<ComputerUseCheck>,
    /** The host's own sentence about what to do next, when there is something to do. */
    val nextStep: String?,
)

/** Reads the `computer_use_permissions` answer (`computer_use_permissions.rs`). */
internal object ComputerUseReadinessCodec {
    fun parse(raw: String): ComputerUseReadiness? {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        val answer = (root.optJSONObject("value") ?: root).optJSONObject("computerUsePermissions") ?: return null
        val state = answer.text("state")
        val enabled = answer.optBoolean("enabled", true)
        return ComputerUseReadiness(
            summary = when {
                !enabled -> R.string.settings_cua_off
                state == "ready" -> R.string.settings_cua_ready
                state == "permission_missing" -> R.string.settings_cua_permissions
                state == "helper_unreachable" -> R.string.settings_cua_helper
                state == "identity_unverified" -> R.string.settings_cua_identity
                state == "driver_unavailable" -> R.string.settings_cua_driver
                else -> R.string.settings_cua_attention
            },
            checks = checks(answer),
            nextStep = (answer.text("nextStep") ?: answer.text("diagnosticReason")).takeIf { state != "ready" },
        )
    }

    private fun checks(answer: JSONObject): List<ComputerUseCheck> {
        val mac = answer.text("platform") == "macos"
        val capture = if (mac) R.string.settings_cua_screen_recording else R.string.settings_cua_screen_capture
        // Linux has no permission prompt; the host reports what its desktop session can do instead.
        val session = answer.optJSONObject("linuxSession") ?: return listOf(
            ComputerUseCheck(R.string.settings_cua_accessibility, grant(answer.text("accessibility"))),
            ComputerUseCheck(capture, grant(answer.text("screenRecording"))),
        )
        return listOf(
            ComputerUseCheck(R.string.settings_cua_desktop_session, probe(session.text("session"))),
            ComputerUseCheck(R.string.settings_cua_accessibility, probe(session.text("atspi"))),
            ComputerUseCheck(capture, probe(session.text("capture"))),
            ComputerUseCheck(R.string.settings_cua_input, probe(session.text("input"))),
        )
    }

    /** Anything but a clear answer stays "not checked": an unknown grant is never shown as granted. */
    private fun grant(wire: String?): ComputerUseCheckStatus = when (wire) {
        "granted" -> ComputerUseCheckStatus.READY
        "missing" -> ComputerUseCheckStatus.ATTENTION
        else -> ComputerUseCheckStatus.UNKNOWN
    }

    private fun probe(wire: String?): ComputerUseCheckStatus = when (wire) {
        "ready" -> ComputerUseCheckStatus.READY
        "action_needed" -> ComputerUseCheckStatus.ATTENTION
        "waiting" -> ComputerUseCheckStatus.WAITING
        "limited" -> ComputerUseCheckStatus.LIMITED
        "unavailable" -> ComputerUseCheckStatus.UNAVAILABLE
        else -> ComputerUseCheckStatus.UNKNOWN
    }

    private fun JSONObject.text(key: String): String? =
        if (isNull(key)) null else optString(key).trim().ifEmpty { null }
}

internal data class ComputerUseReadinessUiState(
    val loading: Boolean = false,
    val loaded: Boolean = false,
    val readiness: ComputerUseReadiness? = null,
    val failed: Boolean = false,
)

/**
 * Asks the machine itself. The host refuses `computer_use_permissions` for another machine on a phone
 * connection (`phone_policy.rs`), so no `machine` is ever sent.
 */
internal class ComputerUseReadinessViewModel(
    private val rpc: LiveViewHostRpc,
    private val environmentId: String,
) : ViewModel() {
    private val state = MutableStateFlow(ComputerUseReadinessUiState())
    val uiState: StateFlow<ComputerUseReadinessUiState> = state.asStateFlow()
    private var askAgain = false
    private val stateChanges = rpc.registerComputerUseStateListener { changedEnvironment, _ ->
        if (changedEnvironment == environmentId) viewModelScope.launch { load() }
    }

    fun load() {
        if (state.value.loading) {
            askAgain = true
            return
        }
        state.update { it.copy(loading = true) }
        viewModelScope.launch {
            do {
                askAgain = false
                val answer = rpc.performLiveViewRpc(
                    environmentId = environmentId,
                    method = "computer_use_permissions",
                    params = JSONObject(),
                    clientRequestId = "crq-${UUID.randomUUID()}",
                )
                state.update { current ->
                    when (answer) {
                        is CoreValueResult.Success ->
                            current.copy(loaded = true, failed = false, readiness = ComputerUseReadinessCodec.parse(answer.value))
                        is CoreValueResult.Failure -> current.copy(loaded = true, failed = true)
                    }
                }
            } while (askAgain)
            state.update { it.copy(loading = false) }
        }
    }

    override fun onCleared() {
        stateChanges.close()
    }
}

/** RN `ComputerUseHostReadiness` (ComputerUseReadiness.tsx:143) as one card with its checks visible. */
@Composable
internal fun EnvironmentComputerUseSection(viewModel: ComputerUseReadinessViewModel) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    LaunchedEffect(viewModel) { if (!state.loaded) viewModel.load() }
    val readiness = state.readiness
    DetailSectionCard(stringResource(R.string.settings_cua_title)) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            if (state.failed) {
                Text(
                    stringResource(R.string.settings_cua_failed),
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    style = GoatType.Caption,
                    color = colors.danger,
                )
            }
            val summary = when {
                readiness != null -> readiness.summary
                !state.loaded -> R.string.settings_cua_checking
                !state.failed -> R.string.settings_cua_not_reported
                else -> null
            }
            summary?.let { Text(stringResource(it), style = GoatType.Body, color = colors.foreground) }
            if (readiness != null) {
                readiness.nextStep?.let {
                    SelectionContainer { Text(it, style = GoatType.Caption, color = colors.foregroundMuted) }
                }
                readiness.checks.forEach { check ->
                    ComputerUseCheckRow(stringResource(check.label), stringResource(check.status.label))
                }
                ComputerUseCheckRow(
                    stringResource(R.string.settings_cua_allowed_apps),
                    stringResource(R.string.settings_cua_allowed_apps_value),
                    stringResource(R.string.settings_cua_allowed_apps_detail),
                )
                Text(stringResource(R.string.settings_cua_footer), style = GoatType.Caption, color = colors.foregroundMuted)
            }
        }
        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
        DetailActionRow(
            label = stringResource(R.string.settings_cua_refresh),
            loading = state.loading,
            leadingIcon = Icons.Outlined.Refresh,
            onClick = viewModel::load,
        )
    }
}

@Composable
private fun ComputerUseCheckRow(label: String, status: String, detail: String? = null) {
    val colors = GoatTheme.colors
    Row(
        Modifier.fillMaxWidth().semantics(mergeDescendants = true) {},
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(label, style = GoatType.Body, color = colors.foreground)
            detail?.let { Text(it, style = GoatType.Caption, color = colors.foregroundMuted) }
        }
        Text(status, style = GoatType.Caption, color = colors.foregroundMuted)
    }
}
