package si.goat.mobile.features.settings.provideraccounts

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import java.util.Locale
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.designsystem.components.GoatProviderInstanceBadgeGlyph
import si.goat.mobile.designsystem.components.GoatProviderKind
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.hairline
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.localizedSettingsText
import si.goat.mobile.features.settings.snapshotFor
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.threads.maskProviderEmail
import si.goat.mobile.features.threads.providerDriverLabel

/**
 * Interactive Settings > Provider accounts screen (`P0-A4`) wired to all 5 `provider_auth_*` frames.
 * Follows GOAT 2 Recessed Precision: tactile monochrome grouped cards, 0.5dp hairlines, 12sp floor,
 * >= 48dp touch targets, masked email reveal, and immediate secret-draft disposal.
 */
@Composable
internal fun SettingsProviderAccountsScreen(
    viewModel: SettingsSuiteViewModel,
    suiteState: SettingsSuiteUiState,
    routeEnvironmentId: String? = null,
    modifier: Modifier = Modifier,
) {
    // Re-check lazily when loadState advances (e.g., after CutoverGatedGoatCoreClient creates LiveGoatCoreClient);
    // SettingsSuiteViewModel caches the controller on viewModelScope so it survives config changes.
    val controller = remember(viewModel, suiteState.loadState) { viewModel.providerAuthController() }
    val colors = GoatTheme.colors

    if (controller == null) {
        Column(
            modifier = modifier.fillMaxSize().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(localizedSettingsText("Provider accounts unavailable"), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            Text(
                localizedSettingsText("Connect a paired machine to view or manage provider sign-in."),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
        }
        return
    }

    LaunchedEffect(controller, suiteState.loadState) { controller.syncNow() }
    DisposableEffect(controller) { onDispose { controller.clearAllDrafts() } }

    val authState by controller.uiState.collectAsStateWithLifecycle()
    val accountsState by controller.accounts.uiState.collectAsStateWithLifecycle()
    val snapshot = suiteState.snapshotFor(SettingsRoute.PROVIDER_ACCOUNTS)
    val selectedIds = suiteState.effectiveScope.selectedEnvironmentIds
    val connectedEnvIds = remember(snapshot, selectedIds, routeEnvironmentId, authState.environments) {
        val fromSuite = snapshot?.environments
            ?.filter { env -> env.connected && (routeEnvironmentId == null || env.id == routeEnvironmentId) && (selectedIds == null || env.id in selectedIds) }
            ?.map { it.id }
            .orEmpty()
        if (fromSuite.isNotEmpty()) {
            fromSuite
        } else {
            authState.environments.values
                .filter { env -> env.connected && (routeEnvironmentId == null || env.environmentId == routeEnvironmentId) && (selectedIds == null || env.environmentId in selectedIds) }
                .map { it.environmentId }
        }
    }

    if (connectedEnvIds.isEmpty()) {
        Column(
            modifier = modifier.fillMaxSize().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(localizedSettingsText("No connected environment"), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            Text(localizedSettingsText("Select a connected environment."), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
        }
        return
    }

    LazyColumn(
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        items(connectedEnvIds, key = { it }) { envId ->
            val envSnap = authState.environments[envId]
            val envLabel = envSnap?.label
                ?: snapshot?.environments?.firstOrNull { it.id == envId }?.label
                ?: envId
            ProviderEnvironmentSection(
                environmentId = envId,
                environmentLabel = envLabel,
                snapshot = envSnap,
                authState = authState,
                controller = controller,
            )
        }
    }

    ProviderAccountDialogs(accountsState, controller.accounts)

    authState.pendingSignOut?.let { target ->
        AlertDialog(
            onDismissRequest = controller::cancelSignOut,
            containerColor = colors.card,
            title = { Text(localizedSettingsText("Sign out of ${target.displayName}?"), style = MaterialTheme.typography.titleLarge, color = colors.foreground) },
            text = {
                Text(
                    localizedSettingsText("Running threads sharing this sign-in on ${target.environmentLabel} will stop. Thread history is kept."),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            },
            dismissButton = {
                TextButton(
                    onClick = controller::cancelSignOut,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(localizedSettingsText("Cancel"), color = colors.foregroundMuted)
                }
            },
            confirmButton = {
                TextButton(
                    onClick = controller::confirmSignOut,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(localizedSettingsText("Sign out"), color = colors.danger)
                }
            },
        )
    }
}

@Composable
private fun ProviderEnvironmentSection(
    environmentId: String,
    environmentLabel: String,
    snapshot: ProviderEnvironmentSnapshot?,
    authState: ProviderAuthUiState,
    controller: ProviderAuthController,
) {
    val colors = GoatTheme.colors
    val providers = snapshot?.providers.orEmpty()
    val canManage = snapshot?.canManageProviders == true
    val refreshing = environmentId in authState.refreshingEnvs
    val envError = authState.envErrorById[environmentId]

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            text = environmentLabel,
            style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 4.dp),
        )
        Surface(
            color = colors.groupedCard,
            shape = RoundedCornerShape(14.dp),
            border = BorderStroke(0.5.dp, colors.hairline),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(modifier = Modifier.fillMaxWidth()) {
                if (!canManage) {
                    Column(
                        modifier = Modifier.padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Text(localizedSettingsText("Limited permissions"), style = MaterialTheme.typography.titleSmall, color = colors.foreground)
                        Text(
                            localizedSettingsText("This session can view $environmentLabel's providers, but sign-in and sign-out require GOAT on desktop."),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                    }
                    HorizontalDivider(thickness = 0.5.dp, color = colors.hairline)
                }
                if (providers.isEmpty()) {
                    Text(
                        text = localizedSettingsText("Other providers can be configured in web or desktop Settings."),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(16.dp),
                    )
                } else {
                    remember(providers) { groupedProviderAccounts(providers) }.forEachIndexed { groupIndex, accounts ->
                        accounts.forEachIndexed { index, provider ->
                            if (groupIndex + index > 0) HorizontalDivider(thickness = 0.5.dp, color = colors.hairline)
                            ProviderAccountCardRow(
                                environmentId = environmentId,
                                environmentLabel = environmentLabel,
                                provider = provider,
                                canManage = canManage,
                                authState = authState,
                                controller = controller,
                            )
                        }
                        val driver = accounts.first().takeIf { canManage && it.isAccountEditable && accounts.any(ProviderAccountRecord::installed) }?.driver
                        if (driver != null) {
                            HorizontalDivider(thickness = 0.5.dp, color = colors.hairline)
                            AddAccountRow(driver) { controller.accounts.openAdd(environmentId, environmentLabel, driver) }
                        }
                    }
                }
                if (!envError.isNullOrBlank()) {
                    HorizontalDivider(thickness = 0.5.dp, color = colors.hairline)
                    Text(
                        text = localizedSettingsText(envError),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.danger,
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
                    )
                }
                HorizontalDivider(thickness = 0.5.dp, color = colors.hairline)
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .clickable(enabled = !refreshing, role = Role.Button) {
                            controller.refreshEnvironment(environmentId)
                        }
                        .padding(horizontal = 16.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(
                            text = localizedSettingsText(if (refreshing) "Refreshing providers…" else "Refresh providers"),
                            style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                            color = colors.foreground,
                        )
                        Text(
                            text = localizedSettingsText("Re-check signed-in provider accounts and available models"),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                    }
                }
            }
        }
    }
}

/** A text button in the account's header; a screen reader also hears whose it is. */
@Composable
private fun AccountActionButton(action: String, account: String, color: Color, enabled: Boolean, onClick: () -> Unit) {
    val label = localizedSettingsText(action)
    TextButton(
        onClick = onClick,
        enabled = enabled,
        contentPadding = PaddingValues(horizontal = 8.dp),
        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget).semantics { contentDescription = "$label, $account" },
    ) {
        Text(label, color = color)
    }
}

@Composable
private fun AddAccountRow(driver: String, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val label = localizedSettingsText("Add another account")
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .semantics(mergeDescendants = true) { contentDescription = "$label, ${providerDriverLabel(driver)}" }
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(Icons.Rounded.Add, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(22.dp))
        Text(label, style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium), color = colors.foreground)
    }
}

