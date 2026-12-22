package si.goat.mobile.features.settings.bot

import android.content.Intent
import androidx.activity.ComponentActivity
import androidx.annotation.StringRes
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.util.Consumer
import androidx.lifecycle.compose.LifecycleStartEffect
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.AttachedLiveSettings
import si.goat.mobile.features.settings.SettingsChannel
import si.goat.mobile.features.settings.SettingsChannelPlatform
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.findComponentActivity
import si.goat.mobile.features.settings.openBrowserUrl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.provideraccounts.ChannelPlatformBrandIcon

/** One line of feedback. [host] is the computer's own words and wins over [text]. */
internal data class ChannelNote(
    @param:StringRes val text: Int,
    val args: List<Any> = emptyList(),
    val error: Boolean = false,
    val host: String? = null,
)

private fun BotChannelOutcome.Failed.note() = ChannelNote(reason.text, error = true, host = hostMessage)

/** State and actions of the Channels page for one computer. A note says "done" only for an [BotChannelOutcome.Ok]. */
internal class BotChannelsController(
    private val client: BotChannelOperationsClient,
    private val environmentId: String,
    private val scope: CoroutineScope,
    private val onChanged: () -> Unit = {},
) {
    var connections by mutableStateOf<List<BotChannelConnection>?>(null)
        private set
    var loadError by mutableStateOf<ChannelNote?>(null)
        private set
    private var running by mutableIntStateOf(0)
    private val lock = Mutex()
    val busy: Boolean get() = running > 0
    val support: ChannelSupport get() = client.supportOf(environmentId)
    private var recheck: Job? = null
    var waitingForBrowser by mutableStateOf(client.pendingOAuth?.platform)
        private set
    val notes = mutableStateMapOf<String, ChannelNote>()
    val linkCodes = mutableStateMapOf<String, ChannelLinkCode>()

    fun refresh() = run(queue = true) { reload() }

    fun connect(platform: SettingsChannelPlatform) = action(platform.name) {
        when (val started = client.connect(environmentId, platform)) {
            is BotChannelOutcome.Failed -> started.note()
            is BotChannelOutcome.Ok -> when (val value = started.value) {
                is ChannelConnectStarted.TelegramOpened -> ChannelNote(R.string.b21_channels_opened_telegram, listOf(value.botHandle))
                ChannelConnectStarted.BrowserOpened -> {
                    waitingForBrowser = platform
                    ChannelNote(R.string.b21_channels_finish_browser, listOf(SettingsChannelsLogic.platformLabel(platform)))
                }
            }
        }
    }

    fun cancelSignIn() {
        client.cancelOAuth()
        waitingForBrowser?.let { notes.remove(it.name) }
        waitingForBrowser = null
    }

    /**
     * Takes a link the app received; false when it is not the answer to a channel sign-in. A [fresh] link without a
     * waiting sign-in (the app was closed meanwhile) says so instead of doing nothing.
     */
    fun onCallback(url: String, fresh: Boolean = true): Boolean {
        val pending = client.pendingOAuth
        if (pending == null) {
            if (fresh && !client.isAnswered(url) && url.startsWith(BotChannelOperationsClient.CALLBACK_URI, ignoreCase = true)) {
                loadError = ChannelNote(BotChannelFailure.NO_PENDING_SIGN_IN.text, error = true)
            }
            return false
        }
        if (!url.startsWith(BotChannelOperationsClient.CALLBACK_URI, ignoreCase = true) || client.isAnswered(url)) return false
        run(queue = true) {
            if (client.isAnswered(url) || client.pendingOAuth == null) return@run
            val done = client.completeOAuth(url)
            waitingForBrowser = client.pendingOAuth?.platform
            notes[pending.platform.name] = when (done) {
                is BotChannelOutcome.Failed -> done.note()
                is BotChannelOutcome.Ok -> {
                    changed()
                    ChannelNote(R.string.b21_channels_connected, listOf(done.value.label()))
                }
            }
        }
        return true
    }

    fun saveByob(
        platform: SettingsChannelPlatform,
        computer: String,
        botToken: String,
        appToken: String,
        signingSecret: String,
        connectionId: String?,
        statusLabel: (SettingsChannelStatus) -> String,
        onSaved: () -> Unit,
    ) = action("byob." + platform.name) {
        when (val saved = client.configureByob(environmentId, platform, botToken, appToken, signingSecret, connectionId)) {
            is BotChannelOutcome.Failed -> saved.note()
            is BotChannelOutcome.Ok -> {
                onSaved()
                changed()
                ChannelNote(R.string.b21_channels_byob_saved, listOf(computer, statusLabel(saved.value.status)))
            }
        }
    }

    fun ping(connection: BotChannelConnection) = action(connection.connectionId) {
        val name = connection.label()
        when (val result = client.ping(environmentId, connection)) {
            is BotChannelOutcome.Failed -> result.note()
            is BotChannelOutcome.Ok -> when {
                !result.value.ok -> ChannelNote(
                    R.string.b21_channels_ping_failed, listOf(name), error = true,
                    host = result.value.message.takeIf { it.isNotEmpty() },
                )
                result.value.latencyMs != null -> ChannelNote(R.string.b21_channels_ping_ok_ms, listOf(name, result.value.latencyMs ?: 0L))
                else -> ChannelNote(R.string.b21_channels_ping_ok, listOf(name))
            }
        }
    }

    fun reconnect(connection: BotChannelConnection, statusLabel: (SettingsChannelStatus) -> String) =
        change(connection, { client.reconnect(environmentId, connection) }) {
            ChannelNote(R.string.b21_channels_reconnect_requested, listOf(statusLabel(it.status)))
        }

    fun issueLinkCode(connection: BotChannelConnection) = action(connection.connectionId) {
        linkCodes.remove(connection.connectionId)
        when (val issued = client.issueLinkCode(environmentId, connection)) {
            is BotChannelOutcome.Failed -> issued.note()
            is BotChannelOutcome.Ok -> {
                linkCodes[connection.connectionId] = issued.value
                null
            }
        }
    }

    fun unlink(connection: BotChannelConnection, user: ChannelLinkedUser) =
        change(connection, { client.unlinkUser(environmentId, connection, user.externalUserId) }) {
            ChannelNote(R.string.b21_channels_unlinked, listOf(user.displayName ?: user.externalUserId))
        }

    fun saveBindings(connection: BotChannelConnection, bindings: List<ChannelBotBinding>, onSaved: () -> Unit = {}) =
        change(connection, { client.updateBindings(environmentId, connection, bindings) }) {
            onSaved()
            ChannelNote(R.string.b21_channels_binding_saved)
        }

    fun saveTools(connection: BotChannelConnection, tools: SlackToolOptIns) = action(connection.connectionId) {
        when (val saved = client.setToolOptIns(environmentId, connection, tools)) {
            is BotChannelOutcome.Failed -> saved.note()
            is BotChannelOutcome.Ok -> {
                changed()
                ChannelNote(R.string.b21_channels_tools_saved)
            }
        }
    }

    fun warn(key: String, @StringRes text: Int) {
        notes[key] = ChannelNote(text, error = true)
    }

    private fun change(
        connection: BotChannelConnection,
        call: suspend () -> BotChannelOutcome<BotChannelConnection>,
        done: (BotChannelConnection) -> ChannelNote,
    ) = action(connection.connectionId) {
        when (val result = call()) {
            is BotChannelOutcome.Failed -> result.note()
            is BotChannelOutcome.Ok -> {
                connections = connections?.map { if (it.connectionId == result.value.connectionId) result.value else it }
                recheckWhileSettling()
                onChanged()
                done(result.value)
            }
        }
    }

    private suspend fun changed() {
        reload()
        onChanged()
    }

    private suspend fun reload() {
        when (val loaded = client.connections(environmentId)) {
            is BotChannelOutcome.Ok -> {
                connections = loaded.value
                loadError = null
                recheckWhileSettling()
            }
            is BotChannelOutcome.Failed -> loadError = loaded.note()
        }
    }

    /** A connection that is still connecting is read again on its own, for at most two minutes. */
    private fun recheckWhileSettling() {
        if (recheck?.isActive == true || connections?.none { it.isSettling } != false) return
        recheck = scope.launch {
            repeat(MAX_RECHECKS) {
                delay(RECHECK_INTERVAL_MS)
                val read = lock.withLock { client.connections(environmentId) }
                if (read !is BotChannelOutcome.Ok) return@repeat
                connections = read.value
                if (read.value.none { it.isSettling }) {
                    onChanged()
                    return@launch
                }
            }
        }
    }

    private companion object {
        const val RECHECK_INTERVAL_MS = 4_000L
        const val MAX_RECHECKS = 30
    }

    private fun action(key: String, block: suspend () -> ChannelNote?) = run {
        notes.remove(key)
        block()?.let { notes[key] = it }
    }

    /** One operation at a time. A tap while busy is ignored; [queue] keeps work that must not get lost. */
    private fun run(queue: Boolean = false, block: suspend () -> Unit) {
        if (busy && !queue) return
        running += 1
        scope.launch {
            try {
                lock.withLock { block() }
            } finally {
                running -= 1
            }
        }
    }
}

