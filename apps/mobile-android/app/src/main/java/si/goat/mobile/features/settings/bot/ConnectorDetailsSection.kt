package si.goat.mobile.features.settings.bot

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.googleShutMessage
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.changeConnectorImpl
import si.goat.mobile.features.settings.isRelayedImpl
import si.goat.mobile.features.settings.mustSignOutOnComputer
import si.goat.mobile.features.settings.signOutOnComputerMessage
import si.goat.mobile.features.settings.storedConnectorInstructionsImpl
import si.goat.mobile.features.settings.text

/** Changes connector details on one computer. A refusal stays next to the control it belongs to, named by its key. */
@Stable
internal class ConnectorDetailsController(
    private val service: LiveSettingsSuiteService,
    private val environmentId: String,
    private val scope: CoroutineScope,
    /** Shows the connectors as they are after the change. */
    private val onChanged: () -> Unit,
) {
    var busy by mutableStateOf(false)
        private set
    val errors = mutableStateMapOf<String, String>()

    /** Instructions another device saved since this one read them, by connector. Shown before they can be replaced. */
    val newerInstructions = mutableStateMapOf<String, String>()

    /** [mayGoOn] runs first and stops the change when it says no. It explains why itself. */
    private fun send(key: String, path: String, body: JSONObject, mayGoOn: suspend () -> Boolean = { true }, onSaved: () -> Unit = {}) {
        if (busy) return
        busy = true
        errors.remove(key)
        scope.launch {
            try {
                if (!mayGoOn()) return@launch
                when (val result = service.changeConnectorImpl(environmentId, path, body)) {
                    is M4CResult.Success -> {
                        onSaved()
                        onChanged()
                    }
                    is M4CResult.Failure -> errors[key] = result.error.message
                }
            } finally {
                busy = false
            }
        }
    }

    /** Null [tier] goes back to the computer's own rules. */
    fun setTier(connectorId: String, tool: String, tier: ToolApprovalTier?) = send(
        "$connectorId.tools", "/api/connectors/tool-tiers",
        JSONObject().put("connectorId", connectorId).put("toolName", tool).put("tier", tier?.wire ?: JSONObject.NULL),
    )

    fun setDefaultWriteTier(tier: ToolApprovalTier?) =
        send(DEFAULT_WRITE, "/api/connectors/default-write-tier", JSONObject().put("tier", tier?.wire ?: JSONObject.NULL))

    fun canRemoveAccounts(connectorId: String): Boolean = !service.mustSignOutOnComputer(environmentId, connectorId)

    fun changeAccount(connectorId: String, action: String, accountId: String, label: String? = null, onSaved: () -> Unit = {}) {
        if (action == REMOVE_ACCOUNT && !canRemoveAccounts(connectorId)) {
            errors["$connectorId.accounts"] = service.signOutOnComputerMessage()
            return
        }
        send(
            "$connectorId.accounts", "/api/connectors/update",
            JSONObject().put("connectorId", connectorId)
                .put("accountAction", JSONObject().put("action", action).put("accountId", accountId).apply { label?.let { put("label", it) } }),
            onSaved = onSaved,
        )
    }

    /**
     * The computer keeps the last text it gets, so this reads what it has first. A text other than the one the person has [seen] is shown
     * before it can be replaced.
     */
    fun saveInstructions(connectorId: String, text: String, seen: String, onSaved: () -> Unit = {}) {
        val key = "$connectorId.instructions"
        send(
            key, "/api/connectors/update", JSONObject().put("connectorId", connectorId).put("customInstructions", text),
            mayGoOn = mayGoOn@{
                // A computer behind another one has no connector route. The change itself says so.
                if (service.isRelayedImpl(environmentId)) return@mayGoOn true
                val stored = service.storedConnectorInstructionsImpl(environmentId, connectorId)
                when (stored) {
                    null -> errors[key] = service.text(R.string.b26_conn_unread, "Couldn't read the saved instructions, so nothing was changed. Try again.")
                    seen, text -> return@mayGoOn true
                    else -> newerInstructions[connectorId] = stored
                }
                false
            },
        ) {
            newerInstructions.remove(connectorId)
            onSaved()
        }
    }

    /** The computer reads the code, the state and the issuer from the address itself (connectors_oauth_http.rs). */
    fun finishSignIn(address: String, onSaved: () -> Unit) {
        val hasGoogleApp = service.cachedConnectorsByEnv[environmentId].orEmpty().any { it.googleWorkspace }
        if (ConnectorDetailsStore.of(service).all.value[environmentId]?.googleConnectionsOpen != true && mayFinishGoogleSignIn(address, hasGoogleApp)) {
            errors[SIGN_IN] = if (isGoogleSignInReturn(address)) service.googleShutMessage()
            else service.text(R.string.connect_apps_notice_not_started_here, "Finish this sign-in on the computer, or start it again here.")
            return
        }
        send(SIGN_IN, "/api/connectors/oauth/complete", JSONObject().put("callbackUrl", address.trim()), onSaved = onSaved)
    }

    companion object {
        const val DEFAULT_WRITE = "default-write"
        const val SIGN_IN = "sign-in"
        const val REMOVE_ACCOUNT = "remove"
    }
}

