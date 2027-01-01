package si.goat.mobile.features.secrets

import si.goat.mobile.designsystem.components.clearFocusOnOutsideTouch
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.util.Base64
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.Public
import androidx.compose.material.icons.outlined.Shield
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.produceState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.SecureFlagPolicy
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.designsystem.components.GoatChip
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.components.GoatSheetGrabber
import si.goat.mobile.designsystem.components.GoatSheetHeader
import si.goat.mobile.designsystem.components.GoatSegmentedControl
import si.goat.mobile.designsystem.components.GoatSwitchRow
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.sheet
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretProvider
import si.goat.mobile.features.media.viewer.ZoomableImagePreview

private val SecretSheetRadius = 28.dp
private const val SCRIM_ALPHA = 0.32f

/**
 * The bottom sheet every secret surface uses. A sheet is a window of its own, so it needs its own secure flag besides the one on
 * the activity behind it.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SecretModalSheet(title: String, onDismiss: () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    SecureWindowEffect()
    val colors = GoatTheme.colors
    // GoatModalSheet with rounder corners: it takes no shape, and a clip around it cuts off the bottom of the sheet.
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        modifier = Modifier.clearFocusOnOutsideTouch(),
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        shape = RoundedCornerShape(topStart = SecretSheetRadius, topEnd = SecretSheetRadius),
        containerColor = colors.sheet,
        contentColor = colors.foreground,
        tonalElevation = 0.dp,
        scrimColor = Color.Black.copy(alpha = SCRIM_ALPHA),
        dragHandle = { GoatSheetGrabber() },
        contentWindowInsets = { WindowInsets.navigationBars.union(WindowInsets.ime).only(WindowInsetsSides.Bottom) },
        properties = ModalBottomSheetProperties(securePolicy = SecureFlagPolicy.SecureOn, shouldDismissOnBackPress = true),
    ) {
        GoatSheetHeader(title = title, onClose = onDismiss)
        content()
    }
}

/** What the request asks for, in the words of the agent. Everything here is untrusted text. */
data class SecretRequestDescription(
    val label: String,
    val reason: String = "",
    val placeholder: String? = null,
    val providers: List<InboxSecretProvider> = emptyList(),
)

internal class SecretSheetActions(
    val onSend: () -> Unit,
    val onChoose: (VaultChoiceItem) -> Unit,
    val onUseFromPhone: (PendingComposerSecretChip) -> Unit,
    val onDecline: () -> Unit,
    val onRetryCheck: () -> Unit,
    val onCheckMachine: () -> Unit = {},
    val onScanMachine: (() -> Unit)? = null,
    val onSetUpSealing: () -> Unit = {},
    val onTakeOver: (() -> Unit)? = null,
    val onHandBack: (() -> Unit)? = null,
    val onFieldFocused: () -> Unit = {},
)

@Composable
internal fun SecretRequestSheet(
    request: SecretRequestDescription,
    flow: SecretAnswerFlow,
    enabled: Boolean,
    phoneSecrets: List<PendingComposerSecretChip>,
    actions: SecretSheetActions,
    onDismiss: () -> Unit,
    gone: SecretRequestGone? = null,
    setup: SealingSetupState? = null,
) {
    val text = rememberSecretVaultText()
    SecretModalSheet(title = text.sheetTitle, onDismiss = onDismiss) {
        SecretRequestSheetContent(request, flow, enabled, phoneSecrets, actions, gone = gone, setup = setup)
    }
}

/**
 * Order matters here: GOAT's own statements about the route and the address come first, the agent's words after them, and the
 * address is never drawn inside the page picture.
 */
