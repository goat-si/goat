package si.goat.mobile.features.devtools.terminal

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

/** EN/KO copy of the terminal screen's newer actions, in the style of [TerminalTuiStrings]. */
object TerminalStrings {
    private fun pick(en: String, ko: String): String = if (TerminalTuiStrings.isKorean()) ko else en

    val restart get() = pick("Restart terminal", "터미널 다시 시작")
    val restartSubtitle get() = pick("Stops the running program and starts a new shell", "실행 중인 프로그램을 끝내고 새 셸을 열어요")
    val restartTitle get() = pick("Restart this terminal?", "이 터미널을 다시 시작할까요?")
    val restartBody get() = pick(
        "This stops the running program and clears the terminal's history. A new shell opens in the same folder.",
        "실행 중인 프로그램이 끝나고 터미널 기록이 지워져요. 같은 폴더에서 새 셸이 열려요.",
    )
    val restarting get() = pick("Restarting…", "다시 시작하는 중…")
    val restartNeedsHost get() = pick("Restarting needs a connected computer.", "컴퓨터에 연결되어 있어야 다시 시작할 수 있어요.")
    val typeDirectly get() = pick("Type directly", "바로 입력")
    val typeDirectlySubtitle get() = pick("Off: edit a line first, then send it", "끄면 한 줄을 다듬은 뒤 보내요")
    val textSmaller get() = pick("Smaller text (A-)", "글자 작게 (A-)")
    val textLarger get() = pick("Larger text (A+)", "글자 크게 (A+)")
    val attachOutput get() = pick("Attach output to chat", "출력을 채팅에 첨부")
    val attach get() = pick("Attach output", "출력 첨부")
    val attachTitle get() = pick("Terminal output", "터미널 출력")
    val attachHint get() = pick("Tap the first and last line to select a range.", "첫 줄과 마지막 줄을 눌러 범위를 고르세요.")
    val attachSelected get() = pick("Attach selected output", "선택한 출력 첨부")
    val attachTooLong get() = pick("Select fewer lines to fit the limit.", "더 적은 줄을 선택해 주세요.")
    val attachUnavailable get() = pick("Open this terminal from a chat to attach its output.", "채팅에서 연 터미널만 출력을 첨부할 수 있어요.")
    val attachEmpty get() = pick("There is no output to attach.", "첨부할 출력이 없어요.")
    val linkFailed get() = pick("No app can open this link.", "이 링크를 열 수 있는 앱이 없어요.")
    fun fit(cols: Int, rows: Int) = pick("Tap to fit ($cols×$rows)", "눌러서 맞추기 ($cols×$rows)")
    val reconnectStalled get() = pick(
        "The computer did not answer for this terminal. Try again, or restart the terminal from the menu.",
        "컴퓨터가 이 터미널에 응답하지 않아요. 다시 시도하거나 메뉴에서 터미널을 다시 시작해 주세요.",
    )
    fun reconnected(title: String) = pick("Reconnected $title.", "$title 터미널에 다시 연결했어요.")
    fun endedShowingOther(title: String) = pick("$title ended. Showing another open terminal.", "$title 터미널이 끝나서 열려 있는 다른 터미널을 보여드려요.")
    fun exitedWithCode(code: Int) = pick("The shell ended with exit code $code.", "셸이 종료 코드 $code(으)로 끝났어요.")
    val exited get() = pick("The shell ended.", "셸이 끝났어요.")
    val dropped get() = pick("Connection lost. Reconnecting does not stop the running program.", "연결이 끊겼어요. 다시 연결해도 실행 중인 프로그램은 멈추지 않아요.")
    fun textSize(pt: Double) = pick("Text size $pt pt", "글자 크기 ${pt}pt")
}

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
                text = TerminalStrings.attachTitle,
                style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
            Text(
                text = if (tooLong) TerminalStrings.attachTooLong else TerminalStrings.attachHint,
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
                Text(TerminalStrings.attachSelected, fontWeight = FontWeight.SemiBold)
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
    val scope = rememberCoroutineScope()
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var text by remember { mutableStateOf("") }
    var sending by remember { mutableStateOf(false) }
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
                errorMessage = error.message ?: "Could not send paste."
            } finally {
                sending = false
            }
        }
    }

    ModalBottomSheet(
        onDismissRequest = { if (!sending) onDismiss() },
        sheetState = sheetState,
        containerColor = colors.card,
        contentColor = colors.foreground,
        shape = RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp),
        modifier = modifier,
    ) {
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
                    text = "Compose command",
                    style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
                Box(
                    modifier = Modifier
                        .size(GoatTokens.MinTouchTarget)
                        .clip(CircleShape)
                        .clickable(enabled = !sending, role = Role.Button, onClick = onDismiss)
                        .semantics { contentDescription = "Close Compose command" },
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.Rounded.Close, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(18.dp))
                }
            }
            Text(
                text = "Type or dictate multi-line input, then send as a single paste.",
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
                    .semantics { contentDescription = "Terminal input" },
                decorationBox = { inner ->
                    Box(modifier = Modifier.fillMaxSize()) {
                        if (text.isEmpty()) {
                            Text("Write a command or message…", fontSize = 16.sp, color = colors.foregroundMuted)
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
                    Text("Paste", color = if (canSend) colors.foreground else colors.foregroundTertiary)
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
                    Text("Send & Enter", fontWeight = FontWeight.SemiBold)
                }
            }
        }
    }
}
