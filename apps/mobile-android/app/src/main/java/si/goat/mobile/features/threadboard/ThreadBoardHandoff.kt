package si.goat.mobile.features.threadboard

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowLeft
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.charset.CodingErrorAction
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.features.wave11f.Wave11FText
import si.goat.mobile.features.wave11f.resolve
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

// region Remote thread identity & board load/error copy (packages/goat2-client/src/threadIdentity.ts:11-31, MobileBoardHost.tsx:48-51)

const val REMOTE_MACHINE_ID_PREFIX = "goat2-remote:"
const val BOARD_ERROR_REMOTE_OUTDATED = "remote_outdated"
const val BOARD_ERROR_NOT_AVAILABLE = "not_available"
const val BOARD_UNAVAILABLE_MESSAGE = "Board is unavailable."
const val BOARD_CONFLICTING_MACHINE_CODE = "conflicting_machine"

data class RemoteMachineThreadId(val nodeId: String, val threadId: String)

/** Matches JS encodeURIComponent unescaped set: A-Z a-z 0-9 - _ . ! ~ * ' ( ) */
private fun encodeUriComponent(value: String): String {
    val bytes = value.toByteArray(Charsets.UTF_8)
    val hex = "0123456789ABCDEF"
    val out = StringBuilder(bytes.size)
    for (byte in bytes) {
        val code = byte.toInt() and 0xFF
        val unescaped = (code in 'A'.code..'Z'.code) ||
            (code in 'a'.code..'z'.code) ||
            (code in '0'.code..'9'.code) ||
            code == '-'.code || code == '_'.code || code == '.'.code ||
            code == '!'.code || code == '~'.code || code == '*'.code ||
            code == '\''.code || code == '('.code || code == ')'.code
        if (unescaped) {
            out.append(code.toChar())
        } else {
            out.append('%').append(hex[code ushr 4]).append(hex[code and 0x0F])
        }
    }
    return out.toString()
}

private fun decodeUriComponent(encoded: String): String? {
    val bytes = ByteArrayOutputStream()
    var i = 0
    while (i < encoded.length) {
        if (encoded[i] == '%') {
            if (i + 2 >= encoded.length) return null
            val parsed = encoded.substring(i + 1, i + 3).toIntOrNull(16) ?: return null
            bytes.write(parsed)
            i += 3
        } else {
            val codePoint = encoded.codePointAt(i)
            bytes.write(String(Character.toChars(codePoint)).toByteArray(Charsets.UTF_8))
            i += Character.charCount(codePoint)
        }
    }
    return try {
        Charsets.UTF_8.newDecoder()
            .onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT)
            .decode(ByteBuffer.wrap(bytes.toByteArray()))
            .toString()
    } catch (_: java.nio.charset.CharacterCodingException) {
        null
    }
}

/** Matches packages/goat2-client/src/threadIdentity.ts:14-16. */
fun encodeRemoteMachineThreadId(nodeId: String, threadId: String): String =
    REMOTE_MACHINE_ID_PREFIX + encodeUriComponent(nodeId) + ":" + threadId

/** Matches packages/goat2-client/src/threadIdentity.ts:19-31. */
fun decodeRemoteMachineThreadId(id: String): RemoteMachineThreadId? {
    if (!id.startsWith(REMOTE_MACHINE_ID_PREFIX)) return null
    val rest = id.removePrefix(REMOTE_MACHINE_ID_PREFIX)
    val sep = rest.indexOf(':')
    if (sep <= 0 || sep == rest.lastIndex) return null
    val nodeId = decodeUriComponent(rest.substring(0, sep)) ?: return null
    val threadId = rest.substring(sep + 1)
    return if (nodeId.isNotEmpty() && threadId.isNotEmpty()) RemoteMachineThreadId(nodeId, threadId) else null
}

/** Board sheet load lifecycle (RN useMobileBoard.ts:18, MobileBoardHost.tsx:48-54,99-113). */
sealed interface ThreadBoardLoadState {
    data object Loading : ThreadBoardLoadState
    data object Ready : ThreadBoardLoadState
    data class Error(
        val message: String = "",
        val code: String? = null,
        val boardKnown: Boolean = false,
    ) : ThreadBoardLoadState
}

/** RN MobileBoardHost.tsx:48-51: remote machine error copy for remote_outdated and not_available. */
fun boardRemoteFailureMessage(nodeId: String?, code: String?): Wave11FText? {
    if (nodeId.isNullOrEmpty()) return null
    return when (code) {
        BOARD_ERROR_REMOTE_OUTDATED -> Wave11FText.Res(R.string.w11f_board_remote_outdated, nodeId)
        BOARD_ERROR_NOT_AVAILABLE -> Wave11FText.Res(R.string.w11f_board_remote_unavailable, nodeId)
        else -> null
    }
}