@Composable
internal fun SecretRequestSheetContent(
    request: SecretRequestDescription,
    flow: SecretAnswerFlow,
    enabled: Boolean,
    phoneSecrets: List<PendingComposerSecretChip>,
    actions: SecretSheetActions,
    modifier: Modifier = Modifier,
    gone: SecretRequestGone? = null,
    setup: SealingSetupState? = null,
) {
    val text = rememberSecretVaultText()
    val colors = GoatTheme.colors
    val type = GoatTheme.type
    val context = flow.context
    val draft = flow.draft
    val fieldsEnabled = enabled && !flow.busy && !flow.isOver && !context.inputLocked

    LaunchedEffect(draft.hasValue, context) { flow.rememberTarget() }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = GoatLayout.ScreenHorizontalPadding)
            .padding(bottom = 20.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            if (gone != null) {
                Text(
                    text.gone(gone, wasSending = flow.busy),
                    style = type.body,
                    color = colors.warning,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Assertive },
                )
            }
            SecretRouteBadge(context.route, showDetail = !flow.cannotCompareNumber)
            if (flow.cannotCompareNumber) Text(text.cannotCompare, style = type.caption, color = colors.foregroundMuted)
            if (context.route.tier == SecretRouteTrustTier.CHECK_FAILED || context.route.tier == SecretRouteTrustTier.UNVERIFIED) {
                GoatSecondaryButton(text = text.retryCheck, onClick = actions.onRetryCheck, enabled = enabled && !flow.busy)
            }
            SecretSealingActions(flow, enabled && !flow.busy, actions, setup)
            SecretOriginRow(context)
        }

        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(displayLabel(request.label).orEmpty(), style = type.sectionTitle, color = colors.foreground, modifier = Modifier.semantics { heading() })
            displayLabel(request.reason, maxChars = 600)?.let { reason ->
                Text(text.agentNoteTitle, style = type.caption, color = colors.foregroundMuted)
                Text(reason, style = type.body, color = colors.foreground)
            }
        }

        RemoteVaultLocationBanner(flow, enabled = enabled && !flow.busy)

        context.previewImageDataUrl?.let { SecretPagePreview(it) }

        // The list of cards or the note below it says it already.
        context.skip?.takeUnless { it == SecretVaultSkipReason.ACCOUNT_CHOICE && (flow.savedCards.isNotEmpty() || flow.cardsLookAlike) }?.let { Text(text.skip(it, context.route.targetMachine), style = type.caption, color = colors.foregroundMuted) }

        if (flow.hidesReferences && (context.choices.isNotEmpty() || request.providers.isNotEmpty() && draft.kind == InboxSecretKind.SECRET)) {
            Text(text.sealedNeedsTyping, style = type.caption, color = colors.foregroundMuted)
        }

        if (context.choices.isNotEmpty() && draft.kind != InboxSecretKind.CARD && !flow.hidesReferences) {
            SecretChoiceGroup(text.savedChoicesTitle) {
                context.choices.forEach { choice ->
                    GoatChip(
                        label = text.savedChoice(choice.name, choice.username),
                        enabled = fieldsEnabled && !flow.routeChanged,
                        onClick = { actions.onChoose(choice) },
                    )
                }
            }
        }

        if (flow.savedCards.isNotEmpty()) {
            SecretChoiceGroup(text.savedCardsTitle) {
                flow.savedCards.forEach { card ->
                    SavedCardRow(card.name, selected = draft.savedCard?.id == card.id, enabled = fieldsEnabled) { draft.selectCard(card) }
                }
                SavedCardRow(text.anotherCard, selected = draft.savedCard == null, enabled = fieldsEnabled) { draft.selectCard(null) }
            }
        }
        if (flow.cardsLookAlike) Text(text.cardsLookAlike, style = type.caption, color = colors.foregroundMuted)

        if (draft.kind == InboxSecretKind.SECRET && request.providers.isNotEmpty() && !context.inputLocked && !flow.hidesReferences) {
            val sources = listOf(InboxSecretProvider("", text.sourceValue)) + request.providers
            GoatSegmentedControl(
                options = sources.map { it.label },
                selectedIndex = sources.indexOfFirst { it.id == draft.providerId }.coerceAtLeast(0),
                onSelect = { if (fieldsEnabled) draft.selectProvider(sources[it].id) },
            )
        }

        SecretFields(request, flow, fieldsEnabled, actions.onFieldFocused)

        // A chip with a provider holds an op:// reference and not a value.
        val usableSecrets = if (flow.hidesReferences) phoneSecrets.filter { it.providerId.isEmpty() } else phoneSecrets
        if (draft.kind == InboxSecretKind.SECRET && usableSecrets.isNotEmpty()) {
            SecretChoiceGroup(text.fromThisPhoneTitle) {
                usableSecrets.forEach { chip ->
                    GoatChip(label = text.useFromPhone(chip.name), enabled = fieldsEnabled, onClick = { actions.onUseFromPhone(chip) })
                }
            }
        }

        if (flow.canSaveToVault) {
            GoatSwitchRow(
                title = text.saveToVault,
                checked = draft.saveToVault,
                onCheckedChange = { draft.saveToVault = it },
                subtitle = text.saveToVaultDetail(flow.vaultName),
                enabled = fieldsEnabled,
                modifier = Modifier.clip(RoundedCornerShape(GoatRadius.SegmentedTrack)).background(colors.groupedCard),
            )
        }

        SecretFlowMessages(flow)

        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (flow.routeChanged) {
                GoatPrimaryButton(text = text.confirmAgain, onClick = flow::acceptRouteChange, enabled = enabled && !flow.busy, fullWidth = true)
            } else {
                GoatPrimaryButton(
                    text = when {
                        flow.busy -> text.sending
                        draft.saveToVault && flow.canSaveToVault -> text.saveAndSend
                        else -> text.sendOnce
                    },
                    onClick = actions.onSend,
                    enabled = fieldsEnabled && flow.replyValid,
                    fullWidth = true,
                )
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                GoatSecondaryButton(
                    text = text.decline,
                    onClick = actions.onDecline,
                    enabled = enabled && !flow.busy,
                    fullWidth = true,
                    modifier = Modifier.weight(1f),
                )
                actions.onTakeOver?.let {
                    GoatSecondaryButton(text.takeOver, it, Modifier.weight(1f), enabled = enabled && !flow.busy, fullWidth = true)
                }
                actions.onHandBack?.let {
                    GoatSecondaryButton(text.handBack, it, Modifier.weight(1f), enabled = enabled && !flow.busy, fullWidth = true)
                }
            }
            Text(text.privacyNote, style = type.caption, color = colors.foregroundMuted)
        }
    }
}