private fun BotChannelConnection.label(): String = title ?: SettingsChannelsLogic.platformLabel(platform)

/** The command that links a person's account (packages/goat2-client botChannels.ts botChannelLinkCommand). */
internal fun channelLinkCommand(connection: BotChannelConnection, code: String): String = when {
    connection.platform == SettingsChannelPlatform.TELEGRAM -> "/start ${code.trim()}"
    connection.platform == SettingsChannelPlatform.DISCORD && !connection.byob -> "/link ${code.trim()}"
    else -> "link ${code.trim()}"
}

/** The computer Channels run on: the one the page names, so a token never goes to another machine. */
internal fun channelsEnvironmentId(snapshot: SettingsSuiteSnapshot): String? =
    snapshot.goatBot.channelsHome?.environmentId
        ?: SettingsGoatBotLogic.currentHomeEnvironment(snapshot)?.id
        ?: snapshot.environments.firstOrNull { it.connected }?.id
        ?: snapshot.environments.firstOrNull()?.id

private fun SettingsChannel.toConnection() = BotChannelConnection(
    connectionId = connectionId, platform = platform, byob = false, status = status,
    displayName = workspaceLabel.takeIf { it.isNotBlank() }, botHandle = null, externalScopeId = null,
    workspaceAccess = false, hasUserToken = false, bindings = emptyList(), toolOptIns = null,
    lastError = lastError, remoteRevokeWarning = null,
)

