package si.goat.mobile.features.bots.chat

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.AutoStories
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Code
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.Repeat
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.WorkOutline
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Resolved empty-chat state matching RN `apps/mobile/src/features/goat-bot/GoatBotEmptyChat.tsx:51-96`.
 */
sealed interface GoatBotEmptyState {
    data class Message(val text: String) : GoatBotEmptyState
    data object Loading : GoatBotEmptyState
    data class Error(val headline: String, val detail: String?) : GoatBotEmptyState
    data class Ready(
        val botName: String,
        val isMember: Boolean,
        val greeting: String,
        val starters: List<GoatBotStarter>,
    ) : GoatBotEmptyState
}

/** Resolves RN `GoatBotEmptyChat.tsx:51-96` precedence strictly. */
object GoatBotEmptyStateResolver {
    fun resolve(state: GoatBotFullUiState, fallbackBotName: String): GoatBotEmptyState {
        val snapshot = state.snapshot
        val name = snapshot?.botName?.takeIf { it.isNotBlank() } ?: fallbackBotName
        val refusedBy = snapshot?.refusedBy?.takeIf { it.isNotBlank() }
        if (refusedBy != null) {
            return GoatBotEmptyState.Message(GoatBotEmptyCopy.refused(refusedBy))
        }
        val availability = snapshot?.availability
        if (availability == GoatBotAvailability.CONNECTING) {
            return GoatBotEmptyState.Message(GoatBotEmptyCopy.CONNECTING)
        }
        if (availability == GoatBotAvailability.OFFLINE || availability == GoatBotAvailability.HOME_OFFLINE) {
            return GoatBotEmptyState.Message(GoatBotEmptyCopy.offline(name))
        }
        if (state.loadState is GoatBotLoadState.Idle || state.loadState is GoatBotLoadState.Loading) {
            return GoatBotEmptyState.Loading
        }
        if (state.loadState is GoatBotLoadState.Failed) {
            return GoatBotEmptyState.Error(
                headline = GoatBotEmptyCopy.historyFailure(name),
                detail = state.loadState.message.takeIf { it.isNotBlank() },
            )
        }
        if (availability == GoatBotAvailability.ERROR) {
            return GoatBotEmptyState.Error(
                headline = GoatBotEmptyCopy.historyFailure(name),
                detail = null,
            )
        }
        if (snapshot?.showsTaskSteps == true) {
            return GoatBotEmptyState.Message(GoatBotEmptyCopy.TASK_VIEW)
        }
        if (availability != GoatBotAvailability.READY) {
            return GoatBotEmptyState.Message(GoatBotEmptyCopy.NOT_READY)
        }
        val isMember = snapshot.isMember
        return GoatBotEmptyState.Ready(
            botName = name,
            isMember = isMember,
            greeting = GoatBotEmptyCopy.ready(name),
            starters = GoatBotEmptyCopy.startersFor(isMember),
        )
    }
}