@Composable
private fun ProviderAccountCardRow(
    environmentId: String,
    environmentLabel: String,
    provider: ProviderAccountRecord,
    canManage: Boolean,
    authState: ProviderAuthUiState,
    controller: ProviderAuthController,
) {
    val colors = GoatTheme.colors
    val uriHandler = LocalUriHandler.current
    val key = ProviderAuthController.accountKey(environmentId, provider.instanceId)
    val flow = provider.effectiveAuthState
    val busy = key in authState.busyKeys
    val choosingMethod = authState.choosingMethodKey == key
    val errorText = authState.errorByKey[key]
    val drafts = authState.draftValuesByKey[key].orEmpty()
    val emailRevealed = key in authState.revealedEmailKeys
    val signedIn = provider.isSignedIn
    val active = flow.isActive
    val isAsideSetupCopyState = provider.driver == "aside" && !active && !signedIn &&
        (!provider.canAuthenticate || provider.authStatus.equals("unauthenticated", ignoreCase = true) || provider.authStatus.equals("unknown", ignoreCase = true))
    val needsExternalSetup = !active && !signedIn && (!provider.canAuthenticate || (provider.driver == "acpRegistry" && flow.methods?.isEmpty() == true))
    val statusText = when {
        active || flow.phase == ProviderAuthPhase.FAILED || flow.phase == ProviderAuthPhase.CANCELLED ->
            flow.message?.takeIf { it.isNotBlank() } ?: flow.phase.wire.replaceFirstChar { it.uppercaseChar() }
        signedIn -> "Signed in"
        isAsideSetupCopyState -> ASIDE_SETUP_GUIDANCE_ENGLISH
        !provider.installed -> "Not installed on $environmentLabel"
        needsExternalSetup -> "Follow the provider's docs to finish setup."
        else -> "Not signed in"
    }
    val renderedStatusText = localizedSettingsText(statusText)
    val distinctProbeDetail = if (isAsideSetupCopyState) {
        distinctAsideProbeMessage(provider.message, renderedStatusText)
    } else {
        null
    }

    Column(
        modifier = Modifier.fillMaxWidth().padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Row(
            horizontalArrangement = Arrangement.spacedBy(10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            GoatProviderInstanceBadgeGlyph(
                kind = GoatProviderKind.resolveInstance(provider.driver, provider.instanceId, provider.displayName),
                accentHex = provider.accentColor,
                size = 22.dp,
                tint = colors.foreground,
            )
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    text = provider.displayName,
                    style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                )
                Text(
                    text = renderedStatusText,
                    style = MaterialTheme.typography.bodySmall,
                    color = if (flow.phase == ProviderAuthPhase.FAILED) colors.danger else colors.foregroundMuted,
                )
                if (distinctProbeDetail != null) {
                    Text(
                        text = distinctProbeDetail,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
            }
            if (canManage && !active && provider.isAccountEditable) {
                AccountActionButton("Edit", provider.displayName, colors.foregroundMuted, enabled = !busy) {
                    controller.accounts.openEdit(environmentId, environmentLabel, provider)
                }
                if (provider.isAccountRemovable) {
                    AccountActionButton("Remove", provider.displayName, colors.danger, enabled = !busy) {
                        controller.accounts.requestRemove(environmentId, environmentLabel, provider)
                    }
                }
            }
        }

        if (signedIn && !active && !provider.email.isNullOrBlank()) {
            val a11y = localizedSettingsText(if (emailRevealed) "Hide account email" else "Reveal account email")
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .semantics { contentDescription = a11y }
                    .clickable(role = Role.Button) { controller.toggleRevealEmail(environmentId, provider.instanceId) },
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = if (emailRevealed) provider.email else maskProviderEmail(provider.email) ?: "••••••@••••••",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
        }

        if (canManage) {
            ProviderInteractionBody(
                environmentId = environmentId,
                provider = provider,
                flow = flow,
                drafts = drafts,
                busy = busy,
                controller = controller,
                openUrl = { raw ->
                    val safe = ProviderAuthWireCodec.parseSafeHttpUrl(raw)
                    if (safe == null) {
                        controller.reportError(environmentId, provider.instanceId, "Could not open the sign-in page.")
                    } else {
                        runCatching { uriHandler.openUri(safe) }.onFailure {
                            controller.reportError(environmentId, provider.instanceId, "Could not open the sign-in page.")
                        }
                    }
                },
            )
        }

        if (!errorText.isNullOrBlank()) {
            Text(text = localizedSettingsText(errorText), style = MaterialTheme.typography.bodySmall, color = colors.danger)
        }

        if (canManage && choosingMethod && !active) {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                for (method in flow.methods.orEmpty()) {
                    OutlinedButton(
                        onClick = { controller.startSignIn(environmentId, provider.instanceId, method.id) },
                        enabled = !busy,
                        modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text(method.name, color = colors.foreground)
                    }
                }
                TextButton(
                    onClick = controller::cancelChoosingMethod,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(localizedSettingsText("Cancel"), color = colors.foregroundMuted)
                }
            }
        }

        if (canManage) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (active && flow.flowId != null) {
                    OutlinedButton(
                        onClick = { controller.cancelSignIn(environmentId, provider) },
                        enabled = !busy,
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text(localizedSettingsText("Cancel sign-in"), color = colors.foreground)
                    }
                } else if (needsExternalSetup && !provider.documentationUrl.isNullOrBlank()) {
                    OutlinedButton(
                        onClick = {
                            runCatching { uriHandler.openUri(provider.documentationUrl) }.onFailure {
                                controller.reportError(environmentId, provider.instanceId, "Could not open the provider docs.")
                            }
                        },
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text(localizedSettingsText("Open docs"), color = colors.foreground)
                    }
                } else if (!active && provider.canUseAuth && (provider.canAuthenticate || provider.driver == "acpRegistry")) {
                    Button(
                        onClick = { controller.chooseSignIn(environmentId, provider) },
                        enabled = !busy,
                        colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text(localizedSettingsText(if (signedIn) "Change account" else "Sign in"))
                    }
                }
                if (!active && signedIn && provider.canUseAuth && provider.allowsLogout) {
                    TextButton(
                        onClick = { controller.requestSignOut(environmentId, environmentLabel, provider) },
                        enabled = !busy,
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text(localizedSettingsText("Sign out"), color = colors.danger)
                    }
                }
            }
        }

        if (provider.driver == "aside") {
            AsideShareActiveThreadRow(shareActiveThreadMcp = provider.shareActiveThreadMcp)
        }
    }
}