/** Settings > Channels (RN SettingsChannelsRouteScreen.tsx, MobileBotChannelsParts.tsx, MobileBotChannelsByobParts.tsx). */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun SettingsChannelsScreen(
    snapshot: SettingsSuiteSnapshot,
    state: SettingsSuiteUiState,
    viewModel: SettingsSuiteViewModel,
) {
    val colors = GoatTheme.colors
    val computer = SettingsChannelsLogic.computerName(snapshot)
    val environmentId = channelsEnvironmentId(snapshot)
    val online = SettingsChannelsLogic.isComputerOnline(snapshot)
    val live = AttachedLiveSettings.service
    val scope = rememberCoroutineScope()
    val controller = remember(live, environmentId, online) {
        if (live == null || environmentId == null || !online) null
        else BotChannelsController(live.channels, environmentId, scope) {
            viewModel.apply(SettingsMutation.Act(SettingsControlIds.CHANNEL_REFRESH))
        }
    }
    // Telegram and the browser finish elsewhere, so the list is read again whenever the person comes back.
    LifecycleStartEffect(controller) {
        controller?.refresh()
        onStopOrDispose { }
    }
    ChannelSignInReturn(controller)

    LazyColumn(
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        if (computer == null || !online) {
            item {
                Muted(
                    when {
                        computer == null -> stringResource(R.string.b21_channels_no_computer)
                        snapshot.goatBot.channelsHome?.paired == false -> stringResource(R.string.b22_channels_home_not_paired, computer)
                        else -> stringResource(R.string.b21_channels_offline, computer)
                    },
                )
            }
            return@LazyColumn
        }
        // Without a live client (the preview) the page shows the snapshot and offers no action.
        val connections = if (controller == null) snapshot.channels.map { it.toConnection() } else controller.connections
        item {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        text = computer,
                        style = MaterialTheme.typography.titleLarge.copy(fontSize = 18.sp, fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                    )
                    if (connections != null) {
                        val count = connections.count { it.status == SettingsChannelStatus.CONNECTED }
                        Muted(stringResource(R.string.b21_channels_connected_count, count))
                    } else if (controller?.loadError == null) {
                        Muted(stringResource(R.string.b21_channels_loading))
                    }
                }
                AutomationPillButton(
                    label = stringResource(R.string.b21_channels_refresh),
                    enabled = controller != null && !controller.busy,
                    onClick = { controller?.refresh() },
                )
            }
            NoteText(controller?.loadError)
        }
        item {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                (listOf<SettingsChannelPlatform?>(null) + SettingsChannelPlatform.entries).forEach { platform ->
                    val selected = state.channelPlatformFilter == platform
                    AutomationPillButton(
                        label = platform?.let(SettingsChannelsLogic::platformLabel) ?: stringResource(R.string.b21_channels_all),
                        primary = selected,
                        role = Role.Tab,
                        selectedState = selected,
                        onClick = { viewModel.setChannelPlatformFilter(platform) },
                    )
                }
            }
        }
        val support = controller?.support ?: ChannelSupport.UNIFIED
        if (support == ChannelSupport.NONE) {
            item(key = "unsupported") { Muted(stringResource(R.string.b22_channels_unsupported)) }
            return@LazyColumn
        }
        val offered = SettingsChannelsLogic.visiblePlatforms(state.channelPlatformFilter)
            .filter { support == ChannelSupport.UNIFIED || it == SettingsChannelPlatform.SLACK }
        offered.forEach { platform ->
            item(key = "platform-${platform.name}") {
                PlatformCard(platform, computer, connections.orEmpty().filter { it.platform == platform }, controller)
            }
        }
    }
}

