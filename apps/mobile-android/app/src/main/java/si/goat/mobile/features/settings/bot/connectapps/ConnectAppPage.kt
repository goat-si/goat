package si.goat.mobile.features.settings.bot.connectapps

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.components.GoatTextField
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.bot.ConnectorApprovalCard
import si.goat.mobile.features.settings.bot.ConnectorAccount
import si.goat.mobile.features.settings.provideraccounts.ConnectorBrandChip

/** One app: what it is for, how it stands, whose account it uses, and what can be done about it. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ConnectAppPage(
    app: ConnectApp, state: ConnectAppsUiState, controller: ConnectAppsController, onOpenSettings: ((SettingsRoute) -> Unit)?, modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val computer = state.machine?.label.orEmpty()
    val busy = state.busyAppId != null
    Column(
        modifier.fillMaxWidth().verticalScroll(rememberScrollState()).imePadding().navigationBarsPadding().padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
            ConnectorBrandChip(app.id, size = 56.dp, bordered = false)
            Text(stringResource(app.descriptionRes), Modifier.weight(1f), style = GoatType.Body, color = colors.foreground)
        }
        PageCard {
            Text(stringResource(app.stateRes), style = GoatType.Body, color = if (app.state == ConnectAppState.FAILED) colors.danger else colors.foreground)
            if (app.reviewTools.isNotEmpty()) {
                Text(stringResource(R.string.connect_apps_review_tools), style = GoatType.SectionTitle, color = colors.foreground)
                Text(app.reviewTools.joinToString("\n") { it.replace('_', ' ') }, style = GoatType.Caption, color = colors.foregroundMuted)
            }
            app.failureDetail?.let { Text(it, style = GoatType.Caption, color = colors.foregroundMuted) }
            val label = when {
                app.action == ConnectAppAction.UNAVAILABLE -> null
                app.state == ConnectAppState.NEEDS_RECONSENT -> stringResource(R.string.connect_apps_allow)
                app.action.pressable && (app.action != ConnectAppAction.REVIEW || app.reconfirm) -> stringResource(app.action.labelRes)
                else -> null
            }
            if (label != null) {
                GoatPrimaryButton(
                    label, enabled = !busy, fullWidth = true,
                    onClick = { if (app.state == ConnectAppState.NEEDS_RECONSENT) controller.reconsent(app) else controller.act(app) },
                )
            }
        }
        app.approval?.let { approval ->
            ConnectorApprovalCard(approval, busy, onApprove = { controller.decide(app, true) }, onDeny = { controller.decide(app, false) })
        }
        if (app.action == ConnectAppAction.CONNECTING && app.signInMode != ConnectSignInMode.NONE) FinishInBrowser(app, busy, controller)
        if (app.action == ConnectAppAction.ADD_ON_COMPUTER) AddOnComputer(app, computer, controller::refresh)
        if (app.accounts.isNotEmpty()) {
            PageCard {
                PageTitle(stringResource(R.string.connect_apps_accounts))
                app.accounts.forEach { AccountRow(it, amongOthers = app.accounts.size > 1) }
            }
        }
        if (app.installed && app.state != ConnectAppState.PENDING_APPROVAL && app.state != ConnectAppState.CONNECTING && !app.turnedOff) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (app.state == ConnectAppState.CONNECTED && !app.needsReauth && app.signInMode != ConnectSignInMode.NONE && !app.unavailable) {
                    GoatSecondaryButton(stringResource(R.string.connect_apps_action_sign_in_again), enabled = !busy, onClick = { controller.connect(app) })
                }
                if (app.signedIn && !app.disconnectOnComputer) GoatSecondaryButton(stringResource(R.string.connect_apps_sign_out), enabled = !busy, onClick = { controller.signOut(app) })
                if (!app.disconnectOnComputer) GoatSecondaryButton(stringResource(R.string.connect_apps_disconnect), enabled = !busy, destructive = true, onClick = { controller.disconnect(app) })
            }
            val leaving = if (app.disconnectOnComputer) stringResource(R.string.connect_apps_disconnect_on_computer) else stringResource(R.string.connect_apps_disconnect_detail, computer)
            Text(leaving, style = GoatType.Caption, color = colors.foregroundMuted)
        }
        val canChangeClient = app.signInMode == ConnectSignInMode.ONE_TAP || (app.signInMode == ConnectSignInMode.GUIDED_CLIENT && app.hasOwnClient)
        if (app.installed && canChangeClient && !app.unavailable && !app.turnedOff && app.state != ConnectAppState.CONNECTING && app.state != ConnectAppState.PENDING_APPROVAL) {
            // A saved Google client is used without asking, so a wrong one has to be replaceable from here.
            val label = if (app.signInMode == ConnectSignInMode.GUIDED_CLIENT) R.string.connect_apps_change_client else R.string.connect_apps_own_client
            GoatSecondaryButton(stringResource(label), enabled = !busy, onClick = { controller.openSetup(app) })
        }
        if (app.installed && onOpenSettings != null) {
            GoatSecondaryButton(stringResource(R.string.connect_apps_bot_access), onClick = { onOpenSettings(SettingsRoute.CONNECTORS) })
        }
    }
}

@Composable
internal fun PageCard(content: @Composable () -> Unit) = Column(
    Modifier.fillMaxWidth().clip(RoundedCornerShape(GoatRadius.Card)).background(GoatTheme.colors.card).padding(16.dp),
    verticalArrangement = Arrangement.spacedBy(12.dp),
) { content() }

@Composable
internal fun PageTitle(text: String) = Text(text, Modifier.semantics { heading() }, style = GoatType.SectionTitle, color = GoatTheme.colors.foreground)

@Composable
private fun AccountRow(account: ConnectorAccount, amongOthers: Boolean) {
    val colors = GoatTheme.colors
    Column(Modifier.fillMaxWidth().semantics(mergeDescendants = true) { }) {
        // A long address wraps, so the part after the @ is never lost.
        Text(account.shownName(amongOthers), style = GoatType.Body, color = colors.foreground, maxLines = 3, overflow = TextOverflow.Ellipsis)
        val notes = listOfNotNull(
            stringResource(R.string.connect_apps_account_default).takeIf { account.isDefault },
            stringResource(R.string.connect_apps_account_signed_out).takeIf { account.needsSignIn },
        )
        if (notes.isNotEmpty()) Text(notes.joinToString(" · "), style = GoatType.Caption, color = if (account.needsSignIn) colors.attention else colors.foregroundMuted)
    }
}

/** What to do when nobody installed the app yet. Said as steps, because this phone cannot do it. */
@Composable
private fun AddOnComputer(app: ConnectApp, computer: String, onCheck: () -> Unit) = PageCard {
    PageTitle(stringResource(R.string.connect_apps_add_title))
    Steps(
        stringResource(R.string.connect_apps_add_step_open, computer),
        stringResource(R.string.connect_apps_add_step_add, app.name),
        stringResource(if (app.signInMode == ConnectSignInMode.NONE) R.string.connect_apps_add_step_done else R.string.connect_apps_add_step_sign_in),
    )
    if (app.macOnly) Text(stringResource(R.string.connect_apps_add_mac_only), style = GoatType.Caption, color = GoatTheme.colors.foregroundMuted)
    GoatSecondaryButton(stringResource(R.string.connect_apps_add_check), onClick = onCheck, fullWidth = true)
}

