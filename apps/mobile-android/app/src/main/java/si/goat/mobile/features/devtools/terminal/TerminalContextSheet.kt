package si.goat.mobile.features.devtools.terminal

import si.goat.mobile.designsystem.components.GoatFormSheetBack
import si.goat.mobile.designsystem.components.rememberGoatFormSheet
import si.goat.mobile.designsystem.components.clearFocusOnOutsideTouch
import si.goat.mobile.R
import androidx.compose.ui.res.stringResource
import android.content.Context
import android.content.ContextWrapper
import androidx.activity.ComponentActivity
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.ViewModelProvider
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.TerminalOutputLine
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.navigation.WorkspaceTabViewModelsHolder

/** Recent plain text lines offered for attaching, without the blank lines at the end. */
fun terminalAttachableLines(output: List<TerminalOutputLine>): List<String> =
    output.takeLast(MAX_ATTACHABLE_LINES).map { TerminalAnsiParser.stripAnsi(it.text).trimEnd() }.dropLastWhile(String::isEmpty)

/**
 * The selected lines as a fenced block. Android has no terminal context record to send yet, so the output travels as
 * text. The fence is longer than any run of backticks inside, so the output cannot close it.
 */
fun terminalAttachmentText(title: String, lines: List<String>): String {
    val longestRun = lines.maxOfOrNull { line -> BACKTICKS.findAll(line).maxOfOrNull { it.value.length } ?: 0 } ?: 0
    val fence = "`".repeat(maxOf(3, longestRun + 1))
    return "$title:\n${fence}text\n${lines.joinToString("\n")}\n$fence"
}

/** Adds the block after what the person already wrote in the thread's composer. */
fun attachTerminalOutputToDraft(drafts: ThreadDraftStore, threadKey: String, text: String) {
    drafts.mutate(threadKey) { current ->
        val merged = if (current.draftText.isBlank()) "$text\n" else current.draftText.trimEnd() + "\n\n$text\n"
        current.copy(draftText = merged, draftRevision = current.draftRevision + 1L)
    }
}

/** The thread composer's draft store of this app session, or null outside the workspace activity. */
internal fun threadDraftStoreFor(context: Context, coreClient: GoatCoreClient): ThreadDraftStore? {
    var current: Context? = context
    while (current is ContextWrapper && current !is ComponentActivity) current = current.baseContext
    val activity = current as? ComponentActivity ?: return null
    return ViewModelProvider(activity)[WorkspaceTabViewModelsHolder::class.java].draftStore(coreClient)
}

private const val MAX_ATTACHABLE_LINES = 200

/** COMPOSER_CONTEXT_TERMINAL_TEXT_MAX_CHARS (packages/contracts/src/composerContext.ts:48). */
internal const val MAX_ATTACHED_TERMINAL_CHARS = 64_000
private val BACKTICKS = Regex("`+")

