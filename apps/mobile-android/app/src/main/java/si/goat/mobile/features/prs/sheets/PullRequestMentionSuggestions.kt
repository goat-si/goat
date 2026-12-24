package si.goat.mobile.features.prs.sheets

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.prs.data.PullRequestActor
import si.goat.mobile.features.prs.data.PullRequestDiffSide
import si.goat.mobile.features.prs.data.PullRequestReviewPosition
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Mention suggestions card rendered directly above a pull request text input.
 * Port of `apps/mobile/src/features/pull-requests/PullRequestMentionSuggestions.tsx:10-123`.
 */
@Composable
internal fun PullRequestMentionSuggestions(
    state: PullRequestMentionsUiState,
    onSelect: (PullRequestActor) -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    if (!state.active) return
    val colors = GoatTheme.colors
    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        Column(Modifier.fillMaxWidth()) {
            if (state.candidates.isNotEmpty()) {
                Column(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(max = 180.dp)
                        .verticalScroll(rememberScrollState())
                        .semantics { contentDescription = tr("Mention a user") },
                ) {
                    state.candidates.forEachIndexed { index, actor ->
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 44.dp)
                                .semantics(mergeDescendants = true) {
                                    contentDescription = tr("Insert @${actor.login}")
                                }
                                .clickable(role = Role.Button) { onSelect(actor) }
                                .padding(horizontal = 14.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            PullRequestSheetAvatar(login = actor.login, size = 24.dp)
                            Text(
                                text = actor.login,
                                style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium),
                                color = colors.foreground,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            val name = actor.name
                            if (!name.isNullOrBlank() && name != actor.login) {
                                Text(
                                    text = name,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.foregroundMuted,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.weight(1f),
                                )
                            }
                        }
                        if (index < state.candidates.lastIndex) {
                            HorizontalDivider(
                                thickness = GoatTokens.BorderWidth,
                                color = colors.divider,
                            )
                        }
                    }
                }
            } else {
                val message = when {
                    state.isLoading -> tr("Searching users...")
                    state.failed -> tr("Couldn't search users on the host")
                    state.incomplete -> tr("Results may be incomplete")
                    else -> tr("No matching users")
                }
                Text(
                    text = message,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundTertiary,
                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                )
            }
            if (state.candidates.isNotEmpty() && (state.failed || state.incomplete)) {
                Text(
                    text = if (state.failed) tr("Couldn't search users on the host") else tr("Results may be incomplete"),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundTertiary,
                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                )
            }
        }
    }
}

/**
 * Circular initial avatar for pull request sheets (RN `PullRequestPresentation.tsx:50-71`).
 * Keeps text size >= 12.sp to satisfy the 12.sp floor.
 */
@Composable
internal fun PullRequestSheetAvatar(
    login: String?,
    size: Dp = 24.dp,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val initial = login?.trim()?.firstOrNull()?.uppercase() ?: "?"
    Box(
        modifier = modifier
            .size(size)
            .clip(CircleShape)
            .background(colors.groupedCard),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = initial,
            style = MaterialTheme.typography.labelMedium,
            color = colors.foregroundMuted,
            maxLines = 1,
        )
    }
}

/**
 * Line label for an inline review position (`pullRequestDiffComments.ts:24-32`).
 */
fun reviewPositionLabel(position: PullRequestReviewPosition): String = when (position) {
    is PullRequestReviewPosition.Added -> "Line ${position.newLine}"
    is PullRequestReviewPosition.Deleted -> "Old line ${position.oldLine}"
    is PullRequestReviewPosition.Context ->
        if (position.side == PullRequestDiffSide.LEFT) "Old line ${position.oldLine}" else "Line ${position.newLine}"
}

private val LABEL_HEX_REGEX = Regex("^[0-9a-fA-F]{6}$")

/** Validates and normalizes a 6-digit hex label color (`pullRequestList.ts:608-611`). */
fun normalizePullRequestLabelHex(raw: String?): String? {
    val stripped = raw?.removePrefix("#") ?: return null
    return if (LABEL_HEX_REGEX.matches(stripped)) "#$stripped" else null
}

/** Parses a validated hex label color into Compose [Color], or null if invalid. */
fun parsePullRequestLabelColor(raw: String?): Color? {
    val hex = normalizePullRequestLabelHex(raw) ?: return null
    val rgb = hex.substring(1).toLongOrNull(16) ?: return null
    return Color(0xFF000000L or rgb)
}