@Composable
private fun SecretFields(request: SecretRequestDescription, flow: SecretAnswerFlow, enabled: Boolean, onFocused: () -> Unit) {
    val text = rememberSecretVaultText()
    val draft = flow.draft
    when (draft.kind) {
        InboxSecretKind.SECRET -> {
            val reference = draft.providerId.isNotEmpty()
            GoatRecessedSecretField(
                state = draft.field(SecretRequestDraft.FIELD_SECRET),
                label = if (reference) request.providers.firstOrNull { it.id == draft.providerId }?.label ?: text.source1Password else text.secretValue,
                placeholder = if (reference) text.referencePlaceholder else displayLabel(request.placeholder).orEmpty(),
                enabled = enabled,
                sensitive = !reference,
                autofill = if (flow.context.oneTimeCode) SecretAutofillMode.ONE_TIME_CODE else SecretAutofillMode.OFF,
                showPaste = true,
                errorMessage = if (reference && draft.hasValue && !flow.replyValid) text.referenceInvalid else null,
                onFocused = onFocused,
            )
        }
        InboxSecretKind.LOGIN -> Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            GoatRecessedSecretField(
                state = draft.field(SecretRequestDraft.FIELD_USERNAME),
                label = text.username,
                enabled = enabled,
                sensitive = false,
                autofill = SecretAutofillMode.USERNAME,
                keyboardType = KeyboardType.Email,
                imeAction = ImeAction.Next,
                onFocused = onFocused,
            )
            GoatRecessedSecretField(
                state = draft.field(SecretRequestDraft.FIELD_PASSWORD),
                label = text.password,
                enabled = enabled,
                autofill = SecretAutofillMode.PASSWORD,
                imeAction = ImeAction.Next,
                onFocused = onFocused,
            )
            GoatRecessedSecretField(
                state = draft.field(SecretRequestDraft.FIELD_AUTHENTICATOR),
                label = text.authenticatorKey,
                enabled = enabled,
                onFocused = onFocused,
            )
        }
        InboxSecretKind.CARD -> if (draft.savedCard != null) Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            // The code of the next card starts hidden.
            key(draft.savedCard?.id) {
                GoatRecessedSecretField(
                    draft.field("cvc"), text.cvc, enabled = enabled, keyboardType = KeyboardType.NumberPassword, showPaste = false, onFocused = onFocused,
                )
            }
            Text(text.savedCardCode, style = GoatTheme.type.caption, color = GoatTheme.colors.foregroundMuted)
        } else Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            GoatRecessedSecretField(
                draft.field("number"), text.cardNumber, enabled = enabled, keyboardType = KeyboardType.NumberPassword,
                imeAction = ImeAction.Next, onFocused = onFocused,
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                GoatRecessedSecretField(
                    draft.field("expiryMonth"), text.expiryMonth, Modifier.weight(1f), "MM", enabled, sensitive = false,
                    keyboardType = KeyboardType.Number, imeAction = ImeAction.Next, onFocused = onFocused,
                )
                GoatRecessedSecretField(
                    draft.field("expiryYear"), text.expiryYear, Modifier.weight(1f), "YYYY", enabled, sensitive = false,
                    keyboardType = KeyboardType.Number, imeAction = ImeAction.Next, onFocused = onFocused,
                )
            }
            GoatRecessedSecretField(
                draft.field("cvc"), text.cvc, enabled = enabled, keyboardType = KeyboardType.NumberPassword,
                imeAction = ImeAction.Next, showPaste = false, onFocused = onFocused,
            )
            GoatRecessedSecretField(
                draft.field("name"), text.cardName, enabled = enabled, sensitive = false, keyboardType = KeyboardType.Text, onFocused = onFocused,
            )
        }
    }
}