@Composable
internal fun Steps(vararg steps: String) = Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
    val colors = GoatTheme.colors
    steps.forEachIndexed { index, step ->
        Row(Modifier.semantics(mergeDescendants = true) { }, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Text("${index + 1}", Modifier.alignByBaseline(), style = GoatType.Body, color = colors.foregroundMuted)
            Text(step, Modifier.weight(1f).alignByBaseline(), style = GoatType.Body, color = colors.foreground)
        }
    }
}

/** A provider can end its sign-in on an address only the computer opens. The whole address finishes it from here. */
@Composable
private fun FinishInBrowser(app: ConnectApp, busy: Boolean, controller: ConnectAppsController) = PageCard {
    var address by remember(app.id) { mutableStateOf("") }
    PageTitle(stringResource(R.string.connect_apps_paste_title))
    Text(stringResource(R.string.connect_apps_paste_detail), style = GoatType.Caption, color = GoatTheme.colors.foregroundMuted)
    GoatTextField(address, { address = it }, stringResource(R.string.connect_apps_paste_label), enabled = !busy)
    GoatPrimaryButton(
        stringResource(R.string.connect_apps_paste_submit), enabled = !busy && address.isNotBlank(), fullWidth = true,
        onClick = { controller.finishSignIn(app, address) },
    )
    GoatSecondaryButton(stringResource(R.string.connect_apps_cancel_sign_in), enabled = !busy, fullWidth = true, onClick = { controller.cancelSignIn(app) })
}
