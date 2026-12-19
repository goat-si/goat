package si.goat.mobile.features.reviewdecisions

import androidx.compose.foundation.layout.heightIn
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.ui.theme.GoatTheme

/**
 * Dialog states surfaced when an existing thread receives a `?prompt=` link.
 *
 * RN truth:
 * - apps/mobile/src/features/prompt-links/useThreadPromptLink.ts:15-42
 * - apps/mobile/src/features/prompt-links/prompt-link-actions.ts:12-37
 */
sealed interface ThreadPromptLinkDialog {
    val title: String
    val message: String

    data class Refused(
        override val message: String,
        override val title: String = "Could not open link",
    ) : ThreadPromptLinkDialog

    data class Notice(
        override val message: String,
        override val title: String = "Prompt from a link",
    ) : ThreadPromptLinkDialog

    data class ConfirmReplace(
        override val message: String,
        val promptText: String,
        override val title: String = "Linked prompt ready. Replace draft?",
    ) : ThreadPromptLinkDialog
}

/**
 * Stateful controller for the existing-thread `?prompt=` flow, mountable by lane A3 inside
 * `ThreadDetailScreen`.
 *
 * RN truth:
 * - apps/mobile/src/features/prompt-links/useThreadPromptLink.ts:15-42
 * - apps/mobile/src/features/prompt-links/prompt-link-actions.ts:12-37
 * - apps/mobile/src/features/prompt-links/prompt-link-model.ts:44-47
 */
class ThreadPromptLinkController {
    private val _dialog = MutableStateFlow<ThreadPromptLinkDialog?>(null)
    val dialog: StateFlow<ThreadPromptLinkDialog?> = _dialog.asStateFlow()

    private var handledPrompt: String? = null

    fun handle(
        promptParam: String?,
        threadDraftKey: String?,
        readCurrentDraft: () -> String,
        onApplyDraft: (String) -> Unit,
        onClearPromptParam: () -> Unit,
        draftsLoadFailed: Boolean = false,
    ) {
        if (promptParam == null) {
            handledPrompt = null
            return
        }
        if (threadDraftKey == null || handledPrompt == promptParam) return
        handledPrompt = promptParam
        onClearPromptParam()

        val parsed = PromptLinksResolver.parseThreadLinkPrompt(mapOf("prompt" to promptParam))
        when (parsed) {
            is ThreadPromptParse.Refused -> {
                _dialog.value = ThreadPromptLinkDialog.Refused(message = parsed.message)
                return
            }
            is ThreadPromptParse.Ready -> {
                val prompt = parsed.prompt ?: return
                if (draftsLoadFailed) {
                    _dialog.value = ThreadPromptLinkDialog.Refused(
                        message = "Drafts could not be loaded, so the prompt was not added.",
                    )
                    return
                }
                val notice = PromptLinksResolver.promptNotice(prompt)
                when (PromptLinksResolver.linkedDraftAction(readCurrentDraft(), prompt.text)) {
                    LinkedDraftAction.FILL -> {
                        onApplyDraft(prompt.text)
                        _dialog.value = ThreadPromptLinkDialog.Notice(message = notice)
                    }
                    LinkedDraftAction.KEEP -> {
                        _dialog.value = ThreadPromptLinkDialog.Notice(message = notice)
                    }
                    LinkedDraftAction.ASK -> {
                        _dialog.value = ThreadPromptLinkDialog.ConfirmReplace(
                            message = notice,
                            promptText = prompt.text,
                        )
                    }
                }
            }
        }
    }

    fun confirmReplace(onApplyDraft: (String) -> Unit) {
        val current = _dialog.value as? ThreadPromptLinkDialog.ConfirmReplace ?: return
        _dialog.value = null
        onApplyDraft(current.promptText)
    }

    fun keepMine() {
        _dialog.value = null
    }

    fun dismiss() {
        _dialog.value = null
    }
}

/**
 * Mountable Compose helper for lane A3 (`ThreadDetailScreen`): consumes a linked `?prompt=` param,
 * applies or confirms against the thread draft, and renders RN's alert dialogs.
 */
@Composable
fun ThreadPromptLinkHost(
    promptParam: String?,
    threadDraftKey: String?,
    readCurrentDraft: () -> String,
    onApplyDraft: (String) -> Unit,
    onClearPromptParam: () -> Unit,
    draftsLoadFailed: Boolean = false,
    controller: ThreadPromptLinkController = remember { ThreadPromptLinkController() },
) {
    LaunchedEffect(promptParam, threadDraftKey, draftsLoadFailed) {
        controller.handle(
            promptParam = promptParam,
            threadDraftKey = threadDraftKey,
            readCurrentDraft = readCurrentDraft,
            onApplyDraft = onApplyDraft,
            onClearPromptParam = onClearPromptParam,
            draftsLoadFailed = draftsLoadFailed,
        )
    }
    val dialog by controller.dialog.collectAsState()
    val colors = GoatTheme.colors
    when (val active = dialog) {
        null -> Unit
        is ThreadPromptLinkDialog.ConfirmReplace -> {
            AlertDialog(
                onDismissRequest = controller::keepMine,
                confirmButton = {
                    TextButton(
                        onClick = { controller.confirmReplace(onApplyDraft) },
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) {
                        Text("Replace", fontSize = 14.sp, color = colors.foreground)
                    }
                },
                dismissButton = {
                    TextButton(
                        onClick = controller::keepMine,
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) {
                        Text("Keep mine", fontSize = 14.sp, color = colors.foregroundMuted)
                    }
                },
                title = { Text(active.title, fontSize = 18.sp, color = colors.foreground) },
                text = { Text(active.message, fontSize = 14.sp, color = colors.foreground) },
                containerColor = colors.card,
            )
        }
        is ThreadPromptLinkDialog.Notice, is ThreadPromptLinkDialog.Refused -> {
            AlertDialog(
                onDismissRequest = controller::dismiss,
                confirmButton = {
                    TextButton(
                        onClick = controller::dismiss,
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) {
                        Text("OK", fontSize = 14.sp, color = colors.foreground)
                    }
                },
                title = { Text(active.title, fontSize = 18.sp, color = colors.foreground) },
                text = { Text(active.message, fontSize = 14.sp, color = colors.foreground) },
                containerColor = colors.card,
            )
        }
    }
}