@Composable
private fun SecretFlowMessages(flow: SecretAnswerFlow) {
    val text = rememberSecretVaultText()
    val colors = GoatTheme.colors
    val machine = flow.context.route.targetMachine
    val message = when {
        flow.routeChanged -> text.routeChanged
        flow.draft.startedOver && !flow.draft.hasValue -> text.startedOver
        flow.draft.timedOut && !flow.draft.hasValue -> text.timedOut
        flow.notice == SecretFlowNotice.VAULT_REFUSED -> text.vaultRefused(machine)
        flow.notice == SecretFlowNotice.VAULT_FAILED -> text.vaultFailed
        flow.isOver -> text.sealedUnclear
        flow.notice == SecretFlowNotice.SEAL_CANCELLED -> text.sealCancelled
        flow.notice == SecretFlowNotice.SEAL_EXPIRED -> text.sealExpired
        flow.notice == SecretFlowNotice.SEAL_NOT_SENT -> text.sealNotSent
        flow.notice == SecretFlowNotice.CARD_NOT_CONFIRMED -> text.cardNotConfirmed
        flow.notice == SecretFlowNotice.CARD_GONE && flow.draft.savedCard == null -> text.cardGone
        flow.notice == SecretFlowNotice.SEAL_KEY_REPLACED -> text.sealKeyReplaced(flow.context.route.hubName)
        flow.draft.submission == SecretSubmission.NOT_SENT -> text.notSent
        else -> return
    }
    Text(
        text = message,
        style = GoatTheme.type.body,
        color = when {
            flow.routeChanged || flow.draft.startedOver || flow.draft.timedOut -> colors.warning
            flow.notice == SecretFlowNotice.SEAL_CANCELLED -> colors.foregroundMuted
            else -> colors.danger
        },
        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
    )
}

/** What the person can do about a way that is not sealed. The trust button is always there, and the others lead to a sealed one. */
@Composable
private fun SecretSealingActions(flow: SecretAnswerFlow, enabled: Boolean, actions: SecretSheetActions, setup: SealingSetupState?) {
    val text = rememberSecretVaultText()
    val route = flow.context.route
    if (route.tier == SecretRouteTrustTier.HUB_NOT_SEALED) GoatSecondaryButton(text = text.trustHub, onClick = flow::trustHub, enabled = enabled)
    if (flow.canCheckMachine) GoatSecondaryButton(text = text.checkMachine, onClick = actions.onCheckMachine, enabled = enabled)
    if (flow.sealing == SealingState.OFFER_REFUSED) {
        Text(text.offerRefused(route.targetMachine), style = GoatTheme.type.caption, color = GoatTheme.colors.foregroundMuted)
    }
    val scan = actions.onScanMachine
    if (flow.canScanMachine && scan != null) GoatSecondaryButton(text = text.scanMachine, onClick = scan, enabled = enabled)
    if (flow.canSetUpSealing && setup != null) SealingSetupStep(setup, route.hubName, enabled, actions.onSetUpSealing)
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun SecretChoiceGroup(title: String, content: @Composable () -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(title, style = GoatTheme.type.caption, color = GoatTheme.colors.foregroundMuted, modifier = Modifier.semantics { heading() })
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) { content() }
    }
}

