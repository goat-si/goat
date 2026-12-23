package si.goat.mobile.features.secrets

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.PopupProperties
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * A secret by name only. The composer and sent messages both use it, so the reference behind it never shows as text.
 */
@Composable
fun SecretNameChip(name: String, modifier: Modifier = Modifier, secured: Boolean = true, onCard: Boolean = false) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(GoatRadius.Chip)
    Row(
        modifier = modifier
            .heightIn(min = GoatLayout.ChipMinHeight)
            .clip(shape)
            .background(if (secured && !onCard) colors.groupedCard else colors.card, shape)
            .border(GoatLayout.HairlineWidth, if (secured) colors.border else colors.foregroundMuted, shape)
            .padding(horizontal = 10.dp, vertical = 5.dp),
        horizontalArrangement = Arrangement.spacedBy(5.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Outlined.Lock, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(13.dp))
        Text(name, style = GoatTheme.type.pill, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

/**
 * The keys that go with the message being written, above the text field. [onPasteAsText] puts a value back into the message after
 * the person confirmed it twice.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ComposerSecretChipStrip(threadKey: String, onPasteAsText: (String) -> Unit, modifier: Modifier = Modifier) {
    val store = LocalPendingSecretsStore.current
    val text = rememberSecretVaultText()
    val all by remember(store, threadKey) { store.chips(threadKey) }.collectAsStateWithLifecycle()
    val chips = all.filterNot { it.sent }
    DisposableEffect(store, threadKey) {
        val held = store.holdThread(threadKey)
        onDispose { held.close() }
    }
    if (chips.isEmpty()) return
    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        if (chips.any { !it.secured }) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text.pastedKeysFound,
                    style = GoatTheme.type.caption,
                    color = GoatTheme.colors.foregroundMuted,
                    modifier = Modifier.weight(1f).semantics { liveRegion = LiveRegionMode.Polite },
                )
                GoatPillButton(text = text.secureAll, onClick = { store.secureAll(threadKey) })
            }
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            chips.forEach { chip -> ComposerSecretChip(store, threadKey, chip, onPasteAsText) }
        }
    }
}

@Composable
private fun ComposerSecretChip(
    store: PendingComposerSecretsStore,
    threadKey: String,
    chip: PendingComposerSecretChip,
    onPasteAsText: (String) -> Unit,
) {
    val text = rememberSecretVaultText()
    val colors = GoatTheme.colors
    var open by remember(chip.id) { mutableStateOf(false) }
    Box {
        Box(
            modifier = Modifier
                .heightIn(min = GoatLayout.MinTouchTarget)
                .clip(RoundedCornerShape(GoatRadius.Chip))
                .clickable(role = Role.Button) { open = true }
                .semantics(mergeDescendants = true) { contentDescription = text.chipDescription(chip.name, chip.masked) },
            contentAlignment = Alignment.Center,
        ) {
            SecretNameChip(chip.name, Modifier.clearAndSetSemantics { }, chip.secured)
        }
        if (open) {
            SecureWindowEffect()
            DropdownMenu(
                expanded = true,
                onDismissRequest = { open = false },
                shape = RoundedCornerShape(GoatRadius.Card),
                containerColor = colors.card,
                tonalElevation = 0.dp,
                border = BorderStroke(GoatLayout.HairlineWidth, colors.border),
                properties = PopupProperties(focusable = true, securePolicy = SecureFlagPolicy.SecureOn),
            ) {
                ComposerSecretChipDetails(store, threadKey, chip, onPasteAsText, onClose = { open = false })
            }
        }
    }
}

private enum class ChipStep { DETAILS, RENAME, PASTE_WARNING }

@Composable
internal fun ComposerSecretChipDetails(
    store: PendingComposerSecretsStore,
    threadKey: String,
    chip: PendingComposerSecretChip,
    onPasteAsText: (String) -> Unit,
    onClose: () -> Unit,
) {
    val text = rememberSecretVaultText()
    val colors = GoatTheme.colors
    var step by remember(chip.id) { mutableStateOf(ChipStep.DETAILS) }
    var revealed by remember(chip.id) { mutableStateOf(false) }
    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { revealed = false }
    Column(Modifier.width(280.dp).padding(horizontal = 14.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        when (step) {
            ChipStep.DETAILS -> {
                Text(chip.name, style = GoatTheme.type.rowTitle, color = colors.foreground)
                Text(
                    text = if (revealed) store.value(threadKey, chip.id).orEmpty() else chip.masked,
                    style = GoatTheme.type.mono,
                    color = colors.foregroundMuted,
                    maxLines = 6,
                    overflow = TextOverflow.Ellipsis,
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    GoatPillButton(if (revealed) text.hide else text.reveal, { revealed = !revealed }, Modifier.weight(1f), fullWidth = true)
                    GoatPillButton(text.rename, { step = ChipStep.RENAME }, Modifier.weight(1f), fullWidth = true)
                }
                GoatPillButton(text.pasteAsText, { step = ChipStep.PASTE_WARNING }, fullWidth = true)
                GoatPillButton(text.remove, { store.remove(threadKey, chip.id); onClose() }, destructive = true, fullWidth = true)
            }
            ChipStep.RENAME -> {
                val name = remember(chip.id) { TextFieldState(chip.name) }
                var problem by remember(chip.id) { mutableStateOf<SecretNameProblem?>(null) }
                val submit = { replace: Boolean ->
                    problem = store.rename(threadKey, chip.id, name.text.toString().trim(), replace)
                    if (problem == null) step = ChipStep.DETAILS
                }
                GoatRecessedSecretField(
                    state = name,
                    label = text.nameLabel,
                    sensitive = false,
                    errorMessage = when (problem) {
                        SecretNameProblem.INVALID -> text.nameInvalid
                        SecretNameProblem.TAKEN -> text.nameTaken
                        null -> null
                    },
                )
                if (problem == SecretNameProblem.TAKEN) GoatPillButton(text.replaceExisting, { submit(true) }, fullWidth = true)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    GoatPillButton(text.cancel, { step = ChipStep.DETAILS }, Modifier.weight(1f), fullWidth = true)
                    GoatPillButton(text.save, { submit(false) }, Modifier.weight(1f), fullWidth = true)
                }
            }
            ChipStep.PASTE_WARNING -> {
                Text(text.pasteAsTextWarning, style = GoatTheme.type.body, color = colors.foreground)
                GoatPillButton(text.cancel, { step = ChipStep.DETAILS }, fullWidth = true)
                GoatPillButton(
                    text = text.pasteAsTextConfirm,
                    onClick = {
                        store.value(threadKey, chip.id)?.let(onPasteAsText)
                        store.remove(threadKey, chip.id)
                        onClose()
                    },
                    destructive = true,
                    fullWidth = true,
                )
            }
        }
    }
}