// endregion

// region Bot work board handoff (RN MobileBoardHandoff.tsx:11-160, useMobileBoard.ts:34,356-383)

data class BoardPeekSummary(
    val readOnly: Boolean = false,
    val tombstoned: Boolean = false,
) {
    /** boardPresentation.ts:7-8. */
    val isReadOnly: Boolean get() = readOnly || tombstoned
}

sealed interface BoardPeekState {
    data object Off : BoardPeekState
    data object Loading : BoardPeekState
    data class Error(val message: String) : BoardPeekState
    data class Ready(
        val summary: BoardPeekSummary?,
        val plan: BoardPlanView?,
        val members: List<BoardMembership>,
    ) : BoardPeekState
}

interface BoardHandoffClient {
    suspend fun readPeek(environmentId: String, boardThreadId: String): BoardPeekState
    suspend fun joinThread(environmentId: String, boardThreadId: String, threadId: String): BoardWriteResult
}

data class ThreadBoardHandoffUiState(
    val environmentId: String,
    val boardThreadId: String,
    val boardTitle: String,
    val threadId: String,
    val canOperate: Boolean = true,
    val peek: BoardPeekState = BoardPeekState.Loading,
    val threadTitles: Map<String, String> = emptyMap(),
    val joining: Boolean = false,
    val joinError: Wave11FText? = null,
    val showsJoinConfirmation: Boolean = false,
) {
    /** MobileBoardHandoff.tsx:21. */
    val boardNodeId: String?
        get() = decodeRemoteMachineThreadId(boardThreadId)?.nodeId

    /** MobileBoardHandoff.tsx:22. */
    fun memberKey(id: String): String =
        boardNodeId?.let { encodeRemoteMachineThreadId(it, id) } ?: id

    val isOff: Boolean
        get() = peek is BoardPeekState.Off

    val showsHandoffDetails: Boolean
        get() = peek !is BoardPeekState.Off

    val showsPeekRetry: Boolean
        get() = peek is BoardPeekState.Error

    val readyPeek: BoardPeekState.Ready?
        get() = peek as? BoardPeekState.Ready

    /** MobileBoardHandoff.tsx:46. */
    val readOnly: Boolean
        get() = readyPeek?.summary?.isReadOnly == true

    /** MobileBoardHandoff.tsx:97-98. */
    val activeMembers: List<BoardMembership>
        get() = readyPeek?.members?.filter { it.active } ?: emptyList()

    /** MobileBoardHandoff.tsx:101-108. */
    fun memberDisplayName(member: BoardMembership): String =
        boardMemberDisplay(member.memberId, threadTitles[memberKey(member.threadKey)])

    /** MobileBoardHandoff.tsx:124 & useMobileBoard.ts:373-376. */
    val isSameMachine: Boolean
        get() {
            val remote = decodeRemoteMachineThreadId(threadId)
            if (remote == null && threadId.startsWith(REMOTE_MACHINE_ID_PREFIX)) return false
            return remote?.nodeId == boardNodeId
        }

    /** MobileBoardHandoff.tsx:125. */
    val isThreadMember: Boolean
        get() = activeMembers.any { memberKey(it.threadKey) == threadId }

    val showsReadOnlyNotice: Boolean
        get() = readyPeek != null && readOnly

    /** MobileBoardHandoff.tsx:120-139. */
    val showsJoinButton: Boolean
        get() = readyPeek?.summary != null && !readOnly && canOperate &&
            isSameMachine && !isThreadMember

    val joinButtonEnabled: Boolean
        get() = showsJoinButton && !joining

    /** MobileBoardHandoff.tsx:61. */
    val joinConfirmationTitle: Wave11FText
        get() = Wave11FText.Res(R.string.w11f_board_join_confirm_title, boardTitle)

    /** MobileBoardHandoff.tsx:140. */
    val showsJoinError: Boolean
        get() = joinError != null && !readOnly && canOperate

    val joinRetryEnabled: Boolean
        get() = showsJoinError && !joining

    /** MobileBoardHandoff.tsx:89-91. */
    val outcomesHeading: Wave11FText
        get() = Wave11FText.Res(R.string.w11f_board_outcomes)

    val outcomesCount: Int?
        get() = readyPeek?.plan?.outcomes?.size
}

