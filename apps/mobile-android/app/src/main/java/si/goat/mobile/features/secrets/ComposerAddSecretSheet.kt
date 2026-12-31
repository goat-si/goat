package si.goat.mobile.features.secrets

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.components.GoatSegmentedControl
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretProvider
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.inbox.inboxSecretValid

/** Adds a secret to the message being written, from the attachment menu or `/secret`. The message gets the name, or a 1Password reference. */
@Composable
fun ComposerAddSecretSheet(threadKey: String, providers: List<InboxSecretProvider>, onDismiss: () -> Unit) {
    val text = rememberSecretVaultText()
    SecretModalSheet(title = text.addSecret, onDismiss = onDismiss) {
        ComposerAddSecretContent(threadKey, providers, onDone = onDismiss)
    }
}

@Composable
internal fun ComposerAddSecretContent(
    threadKey: String,
    providers: List<InboxSecretProvider>,
    onDone: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val store = LocalPendingSecretsStore.current
    val text = rememberSecretVaultText()
    // Held by the store, so it is cleared by the two-minute rule and survives an accidental swipe.
    val entry = remember(store, threadKey) { store.newSecret(threadKey) }
    val name = entry.name
    val value = entry.value
    val providerId = entry.providerId
    DisposableEffect(store, threadKey) {
        val held = store.holdThread(threadKey)
        onDispose { held.close() }
    }

    val enteredName = name.text.toString().trim()
    val enteredValue = value.text.toString().trim()
    val problem = if (enteredName.isEmpty()) null else store.nameProblem(threadKey, enteredName, enteredValue.ifEmpty { null })
    val referenceValid = providerId.isEmpty() ||
        inboxSecretValid(InboxSecretKind.SECRET, InboxSecretReply.Reference(providerId, enteredValue))
    val ready = enteredName.isNotEmpty() && enteredValue.isNotEmpty() && referenceValid && problem != SecretNameProblem.INVALID

    Column(
        modifier = modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = GoatLayout.ScreenHorizontalPadding)
            .padding(bottom = 20.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        GoatRecessedSecretField(
            state = name,
            label = text.nameLabel,
            placeholder = text.namePlaceholder,
            sensitive = false,
            imeAction = ImeAction.Next,
            errorMessage = when (problem) {
                SecretNameProblem.INVALID -> text.nameInvalid
                SecretNameProblem.TAKEN -> text.nameTaken
                null -> null
            },
        )
        if (providers.isNotEmpty()) {
            val sources = listOf(InboxSecretProvider("", text.sourceValue)) + providers
            GoatSegmentedControl(
                options = sources.map { it.label },
                selectedIndex = sources.indexOfFirst { it.id == providerId }.coerceAtLeast(0),
                onSelect = {
                    if (sources[it].id != providerId) value.clearText()
                    entry.providerId = sources[it].id
                },
            )
        }
        GoatRecessedSecretField(
            state = value,
            label = if (providerId.isEmpty()) text.secretValue else providers.firstOrNull { it.id == providerId }?.label ?: text.source1Password,
            placeholder = if (providerId.isEmpty()) "" else text.referencePlaceholder,
            sensitive = providerId.isEmpty(),
            showPaste = true,
            errorMessage = if (enteredValue.isNotEmpty() && !referenceValid) text.referenceInvalid else null,
        )
        Text(if (providerId.isEmpty()) text.composerNote else text.referenceNote, style = GoatTheme.type.caption, color = GoatTheme.colors.foregroundMuted)
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            GoatPrimaryButton(
                text = if (problem == SecretNameProblem.TAKEN) text.replaceExisting else text.add,
                enabled = ready,
                fullWidth = true,
                onClick = {
                    val added = store.add(threadKey, enteredName, enteredValue, providerId, replace = problem == SecretNameProblem.TAKEN)
                    if (added != null) {
                        entry.clear()
                        onDone()
                    }
                },
            )
            GoatSecondaryButton(text = text.cancel, fullWidth = true, onClick = { entry.clear(); onDone() })
        }
    }
}