/** RN TerminalContextSheet.tsx: pick a range of recent output and attach it to the thread's composer. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TerminalContextSheet(
    lines: List<String>,
    onDismiss: () -> Unit,
    onAttach: (List<String>) -> Unit,
) {
    val colors = GoatTheme.colors
    var range by remember(lines) { mutableStateOf(lines.indices) }
    var anchor by remember(lines) { mutableStateOf<Int?>(null) }
    val selected = lines.slice(range)
    val tooLong = selected.sumOf { it.length + 1 } > MAX_ATTACHED_TERMINAL_CHARS
    val listState = rememberLazyListState(initialFirstVisibleItemIndex = lines.lastIndex.coerceAtLeast(0))

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = colors.card,
        contentColor = colors.foreground,
        shape = RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp),
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().navigationBarsPadding().padding(horizontal = 16.dp).padding(bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                text = stringResource(R.string.b25_a4_attach_title),
                style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
            Text(
                text = if (tooLong) stringResource(R.string.b25_a4_attach_too_long) else stringResource(R.string.b25_a4_attach_hint),
                style = MaterialTheme.typography.bodySmall,
                color = if (tooLong) colors.danger else colors.foregroundMuted,
            )
            LazyColumn(
                state = listState,
                modifier = Modifier.fillMaxWidth().weight(1f, fill = false).clip(RoundedCornerShape(12.dp)).background(colors.screen),
            ) {
                itemsIndexed(lines) { index, line ->
                    val isSelected = index in range
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .background(if (isSelected) colors.groupedCard else colors.screen)
                            .clickable(role = Role.Button) {
                                val first = anchor
                                range = if (first == null) index..index else minOf(first, index)..maxOf(first, index)
                                anchor = if (first == null) index else null
                            }
                            .semantics { this.selected = isSelected }
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .padding(horizontal = 12.dp, vertical = 8.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text("${index + 1}", style = GoatTokens.MonoStyle, color = colors.foregroundMuted, textAlign = TextAlign.End, modifier = Modifier.width(32.dp))
                        Text(line.ifEmpty { " " }, style = GoatTokens.MonoStyle, color = colors.foreground, modifier = Modifier.weight(1f))
                    }
                }
            }
            Button(
                onClick = { onAttach(selected) },
                enabled = !tooLong && selected.any { it.isNotBlank() },
                shape = CircleShape,
                colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text(stringResource(R.string.b25_a4_attach_selected), fontWeight = FontWeight.SemiBold)
            }
        }
    }
}

/**
 * Multi-line bracketed paste bottom sheet matching RN `TerminalComposeSheet.tsx:18-98` and iOS
 * `TerminalComposeView` (`TerminalControls.swift:124-212`).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TerminalComposeSheet(
    onDismiss: () -> Unit,
    onSendPayload: suspend (String) -> CoreValueResult<TerminalSessionItem>,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val closeLabel = stringResource(R.string.b25_a4_compose_close)
    val inputLabel = stringResource(R.string.b25_a4_compose_input)
    val scope = rememberCoroutineScope()
    var text by remember { mutableStateOf("") }
    var sending by remember { mutableStateOf(false) }
    val form = rememberGoatFormSheet(isDirty = text.isNotBlank(), isBusy = sending, onClose = onDismiss)
    var errorMessage by remember { mutableStateOf<String?>(null) }
    val canSend = text.isNotEmpty() && !sending

    fun submit(sendEnter: Boolean) {
        if (!canSend) return
        val payload = encodeTerminalBracketedPaste(text, sendEnter = sendEnter)
        if (payload.isEmpty()) return
        sending = true
        errorMessage = null
        scope.launch {
            try {
                when (val result = onSendPayload(payload)) {
                    is CoreValueResult.Success -> onDismiss()
                    is CoreValueResult.Failure -> errorMessage = result.message
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                errorMessage = error.message ?: TerminalStrings.pasteFailed
            } finally {
                sending = false
            }
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = form.state,
        properties = form.properties,
        containerColor = colors.card,
        contentColor = colors.foreground,
        shape = RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp),
        modifier = modifier.clearFocusOnOutsideTouch(),
    ) {
        GoatFormSheetBack(form)
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .imePadding()
                .padding(horizontal = 16.dp)
                .padding(bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = stringResource(R.string.b25_a4_compose_command),
                    style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
                Box(
                    modifier = Modifier
                        .size(GoatTokens.MinTouchTarget)
                        .clip(CircleShape)
                        .clickable(enabled = !sending, role = Role.Button, onClick = form.close)
                        .semantics { contentDescription = closeLabel },
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.Rounded.Close, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(18.dp))
                }
            }
            Text(
                text = stringResource(R.string.b25_a4_compose_hint),
                fontSize = 12.sp,
                color = colors.foregroundMuted,
            )
            BasicTextField(
                value = text,
                onValueChange = { text = it; errorMessage = null },
                enabled = !sending,
                textStyle = MaterialTheme.typography.bodyLarge.copy(fontSize = 16.sp, color = colors.foreground),
                cursorBrush = SolidColor(colors.foreground),
                modifier = Modifier
                    .fillMaxWidth()
                    .height(168.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(colors.screen)
                    .border(GoatTokens.BorderWidth, colors.border, RoundedCornerShape(12.dp))
                    .padding(12.dp)
                    .semantics { contentDescription = inputLabel },
                decorationBox = { inner ->
                    Box(modifier = Modifier.fillMaxSize()) {
                        if (text.isEmpty()) {
                            Text(stringResource(R.string.b25_a4_compose_placeholder), fontSize = 16.sp, color = colors.foregroundMuted)
                        }
                        inner()
                    }
                },
            )
            errorMessage?.let { err ->
                Text(text = err, fontSize = 12.sp, color = colors.danger)
            }
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                OutlinedButton(
                    onClick = { submit(false) },
                    enabled = canSend,
                    shape = CircleShape,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.weight(1f).heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(stringResource(R.string.b25_a4_paste), color = if (canSend) colors.foreground else colors.foregroundTertiary)
                }
                Button(
                    onClick = { submit(true) },
                    enabled = canSend,
                    shape = CircleShape,
                    colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                    modifier = Modifier.weight(1f).heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    if (sending) {
                        CircularProgressIndicator(strokeWidth = 2.dp, color = colors.onPrimary, modifier = Modifier.padding(end = 6.dp).size(16.dp))
                    }
                    Text(stringResource(R.string.b25_a4_send_enter), fontWeight = FontWeight.SemiBold)
                }
            }
        }
    }
}