/** Receives the browser's return while this page is open, including one that restarted the activity. */
@Composable
private fun ChannelSignInReturn(controller: BotChannelsController?) {
    val context = LocalContext.current
    DisposableEffect(controller, context) {
        val activity: ComponentActivity? = runCatching { context.findComponentActivity() }.getOrNull()
        val listener = Consumer<Intent> { intent -> intent.dataString?.let { controller?.onCallback(it) } }
        if (controller != null) {
            activity?.addOnNewIntentListener(listener)
            activity?.intent?.dataString?.let { controller.onCallback(it, fresh = false) }
        }
        onDispose { activity?.removeOnNewIntentListener(listener) }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PlatformCard(
    platform: SettingsChannelPlatform,
    computer: String,
    connections: List<BotChannelConnection>,
    controller: BotChannelsController?,
) {
    val colors = GoatTheme.colors
    val name = SettingsChannelsLogic.platformLabel(platform)
    val enabled = controller != null && !controller.busy
    Outlined(colors.card, GoatRadius.Card) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            ChannelPlatformBrandIcon(platform = platform, size = 24.dp)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Strong(name)
                Muted(
                    stringResource(
                        when (platform) {
                            SettingsChannelPlatform.SLACK -> R.string.b21_channels_slack_detail
                            SettingsChannelPlatform.DISCORD -> R.string.b21_channels_discord_detail
                            SettingsChannelPlatform.TELEGRAM -> R.string.b21_channels_telegram_detail
                        },
                    ),
                )
            }
        }
        if (platform == SettingsChannelPlatform.DISCORD) Muted(stringResource(R.string.b21_channels_discord_intents))
        // A computer without the unified channel command keeps sign-in, tokens and Disconnect on its desktop app.
        if (controller?.support == ChannelSupport.SLACK_ONLY) {
            connections.forEach { ConnectionCard(it, controller, enabled) }
            Muted(stringResource(R.string.b22_channels_slack_desktop))
            return@Outlined
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            AutomationPillButton(
                label = stringResource(if (connections.isEmpty()) R.string.b21_channels_connect else R.string.b21_channels_add_another, name),
                primary = true,
                enabled = enabled,
                onClick = { controller?.connect(platform) },
            )
            if (controller?.waitingForBrowser == platform) {
                AutomationPillButton(stringResource(R.string.b21_channels_cancel_sign_in), enabled = enabled, onClick = controller::cancelSignIn)
            }
        }
        NoteText(controller?.notes?.get(platform.name))
        connections.forEach { ConnectionCard(it, controller, enabled) }
        ByobSection(platform, computer, connections.filter { it.byob }, controller, enabled)
        Muted(stringResource(R.string.b21_channels_desktop_only, computer))
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ConnectionCard(connection: BotChannelConnection, controller: BotChannelsController?, enabled: Boolean) {
    val colors = GoatTheme.colors
    val clipboard = LocalClipboardManager.current
    val statusLabel = rememberStatusLabels()
    var copied by remember(controller?.linkCodes?.get(connection.connectionId)) { mutableStateOf(false) }
    Outlined(colors.screen) {
        Strong(connection.label())
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            AutomationStatusBadge(stringResource(if (connection.byob) R.string.b21_channels_mode_byob else R.string.b21_channels_mode_oauth))
            AutomationStatusBadge(
                statusLabel(connection.status),
                tone = when (connection.status) {
                    SettingsChannelStatus.CONNECTED -> "online"
                    SettingsChannelStatus.ERROR -> "danger"
                    else -> "neutral"
                },
            )
        }
        ChannelConnectionFacts(connection)
        connection.lastError?.let { NoteText(ChannelNote(R.string.b21_channels_error_refused, error = true, host = it)) }
        connection.remoteRevokeWarning?.let { Muted(it) }
        if (controller == null) return@Outlined
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            AutomationPillButton(stringResource(R.string.b21_channels_ping), enabled = enabled, onClick = { controller.ping(connection) })
            AutomationPillButton(
                stringResource(R.string.b21_channels_reconnect), enabled = enabled,
                onClick = { controller.reconnect(connection, statusLabel) },
            )
            AutomationPillButton(stringResource(R.string.b21_channels_link_code), enabled = enabled, onClick = { controller.issueLinkCode(connection) })
        }
        NoteText(controller.notes[connection.connectionId])
        controller.linkCodes[connection.connectionId]?.let { code ->
            val command = channelLinkCommand(connection, code.code)
            Muted(stringResource(R.string.b21_channels_link_code_ready, code.expiresAt))
            Strong(command)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                AutomationPillButton(
                    stringResource(R.string.b21_channels_copy), primary = true,
                    onClick = {
                        clipboard.setText(AnnotatedString(command))
                        copied = true
                    },
                )
                code.deepLinkUrl?.let { url ->
                    AutomationPillButton(
                        stringResource(R.string.b21_channels_open_telegram),
                        onClick = {
                            if (AttachedLiveSettings.service?.openBrowserUrl(url) != true) {
                                controller.warn(connection.connectionId, R.string.b21_channels_error_cannot_open)
                            }
                        },
                    )
                }
            }
            if (copied) NoteText(ChannelNote(R.string.b21_channels_copied))
        }
        Muted(stringResource(R.string.b21_channels_linked_accounts, connection.linkedUsers.size))
        connection.linkedUsers.forEach { user ->
            val who = user.displayName ?: user.externalUserId
            LabelledAction(
                who, stringResource(R.string.b21_channels_unlink), stringResource(R.string.b21_channels_unlink_a11y, who), enabled,
            ) { controller.unlink(connection, user) }
        }
        if (!connection.legacySlack) BindingsSection(connection, controller, enabled)
        if (connection.platform == SettingsChannelPlatform.SLACK && connection.toolOptIns != null) {
            SlackToolsSection(connection, connection.toolOptIns, controller, enabled)
        }
    }
}