class ThreadBoardHandoffViewModel(
    private val client: BoardHandoffClient,
    environmentId: String,
    boardThreadId: String,
    boardTitle: String,
    threadId: String,
    canOperate: Boolean = true,
    initialPeek: BoardPeekState = BoardPeekState.Loading,
    threadTitles: Map<String, String> = emptyMap(),
) : ViewModel() {
    private val _uiState = MutableStateFlow(
        ThreadBoardHandoffUiState(
            environmentId = environmentId,
            boardThreadId = boardThreadId,
            boardTitle = boardTitle,
            threadId = threadId,
            canOperate = canOperate,
            peek = initialPeek,
            threadTitles = threadTitles,
        ),
    )
    val uiState: StateFlow<ThreadBoardHandoffUiState> = _uiState.asStateFlow()

    // Synchronous re-entrancy guard matching RN joiningRef (MobileBoardHandoff.tsx:33).
    private var joiningInFlight = false
    private var peekGeneration = 0
    private var loadStarted = false

    fun load() = retryPeek()

    fun loadIfNeeded() {
        if (!loadStarted && _uiState.value.peek is BoardPeekState.Loading) {
            retryPeek()
        }
    }

    fun retryPeek() {
        loadStarted = true
        val snapshot = _uiState.value
        val generation = ++peekGeneration
        _uiState.update { it.copy(peek = BoardPeekState.Loading) }
        viewModelScope.launch {
            val result = try {
                client.readPeek(snapshot.environmentId, snapshot.boardThreadId)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                BoardPeekState.Error(error.message?.takeIf { it.isNotEmpty() } ?: BOARD_UNAVAILABLE_MESSAGE)
            }
            if (generation != peekGeneration) return@launch
            _uiState.update { current ->
                val becameReadOnly = result is BoardPeekState.Ready && result.summary?.isReadOnly == true
                current.copy(
                    peek = result,
                    showsJoinConfirmation = if (becameReadOnly) false else current.showsJoinConfirmation,
                )
            }
        }
    }

    fun applyPeek(peek: BoardPeekState, threadTitles: Map<String, String>? = null) {
        loadStarted = true
        peekGeneration++
        _uiState.update { current ->
            val becameReadOnly = peek is BoardPeekState.Ready && peek.summary?.isReadOnly == true
            current.copy(
                peek = peek,
                threadTitles = threadTitles ?: current.threadTitles,
                showsJoinConfirmation = if (becameReadOnly) false else current.showsJoinConfirmation,
            )
        }
    }

    fun updateCanOperate(canOperate: Boolean) {
        _uiState.update { current ->
            current.copy(
                canOperate = canOperate,
                showsJoinConfirmation = if (!canOperate) false else current.showsJoinConfirmation,
            )
        }
    }

    /** MobileBoardHandoff.tsx:58-69: asks before joining. */
    fun requestJoin() {
        val snapshot = _uiState.value
        if (joiningInFlight || snapshot.readOnly || !snapshot.canOperate || !snapshot.showsJoinButton) return
        _uiState.update { it.copy(showsJoinConfirmation = true) }
    }

    fun dismissJoinConfirmation() {
        _uiState.update { it.copy(showsJoinConfirmation = false) }
    }

    /** MobileBoardHandoff.tsx:65: confirmed join from the dialog. */
    fun confirmJoin() = runJoin()

    /** MobileBoardHandoff.tsx:145-152: inline retry reads current readOnly / canOperate, never a stale alert. */
    fun retryJoin() = runJoin()

    private fun runJoin() {
        val snapshot = _uiState.value
        if (joiningInFlight || snapshot.readOnly || !snapshot.canOperate) return
        if (!snapshot.isSameMachine) {
            _uiState.update { it.copy(showsJoinConfirmation = false, joinError = Wave11FText.Res(R.string.w11f_board_conflicting_machine)) }
            return
        }
        joiningInFlight = true
        _uiState.update { it.copy(showsJoinConfirmation = false, joining = true, joinError = null) }
        viewModelScope.launch {
            val result = try {
                client.joinThread(snapshot.environmentId, snapshot.boardThreadId, snapshot.threadId)
            } catch (cancelled: CancellationException) {
                joiningInFlight = false
                _uiState.update { it.copy(joining = false) }
                throw cancelled
            } catch (error: Exception) {
                BoardWriteResult.Refused("unavailable", error.message?.takeIf { it.isNotEmpty() })
            }
            joiningInFlight = false
            when (result) {
                is BoardWriteResult.Ok -> {
                    _uiState.update { it.copy(joining = false, joinError = null) }
                    // Re-read members so the new membership shows and Join board goes away (useMobileBoard.ts:379).
                    retryPeek()
                }
                is BoardWriteResult.Refused -> {
                    _uiState.update {
                        it.copy(
                            joining = false,
                            joinError = result.message?.takeIf { m -> m.isNotEmpty() }?.let { Wave11FText.Raw(it) }
                                ?: Wave11FText.Res(R.string.w11f_board_unavailable),
                        )
                    }
                }
            }
        }
    }
}

/**
 * Native bot-work handoff details view (RN MobileBoardHandoff.tsx:11-160):
 * Back, Handoff details, Goal, Outcomes, active Members, Open thread, and Join board with confirmation.
 */