@StringRes
private fun tierLabel(tier: ToolApprovalTier): Int = when (tier) {
    ToolApprovalTier.ALWAYS_ALLOW -> R.string.b25_conn_tier_always_allow
    ToolApprovalTier.AUTO_REVIEW -> R.string.b25_conn_tier_auto_review
    ToolApprovalTier.NEEDS_APPROVAL -> R.string.b25_conn_tier_needs_approval
    ToolApprovalTier.BLOCKED -> R.string.b25_conn_tier_blocked
}

@StringRes
private fun classLabel(kind: SettingsActionClass): Int = when (kind) {
    SettingsActionClass.READ_ONLY -> R.string.b25_conn_class_read_only
    SettingsActionClass.WRITE -> R.string.b25_conn_class_write
    SettingsActionClass.EXTERNAL_SEND -> R.string.b25_conn_class_external_send
    SettingsActionClass.HIGH_RISK -> R.string.b25_conn_class_high_risk
}

@Composable
private fun Refusal(message: String?) {
    if (message == null) return
    Text(
        message, Modifier.semantics { liveRegion = LiveRegionMode.Assertive },
        style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.danger,
    )
}

@Composable
private fun Choice(label: String, selected: Boolean, enabled: Boolean, onClick: () -> Unit) = AutomationPillButton(
    label, onClick = onClick, modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
    primary = selected, enabled = enabled, role = Role.RadioButton, selectedState = selected,
)