@Composable
private fun BindingsSection(connection: BotChannelConnection, controller: BotChannelsController, enabled: Boolean) {
    var open by remember(connection.connectionId) { mutableStateOf(false) }
    var scopeId by remember(connection.connectionId) { mutableStateOf("") }
    var botId by remember(connection.connectionId) { mutableStateOf("") }
    Disclosure(stringResource(R.string.b21_channels_bindings, connection.bindings.size), open) { open = !open }
    if (!open) return
    Muted(stringResource(R.string.b21_channels_bindings_detail))
    connection.bindings.forEach { binding ->
        val text = "${binding.label ?: binding.scopeId} → ${binding.botId}"
        LabelledAction(text, stringResource(R.string.b21_channels_remove), stringResource(R.string.b21_channels_remove_a11y, text), enabled) {
            controller.saveBindings(connection, connection.bindings - binding)
        }
    }
    Field(scopeId, R.string.b21_channels_scope_id, enabled) { scopeId = it }
    Field(botId, R.string.b21_channels_bot_id, enabled) { botId = it }
    AutomationPillButton(
        stringResource(R.string.b21_channels_binding_add), enabled = enabled,
        onClick = {
            val target = scopeId.trim().let { if (connection.platform == SettingsChannelPlatform.SLACK) it.uppercase() else it }
            when {
                target.isEmpty() || botId.isBlank() -> controller.warn(connection.connectionId, R.string.b21_channels_binding_missing)
                connection.bindings.any { it.scopeId == target } -> controller.warn(connection.connectionId, R.string.b21_channels_binding_duplicate)
                else -> controller.saveBindings(connection, connection.bindings + ChannelBotBinding(target, botId.trim())) {
                    scopeId = ""
                    botId = ""
                }
            }
        },
    )
}