/**
 * Empty chat surface matching RN `apps/mobile/src/features/goat-bot/GoatBotEmptyChat.tsx:35-122`:
 * 56dp hero face on ready empty chat, role-aware monochrome starter chips (`mainStarters` vs
 * `memberStarters`), non-overwrite starter selection, and exact refused/connecting/offline/taskView copy.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun GoatBotEmptyChat(
    state: GoatBotFullUiState,
    botName: String,
    onSelectStarter: (String) -> Boolean,
    onRetry: () -> Unit,
    loadAvatarImage: (suspend (String) -> ByteArray?)? = null,
) {
    val colors = GoatTheme.colors
    val resolved = GoatBotEmptyStateResolver.resolve(state, botName)
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 24.dp, vertical = 32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
    ) {
        when (resolved) {
            GoatBotEmptyState.Loading -> {
                CircularProgressIndicator(
                    modifier = Modifier
                        .size(24.dp)
                        .semantics { contentDescription = GoatBotEmptyCopy.LOADING_ACCESSIBLE },
                    color = colors.foreground,
                    strokeWidth = 2.dp,
                )
                Text(
                    text = GoatBotEmptyCopy.LOADING,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                    textAlign = TextAlign.Center,
                )
            }
            is GoatBotEmptyState.Error -> {
                Text(
                    text = resolved.headline,
                    style = MaterialTheme.typography.bodyLarge,
                    color = colors.foregroundMuted,
                    textAlign = TextAlign.Center,
                )
                if (!resolved.detail.isNullOrBlank()) {
                    Text(
                        text = resolved.detail,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        textAlign = TextAlign.Center,
                    )
                }
                TextButton(
                    onClick = onRetry,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    colors = ButtonDefaults.textButtonColors(contentColor = colors.foreground),
                ) {
                    Text(stringResource(R.string.bot_roster_retry), style = MaterialTheme.typography.labelLarge)
                }
            }
            is GoatBotEmptyState.Message -> {
                Text(
                    text = resolved.text,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.widthIn(max = 300.dp),
                )
            }
            is GoatBotEmptyState.Ready -> {
                val snap = state.snapshot
                GoatBotFaceMark(
                    size = 56.dp,
                    botName = resolved.botName,
                    isMember = resolved.isMember,
                    botId = snap?.botId,
                    avatar = snap?.avatar.orEmpty(),
                    avatarColor = snap?.avatarColor,
                    avatarImageUrl = snap?.avatarImageUrl,
                    avatarCrop = snap?.avatarCrop,
                    loadAvatarImage = loadAvatarImage,
                )
                Text(
                    text = resolved.greeting,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.widthIn(max = 300.dp),
                )
                FlowRow(
                    modifier = Modifier
                        .fillMaxWidth()
                        .semantics { contentDescription = GoatBotEmptyCopy.STARTERS_LABEL },
                    horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    resolved.starters.forEach { starter ->
                        GoatBotStarterChip(
                            starter = starter,
                            onClick = { onSelectStarter(starter.draft) },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun GoatBotStarterChip(
    starter: GoatBotStarter,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val icon = when (starter.id) {
        "research" -> Icons.Outlined.AutoStories
        "status" -> Icons.Outlined.WorkOutline
        "routine" -> Icons.Outlined.Repeat
        "coding", "member-coding" -> Icons.Outlined.Code
        else -> Icons.Outlined.Edit
    }
    Box(
        modifier = Modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clip(RoundedCornerShape(50))
            .background(colors.groupedCard, RoundedCornerShape(50))
            .border(GoatTokens.BorderWidth, colors.border, RoundedCornerShape(50))
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { contentDescription = starter.label }
            .padding(horizontal = 14.dp, vertical = 10.dp),
        contentAlignment = Alignment.Center,
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = colors.foreground,
                modifier = Modifier.size(16.dp),
            )
            Text(
                text = starter.label,
                style = MaterialTheme.typography.labelLarge,
                color = colors.foreground,
            )
        }
    }
}

@Composable
internal fun GoatBotNotice(message: String, danger: Boolean, onDismiss: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = message,
            style = MaterialTheme.typography.bodySmall,
            color = if (danger) colors.danger else colors.foreground,
            modifier = Modifier.weight(1f),
        )
        IconButton(
            onClick = onDismiss,
            modifier = Modifier.size(GoatTokens.MinTouchTarget),
        ) {
            Icon(
                imageVector = Icons.Outlined.Close,
                contentDescription = stringResource(R.string.action_dismiss),
                tint = colors.foreground,
            )
        }
    }
}

/** Inline Find in chat bar matching RN `ConversationFindBar.tsx:146-195`. */
@Composable
internal fun GoatBotFindBar(
    query: String,
    matchCount: Int,
    selectedIndex: Int,
    onQueryChange: (String) -> Unit,
    onStep: (Int) -> Unit,
    onClose: () -> Unit,
) {
    val colors = GoatTheme.colors
    val hasQuery = query.trim().isNotEmpty()
    val counter = when {
        !hasQuery -> ""
        matchCount == 0 -> "0/0"
        else -> "${selectedIndex + 1}/$matchCount"
    }
    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 4.dp)
            .border(GoatTokens.BorderWidth, colors.border, RoundedCornerShape(GoatTokens.CardRadius)),
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(start = 12.dp, end = 4.dp, top = 2.dp, bottom = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.Search,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(18.dp),
            )
            Box(
                modifier = Modifier.weight(1f).heightIn(min = 40.dp),
                contentAlignment = Alignment.CenterStart,
            ) {
                if (query.isEmpty()) {
                    Text(
                        text = stringResource(R.string.w11f_find_in_chat),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
                BasicTextField(
                    value = query,
                    onValueChange = onQueryChange,
                    singleLine = true,
                    textStyle = MaterialTheme.typography.bodyMedium.copy(color = colors.foreground),
                    cursorBrush = SolidColor(colors.foreground),
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                    keyboardActions = KeyboardActions(onSearch = { onStep(-1) }),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            if (counter.isNotEmpty()) {
                Text(
                    text = counter,
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                )
            }
            IconButton(
                onClick = { onStep(-1) },
                enabled = matchCount > 0,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Rounded.KeyboardArrowUp,
                    contentDescription = stringResource(R.string.w11f_find_previous_match),
                    tint = if (matchCount > 0) colors.foreground else colors.foregroundMuted,
                )
            }
            IconButton(
                onClick = { onStep(1) },
                enabled = matchCount > 0,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Rounded.KeyboardArrowDown,
                    contentDescription = stringResource(R.string.w11f_find_next_match),
                    tint = if (matchCount > 0) colors.foreground else colors.foregroundMuted,
                )
            }
            IconButton(
                onClick = onClose,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Close,
                    contentDescription = stringResource(R.string.w11f_find_close),
                    tint = colors.foreground,
                )
            }
        }
    }
}