/** The whole name on as many lines as it needs. Two cards can differ in their last digits only. */
@Composable
private fun SavedCardRow(name: String, selected: Boolean, enabled: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(GoatRadius.Card)
    Row(
        Modifier.fillMaxWidth().padding(vertical = 4.dp).clip(shape).background(colors.card, shape)
            .border(GoatLayout.BorderWidth, if (selected) colors.foreground else colors.border, shape)
            .selectable(selected, enabled = enabled, role = Role.RadioButton, onClick = onClick)
            .heightIn(min = GoatLayout.MinTouchTarget).padding(horizontal = 14.dp, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(name, Modifier.weight(1f), style = GoatTheme.type.rowTitle, color = if (enabled) colors.foreground else colors.foregroundMuted)
        // Its place stays free, so that a pick does not wrap the name anew.
        Icon(Icons.Outlined.Check, contentDescription = null, tint = if (selected) colors.foreground else Color.Transparent, modifier = Modifier.size(18.dp))
    }
}

/** How the answer travels, stated by GOAT. Color marks only a warning or a lock. */
@Composable
internal fun SecretRouteBadge(route: SecretRouteTrust, showDetail: Boolean, modifier: Modifier = Modifier) {
    val text = rememberSecretVaultText()
    val colors = GoatTheme.colors
    val tint = when {
        route.tier == SecretRouteTrustTier.UNVERIFIED || route.tier == SecretRouteTrustTier.CHECK_FAILED -> colors.danger
        route.tier.isWarning -> colors.warning
        else -> colors.foregroundMuted
    }
    val icon = when {
        route.tier.isWarning -> Icons.Outlined.WarningAmber
        route.tier == SecretRouteTrustTier.NOT_CONNECTED || route.tier == SecretRouteTrustTier.NOT_REPORTED ||
            route.tier == SecretRouteTrustTier.CHECKING -> Icons.Outlined.Shield
        else -> Icons.Outlined.Lock
    }
    Row(modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        SecretLineIcon(icon, tint)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                text = text.routeTitle(route),
                style = GoatTheme.type.pill,
                color = if (route.tier.isWarning) tint else colors.foreground,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            )
            if (showDetail) {
                text.routeDetail(route)?.let { Text(it, style = GoatTheme.type.caption, color = colors.foregroundMuted) }
            }
        }
    }
}

@Composable
private fun SecretOriginRow(context: SecretVaultContext) {
    val text = rememberSecretVaultText()
    val colors = GoatTheme.colors
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        SecretLineIcon(Icons.Outlined.Public, if (context.originRejected) colors.danger else colors.foregroundMuted)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            val origin = context.canonicalOrigin
            if (origin != null) {
                Text(text.originLabel, style = GoatTheme.type.caption, color = colors.foregroundMuted)
                // Never shortened: the end of a long address is the part that tells two sites apart.
                Text(origin, style = GoatTheme.type.mono.copy(fontFamily = FontFamily.Monospace), color = colors.foreground)
            } else {
                Text(
                    when {
                        context.originRejected -> text.originRejected
                        context.factsLoaded -> text.originMissing
                        else -> text.originNotLoaded
                    },
                    style = GoatTheme.type.pill,
                    color = if (context.originRejected) colors.danger else colors.foregroundMuted,
                )
            }
        }
    }
}

@Composable
internal fun SecretLineIcon(icon: ImageVector, tint: Color) {
    Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.padding(top = 1.dp).size(16.dp))
}

@Composable
internal fun SecretPagePreview(dataUrl: String) {
    val text = rememberSecretVaultText()
    val colors = GoatTheme.colors
    val preview by produceState<ImageBitmap?>(null, dataUrl) {
        value = withContext(Dispatchers.Default) { decodeSecretPreview(dataUrl)?.asImageBitmap() }
    }
    val image = preview ?: return
    val shape = RoundedCornerShape(GoatRadius.SegmentedTrack)
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(text.previewCaption, style = GoatTheme.type.caption, color = colors.foregroundMuted)
        // Tapping opens it full screen, where the address bar in the picture can be zoomed and read. The full-screen window
        // keeps the sheet's secure flag.
        ZoomableImagePreview(
            bitmap = image,
            contentDescription = text.previewDescription,
            contentScale = ContentScale.Fit,
            secure = true,
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(max = 220.dp)
                .clip(shape)
                .background(colors.groupedCard, shape)
                .border(GoatLayout.HairlineWidth, colors.border, shape),
        )
    }
}

private const val MAX_PREVIEW_CHARS = 2_800_000
private const val MAX_PREVIEW_SIDE = 8_192
private const val PREVIEW_TARGET_SIDE = 1_080
private val previewPrefixes = listOf("data:image/png;base64,", "data:image/jpeg;base64,", "data:image/webp;base64,")

/** Decodes a small raster preview. Anything else, or anything large, shows no picture. */
internal fun decodeSecretPreview(dataUrl: String): Bitmap? {
    val prefix = previewPrefixes.firstOrNull { dataUrl.startsWith(it) } ?: return null
    if (dataUrl.length > MAX_PREVIEW_CHARS) return null
    return runCatching {
        val bytes = Base64.decode(dataUrl.substring(prefix.length), Base64.DEFAULT)
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
        val side = maxOf(bounds.outWidth, bounds.outHeight)
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0 || side > MAX_PREVIEW_SIDE) return null
        var sample = 1
        while (side / (sample * 2) >= PREVIEW_TARGET_SIDE) sample *= 2
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, BitmapFactory.Options().apply { inSampleSize = sample })
    }.getOrNull()
}