/** What a write tool without a rule of its own does. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun DefaultWriteTierSection(details: ConnectorDetails, controller: ConnectorDetailsController) {
    // The computer takes only these two as a default (ConnectorDefaultWriteTierRequest).
    val current = details.defaultWriteTier?.takeIf { it == ToolApprovalTier.NEEDS_APPROVAL || it == ToolApprovalTier.AUTO_REVIEW }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        ChannelStrong(stringResource(R.string.b25_conn_default_write))
        ChannelMuted(stringResource(R.string.b25_conn_default_write_hint))
        FlowRow(Modifier.selectableGroup(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            listOf(null, ToolApprovalTier.NEEDS_APPROVAL, ToolApprovalTier.AUTO_REVIEW).forEach { tier ->
                Choice(stringResource(tier?.let(::tierLabel) ?: R.string.b25_conn_default_write_current), current == tier, !controller.busy) {
                    if (current != tier) controller.setDefaultWriteTier(tier)
                }
            }
        }
        Refusal(controller.errors[ConnectorDetailsController.DEFAULT_WRITE])
    }
}

/** Tool rules, accounts and instructions of one connector (ToolApprovalTierPicker.tsx, ConnectorsHubSection.tsx). */
@Composable
internal fun ConnectorDetailsSection(connectorId: String, details: ConnectorDetails, controller: ConnectorDetailsController) {
    ToolRules(connectorId, details, controller)
    Accounts(connectorId, details.accounts[connectorId].orEmpty(), controller)
    Instructions(connectorId, details.instructions[connectorId].orEmpty(), controller)
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ToolRules(connectorId: String, details: ConnectorDetails, controller: ConnectorDetailsController) {
    var open by remember(connectorId) { mutableStateOf(false) }
    ChannelDisclosure(stringResource(R.string.b25_conn_tools), open) { open = !open }
    if (!open) return
    Refusal(controller.errors["$connectorId.tools"])
    val tools = details.tools[connectorId].orEmpty()
    if (tools.isEmpty()) ChannelMuted(stringResource(R.string.b25_conn_tools_empty))
    tools.forEachIndexed { index, tool ->
        if (index > 0) HorizontalDivider(color = GoatTheme.colors.divider)
        val own = details.tiers[connectorId to tool.name]
        val applies = tool.effectiveTier(own, details.defaultWriteTier)
        Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(tool.name, style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.foreground)
            Text(stringResource(classLabel(tool.actionClass)), style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted)
            FlowRow(Modifier.selectableGroup(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                ToolApprovalTier.entries.forEach { tier ->
                    // The computer refuses to let anything but a read run unasked.
                    val offered = tier != ToolApprovalTier.ALWAYS_ALLOW || tool.isReadOnly
                    Choice(stringResource(tierLabel(tier)), applies == tier, offered && !controller.busy) {
                        if (own != tier) controller.setTier(connectorId, tool.name, tier)
                    }
                }
                if (own != null) {
                    AutomationPillButton(
                        stringResource(R.string.b25_conn_tools_current_rules), enabled = !controller.busy,
                        onClick = { controller.setTier(connectorId, tool.name, null) },
                    )
                }
            }
        }
    }
}

@Composable
private fun Accounts(connectorId: String, accounts: List<ConnectorAccount>, controller: ConnectorDetailsController) {
    var open by remember(connectorId) { mutableStateOf(false) }
    var id by remember(connectorId) { mutableStateOf("") }
    var label by remember(connectorId) { mutableStateOf("") }
    ChannelDisclosure(stringResource(R.string.b25_conn_accounts), open) { open = !open }
    if (!open) return
    Refusal(controller.errors["$connectorId.accounts"])
    accounts.forEach { account ->
        if (account.isDefault) {
            Text(
                stringResource(R.string.b25_conn_account_is_default, account.label),
                style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.foreground,
            )
        } else {
            ChannelLabelledAction(
                account.label, stringResource(R.string.b25_conn_account_set_default),
                "${stringResource(R.string.b25_conn_account_set_default)}, ${account.label}", !controller.busy,
            ) { controller.changeAccount(connectorId, "set_default", account.id) }
        }
        if (controller.canRemoveAccounts(connectorId)) AutomationPillButton(
            stringResource(R.string.b25_conn_account_remove, account.label), enabled = !controller.busy,
            onClick = { controller.changeAccount(connectorId, ConnectorDetailsController.REMOVE_ACCOUNT, account.id) },
        )
    }
    ChannelField(id, R.string.b25_conn_account_id, !controller.busy) { id = it }
    ChannelField(label, R.string.b25_conn_account_label, !controller.busy) { label = it }
    AutomationPillButton(
        stringResource(R.string.b25_conn_account_add), enabled = !controller.busy && id.isNotBlank(),
        onClick = {
            val account = id.trim().lowercase(Locale.US)
            controller.changeAccount(connectorId, "add_or_rename", account, label.trim().ifEmpty { account }) {
                id = ""
                label = ""
            }
        },
    )
}

@Composable
private fun Instructions(connectorId: String, saved: String, controller: ConnectorDetailsController) {
    var open by remember(connectorId) { mutableStateOf(false) }
    // Null until the person types, so an untouched field follows the computer and a typed text outlives a refresh.
    var typed by remember(connectorId) { mutableStateOf<String?>(null) }
    var seen by remember(connectorId) { mutableStateOf(saved) }
    val text = typed ?: saved
    val newer = controller.newerInstructions[connectorId].takeIf { typed != null }
    ChannelDisclosure(stringResource(R.string.b25_conn_instructions), open) { open = !open }
    if (!open) return
    OutlinedTextField(
        value = text,
        onValueChange = {
            if (typed == null) {
                seen = saved
                controller.newerInstructions.remove(connectorId)
            }
            typed = it
        },
        label = { Text(stringResource(R.string.b25_conn_instructions)) },
        placeholder = { Text(stringResource(R.string.b25_conn_instructions_placeholder)) },
        enabled = !controller.busy,
        minLines = 3,
        modifier = Modifier.fillMaxWidth(),
    )
    Refusal(controller.errors["$connectorId.instructions"])
    if (newer != null) {
        Column(Modifier.semantics { liveRegion = LiveRegionMode.Polite }, verticalArrangement = Arrangement.spacedBy(4.dp)) {
            ChannelMuted(stringResource(R.string.b26_conn_newer))
            Text(
                newer.ifBlank { stringResource(R.string.b26_conn_newer_empty) },
                style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.foreground,
            )
            ChannelMuted(stringResource(R.string.b26_conn_newer_hint))
        }
    }
    AutomationPillButton(
        stringResource(R.string.b25_conn_instructions_save), primary = true, enabled = !controller.busy && text != saved,
        onClick = { controller.saveInstructions(connectorId, text, newer ?: seen) { typed = null } },
    )
}

/**
 * A phone cannot reach the address on the computer where a provider ends its sign-in, so the browser stops there. The whole address
 * finishes it, and the provider's issuer travels with it.
 */
@Composable
internal fun FinishSignInSection(controller: ConnectorDetailsController?) {
    var open by remember { mutableStateOf(false) }
    var address by remember { mutableStateOf("") }
    var done by remember { mutableStateOf(false) }
    ChannelDisclosure(stringResource(R.string.b25_conn_finish), open) { open = !open }
    if (!open) return
    ChannelMuted(stringResource(R.string.b25_conn_finish_detail))
    ChannelField(address, R.string.b25_conn_finish_address, controller?.busy == false) {
        address = it
        done = false
    }
    Refusal(controller?.errors?.get(ConnectorDetailsController.SIGN_IN))
    if (done) ChannelMuted(stringResource(R.string.b25_conn_finish_done))
    AutomationPillButton(
        stringResource(R.string.b25_conn_finish_submit), primary = true, enabled = controller?.busy == false && address.isNotBlank(),
        onClick = {
            done = false
            controller?.finishSignIn(address) {
                address = ""
                done = true
            }
        },
    )
}