internal const val ASIDE_SETUP_GUIDANCE_ENGLISH: String =
    "Uses your Aside CLI sign-in (aside login) or a Remote Control API token in desktop Settings."

/** Returns a trimmed `probe.message` only when it adds information beyond the localized setup guidance. */
internal fun distinctAsideProbeMessage(probeMessage: String?, localizedGuidance: String): String? {
    val trimmed = probeMessage?.trim().orEmpty()
    if (trimmed.isEmpty()) return null
    val normalizedProbe = normalizeAsideCopy(trimmed)
    if (normalizedProbe == normalizeAsideCopy(localizedGuidance) ||
        normalizedProbe == normalizeAsideCopy(ASIDE_SETUP_GUIDANCE_ENGLISH)
    ) {
        return null
    }
    return trimmed
}

private fun normalizeAsideCopy(text: String): String =
    text.trim().replace(Regex("\\s+"), " ").lowercase(Locale.ROOT)

@Composable
private fun AsideShareActiveThreadRow(shareActiveThreadMcp: Boolean) {
    val colors = GoatTheme.colors
    val title = localizedSettingsText("Share active GOAT thread")
    val stateLabel = localizedSettingsText(if (shareActiveThreadMcp) "On" else "Off")
    val hint = localizedSettingsText(
        "While an Aside turn runs, its goat2 MCP server acts as that GOAT thread. Each turn has its own ID, so other conversations and programs cannot act as the thread.",
    )
    val desktopNote = localizedSettingsText("Change this in GOAT desktop Settings.")

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .semantics(mergeDescendants = true) {},
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        HorizontalDivider(thickness = 0.5.dp, color = colors.hairline)
        Row(
            modifier = Modifier.fillMaxWidth().padding(top = 2.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = title,
                style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                color = colors.foreground,
                modifier = Modifier.weight(1f).padding(end = 12.dp),
            )
            Text(
                text = stateLabel,
                style = MaterialTheme.typography.bodyMedium.copy(
                    fontWeight = if (shareActiveThreadMcp) FontWeight.SemiBold else FontWeight.Medium,
                ),
                color = if (shareActiveThreadMcp) colors.foreground else colors.foregroundMuted,
            )
        }
        Text(
            text = "$hint $desktopNote",
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
        )
    }
}