private val SLACK_CHANNEL_ID = Regex("^[CG][A-Z0-9]{8,31}$")

@Composable
private fun SlackToolsSection(
    connection: BotChannelConnection,
    saved: SlackToolOptIns,
    controller: BotChannelsController,
    enabled: Boolean,
) {
    var open by remember(connection.connectionId) { mutableStateOf(false) }
    var draft by remember(connection.connectionId, saved) { mutableStateOf(saved) }
    var channel by remember(connection.connectionId) { mutableStateOf("") }
    Disclosure(stringResource(R.string.b21_channels_tools), open) { open = !open }
    if (!open) return
    Muted(stringResource(R.string.b21_channels_tools_detail))
    AutomationToggleRow(stringResource(R.string.b21_channels_tools_members), null, draft.members, enabled) { draft = draft.copy(members = it) }
    AutomationToggleRow(stringResource(R.string.b21_channels_tools_history), null, draft.history, enabled) { draft = draft.copy(history = it) }
    if (draft.history) {
        if (draft.historyChannelIds.isEmpty()) Muted(stringResource(R.string.b21_channels_tools_history_empty))
        draft.historyChannelIds.forEach { id ->
            LabelledAction(id, stringResource(R.string.b21_channels_remove), stringResource(R.string.b21_channels_remove_a11y, id), enabled) {
                draft = draft.copy(historyChannelIds = draft.historyChannelIds - id)
            }
        }
        Field(channel, R.string.b21_channels_tools_history_add, enabled) { channel = it }
        AutomationPillButton(
            stringResource(R.string.b21_channels_add), enabled = enabled && channel.isNotBlank(),
            onClick = {
                val id = channel.trim().uppercase()
                if (SLACK_CHANNEL_ID.matches(id)) {
                    draft = draft.copy(historyChannelIds = (draft.historyChannelIds + id).distinct())
                    channel = ""
                } else controller.warn(connection.connectionId, R.string.b21_channels_tools_history_invalid)
            },
        )
    }
    AutomationToggleRow(stringResource(R.string.b21_channels_tools_search), null, draft.search, enabled) { draft = draft.copy(search = it) }
    if (draft.search && !connection.hasUserToken) Muted(stringResource(R.string.b21_channels_tools_search_token))
    AutomationPillButton(
        stringResource(R.string.b21_channels_tools_save), primary = true, enabled = enabled && draft != saved,
        onClick = { controller.saveTools(connection, draft) },
    )
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ByobSection(
    platform: SettingsChannelPlatform,
    computer: String,
    existing: List<BotChannelConnection>,
    controller: BotChannelsController?,
    enabled: Boolean,
) {
    // Tokens stay in memory only: never saved with the screen's state.
    var open by remember(platform) { mutableStateOf(false) }
    var editing by remember(platform) { mutableStateOf<String?>(null) }
    var appToken by remember(platform) { mutableStateOf("") }
    var botToken by remember(platform) { mutableStateOf("") }
    var signingSecret by remember(platform) { mutableStateOf("") }
    val statusLabel = rememberStatusLabels()
    val slack = platform == SettingsChannelPlatform.SLACK
    Disclosure(stringResource(R.string.b21_channels_byob), open) { open = !open }
    if (open) {
        if (platform == SettingsChannelPlatform.TELEGRAM) Muted(stringResource(R.string.b21_channels_byob_telegram))
        if (existing.isNotEmpty()) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                AutomationPillButton(
                    stringResource(R.string.b21_channels_byob_new), primary = editing == null, enabled = enabled,
                    role = Role.RadioButton, selectedState = editing == null, onClick = { editing = null },
                )
                existing.forEach { bot ->
                    val selected = editing == bot.connectionId
                    AutomationPillButton(
                        bot.label(), primary = selected, enabled = enabled, role = Role.RadioButton, selectedState = selected,
                        onClick = { editing = bot.connectionId },
                    )
                }
            }
        }
        if (slack) Field(appToken, R.string.b21_channels_byob_app_token, enabled, secret = true) { appToken = it }
        Field(botToken, R.string.b21_channels_byob_bot_token, enabled, secret = true) { botToken = it }
        if (slack) Field(signingSecret, R.string.b21_channels_byob_signing_secret, enabled, secret = true) { signingSecret = it }
        AutomationPillButton(
            stringResource(R.string.b21_channels_byob_save), primary = true, enabled = enabled,
            onClick = {
                controller?.saveByob(platform, computer, botToken, appToken, signingSecret, editing, statusLabel) {
                    appToken = ""
                    botToken = ""
                    signingSecret = ""
                    editing = null
                }
            },
        )
    }
    NoteText(controller?.notes?.get("byob." + platform.name))
}