@Composable
fun ThreadBoardHandoff(
    viewModel: ThreadBoardHandoffViewModel,
    onBack: () -> Unit,
    onOpenThread: (environmentId: String, threadId: String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    LaunchedEffect(viewModel) { viewModel.loadIfNeeded() }

    if (state.isOff) {
        Box(modifier = modifier.fillMaxWidth().padding(GoatTokens.HeaderEdgePadding)) {
            HandoffBackButton(onBack)
        }
        return
    }

    if (state.showsJoinConfirmation) {
        AlertDialog(
            onDismissRequest = viewModel::dismissJoinConfirmation,
            containerColor = colors.card,
            titleContentColor = colors.foreground,
            textContentColor = colors.foregroundMuted,
            title = { BoardText(state.joinConfirmationTitle.resolve(), BoardType.SectionTitle) },
            dismissButton = {
                BoardTextButton(stringResource(R.string.w11f_board_cancel), muted = true, onClick = viewModel::dismissJoinConfirmation)
            },
            confirmButton = {
                BoardTextButton(stringResource(R.string.w11f_board_join), onClick = viewModel::confirmJoin)
            },
        )
    }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(GoatTokens.HeaderEdgePadding),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        HandoffBackButton(onBack)
        BoardText(stringResource(R.string.w11f_board_handoff_details), BoardType.HeaderTitle)

        if (state.showsPeekRetry) {
            BoardTextButton(stringResource(R.string.w11f_board_try_again), onClick = viewModel::retryPeek)
        }

        val ready = state.readyPeek
        if (ready != null) {
            BoardCard(radius = GoatTokens.PairingCardRadius) {
                BoardCardSection {
                    BoardSectionLabel(stringResource(R.string.w11f_board_goal))
                    ready.plan?.goal?.title?.takeIf { it.isNotEmpty() }?.let {
                        BoardText(it, BoardType.SectionTitle)
                    }
                    ready.plan?.goal?.line?.takeIf { it.isNotEmpty() }?.let {
                        BoardText(it, BoardType.Caption, muted = true)
                    }
                }
                BoardHairline()
                BoardCardSection(spacing = 6.dp) {
                    val base = state.outcomesHeading.resolve()
                    BoardSectionLabel(state.outcomesCount?.let { "$base $it" } ?: base)
                    ready.plan?.outcomes?.forEach { outcome ->
                        BoardText(outcome.text, BoardType.Body)
                    }
                }
                if (state.activeMembers.isNotEmpty()) {
                    BoardHairline()
                    BoardCardSection(spacing = 6.dp) {
                        state.activeMembers.forEach { member ->
                            BoardText(state.memberDisplayName(member), BoardType.Body)
                        }
                    }
                }
            }

            BoardTextButton(
                label = stringResource(R.string.w11f_board_open_thread),
                onClick = { onOpenThread(state.environmentId, state.threadId) },
            )

            if (state.showsReadOnlyNotice) {
                BoardText(BOARD_READ_ONLY_MESSAGE.resolve(), BoardType.Caption, muted = true)
            } else if (state.showsJoinButton) {
                HandoffJoinButton(
                    joining = state.joining,
                    enabled = state.joinButtonEnabled,
                    onClick = viewModel::requestJoin,
                )
            }

            if (state.showsJoinError) {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    BoardText(
                        text = state.joinError?.resolve().orEmpty(),
                        type = BoardType.Caption,
                        color = colors.danger,
                        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    )
                    BoardTextButton(
                        label = stringResource(R.string.w11f_board_try_again),
                        enabled = state.joinRetryEnabled,
                        onClick = viewModel::retryJoin,
                    )
                }
            }
        }
    }
}

@Composable
private fun HandoffBackButton(onBack: () -> Unit) {
    val colors = GoatTheme.colors
    val backLabel = stringResource(R.string.w11f_board_back)
    Row(
        modifier = Modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .widthIn(min = GoatTokens.MinTouchTarget)
            .clickable(role = Role.Button, onClick = onBack)
            .semantics { contentDescription = backLabel }
            .padding(end = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Icon(
            imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowLeft,
            contentDescription = null,
            tint = colors.foregroundMuted,
            modifier = Modifier.size(18.dp),
        )
        BoardText(backLabel, BoardType.Body)
    }
}

@Composable
private fun HandoffJoinButton(
    joining: Boolean,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val joinLabel = stringResource(R.string.w11f_board_join)
    Surface(
        shape = RoundedCornerShape(12.dp),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .widthIn(min = GoatTokens.MinTouchTarget)
            .alpha(if (joining) 0.5f else 1f)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics { contentDescription = joinLabel },
    ) {
        Box(
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
            contentAlignment = Alignment.Center,
        ) {
            BoardText(joinLabel, BoardType.CaptionStrong)
        }
    }
}

// endregion