@Composable
private fun ProviderInteractionBody(
    environmentId: String,
    provider: ProviderAccountRecord,
    flow: ProviderAuthState,
    drafts: Map<String, String>,
    busy: Boolean,
    controller: ProviderAuthController,
    openUrl: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val interaction = flow.interaction

    when (interaction) {
        is ProviderAuthInteraction.DeviceCode -> {
            GoatSelectionContainer {
                Text(
                    text = localizedSettingsText("Enter code ${interaction.userCode} on the sign-in page."),
                    style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                    color = colors.foreground,
                )
            }
        }
        is ProviderAuthInteraction.Terminal -> {
            val cleanOutput = remember(interaction.output) { ProviderAuthWireCodec.stripAnsi(interaction.output) }
            Surface(
                color = colors.screen,
                shape = RoundedCornerShape(10.dp),
                border = BorderStroke(0.5.dp, colors.hairline),
                modifier = Modifier.fillMaxWidth().heightIn(max = 220.dp),
            ) {
                GoatSelectionContainer {
                    Text(
                        text = cleanOutput,
                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                        color = colors.foreground,
                        modifier = Modifier.verticalScroll(rememberScrollState()).padding(12.dp),
                    )
                }
            }
            if (flow.isActive) {
                OutlinedTextField(
                    value = drafts[ProviderAuthController.FIELD_TERMINAL].orEmpty(),
                    onValueChange = { controller.updateDraftValue(environmentId, provider.instanceId, ProviderAuthController.FIELD_TERMINAL, it, limit = 4095) },
                    label = { Text(localizedSettingsText("Terminal response")) },
                    enabled = !busy,
                    singleLine = true,
                    visualTransformation = PasswordVisualTransformation(),
                    keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false, keyboardType = KeyboardType.Password),
                    modifier = Modifier.fillMaxWidth(),
                )
                Button(
                    onClick = { controller.submitTerminalResponse(environmentId, provider) },
                    enabled = !busy,
                    colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(localizedSettingsText("Send response"))
                }
            }
        }
        is ProviderAuthInteraction.Credentials -> {
            if (flow.isActive) {
                for (field in interaction.fields) {
                    OutlinedTextField(
                        value = drafts[field.name].orEmpty(),
                        onValueChange = { controller.updateDraftValue(environmentId, provider.instanceId, field.name, it) },
                        label = { Text(field.label) },
                        enabled = !busy,
                        singleLine = true,
                        visualTransformation = if (field.secret) PasswordVisualTransformation() else VisualTransformation.None,
                        keyboardOptions = KeyboardOptions(
                            capitalization = KeyboardCapitalization.None,
                            autoCorrectEnabled = false,
                            keyboardType = if (field.secret) KeyboardType.Password else KeyboardType.Ascii,
                        ),
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                Button(
                    onClick = { controller.submitCredentials(environmentId, provider) },
                    enabled = !busy,
                    colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(localizedSettingsText("Connect"))
                }
            }
        }
        else -> Unit
    }

    val signInUrl = flow.signInUrl
    if (!signInUrl.isNullOrBlank()) {
        OutlinedButton(
            onClick = {
                if (interaction is ProviderAuthInteraction.Browser && interaction.requiresConsent) {
                    controller.acceptBrowserConsent(environmentId, provider) { openUrl(signInUrl) }
                } else {
                    openUrl(signInUrl)
                }
            },
            enabled = !busy,
            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
        ) {
            Text(localizedSettingsText("Open sign-in page"), color = colors.foreground)
        }
    }

    if (flow.isActive && flow.flowId != null && flow.acceptsCallback) {
        val callbackDraft = drafts[ProviderAuthController.FIELD_CALLBACK].orEmpty()
        OutlinedTextField(
            value = callbackDraft,
            onValueChange = { controller.updateDraftValue(environmentId, provider.instanceId, ProviderAuthController.FIELD_CALLBACK, it) },
            label = { Text(localizedSettingsText("Final localhost URL")) },
            enabled = !busy,
            singleLine = true,
            keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false, keyboardType = KeyboardType.Uri),
            modifier = Modifier.fillMaxWidth(),
        )
        Button(
            onClick = { controller.completeCallback(environmentId, provider) },
            enabled = !busy && callbackDraft.trim().isNotEmpty(),
            colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
        ) {
            Text(localizedSettingsText("Continue"))
        }
    }
}