@Composable
private fun rememberStatusLabels(): (SettingsChannelStatus) -> String {
    val labels = SettingsChannelStatus.entries.associateWith {
        stringResource(
            when (it) {
                SettingsChannelStatus.CONNECTED -> R.string.b21_channels_status_connected
                SettingsChannelStatus.CONNECTING -> R.string.b21_channels_status_connecting
                SettingsChannelStatus.RECONNECTING -> R.string.b21_channels_status_reconnecting
                SettingsChannelStatus.ERROR -> R.string.b21_channels_status_error
                SettingsChannelStatus.DISABLED -> R.string.b21_channels_status_disabled
            },
        )
    }
    return { labels.getValue(it) }
}

/** The computer's short error codes in the reader's language (RN mobileBotChannels.ts botChannelErrorText). */
@StringRes
private fun knownHostError(code: String): Int? = when (code) {
    "token_revoked" -> R.string.b21_channels_host_token_revoked
    "app_uninstalled" -> R.string.b21_channels_host_app_uninstalled
    "invalid_token" -> R.string.b21_channels_host_invalid_token
    "missing_token" -> R.string.b21_channels_host_missing_token
    "owner_missing" -> R.string.b21_channels_host_owner_missing
    "workspace_mismatch" -> R.string.b21_channels_host_workspace_mismatch
    "lease_conflict" -> R.string.b21_channels_host_lease_conflict
    else -> null
}

@Composable
private fun NoteText(note: ChannelNote?) {
    if (note == null) return
    val host = note.host
    val known = host?.let(::knownHostError)
    Text(
        text = when {
            known != null -> stringResource(known)
            host != null -> host
            else -> stringResource(note.text, *note.args.toTypedArray())
        },
        style = MaterialTheme.typography.bodyMedium,
        color = if (note.error) GoatTheme.colors.danger else GoatTheme.colors.foregroundMuted,
        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
    )
}

@Composable
private fun Muted(text: String) = Text(text, style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.foregroundMuted)

@Composable
private fun Strong(text: String) =
    Text(text, style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.SemiBold), color = GoatTheme.colors.foreground)

@Composable
private fun Outlined(
    color: androidx.compose.ui.graphics.Color,
    radius: androidx.compose.ui.unit.Dp = 12.dp,
    content: @Composable ColumnScope.() -> Unit,
) {
    val shape = RoundedCornerShape(radius)
    Surface(
        color = color,
        shape = shape,
        modifier = Modifier.fillMaxWidth().border(GoatLayout.BorderWidth, GoatTheme.colors.border, shape),
    ) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp), content = content)
    }
}

@Composable
private fun Disclosure(label: String, open: Boolean, onToggle: () -> Unit) {
    Row(
        modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget).clickable(role = Role.Button, onClick = onToggle),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Strong(label)
        Muted(stringResource(if (open) R.string.b21_channels_hide else R.string.b21_channels_show))
    }
}

@Composable
private fun LabelledAction(text: String, action: String, a11y: String, enabled: Boolean, onClick: () -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(text, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.foreground)
        AutomationPillButton(action, enabled = enabled, accessibilityLabel = a11y, onClick = onClick)
    }
}

@Composable
private fun Field(value: String, @StringRes label: Int, enabled: Boolean, secret: Boolean = false, onChange: (String) -> Unit) {
    OutlinedTextField(
        value = value,
        onValueChange = onChange,
        label = { Text(stringResource(label)) },
        singleLine = true,
        enabled = enabled,
        visualTransformation = if (secret) PasswordVisualTransformation() else androidx.compose.ui.text.input.VisualTransformation.None,
        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = if (secret) KeyboardType.Password else KeyboardType.Text),
        modifier = Modifier.fillMaxWidth(),
    )
}
