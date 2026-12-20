package si.goat.mobile.features.devtools.diff

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.components.GoatSheetGrabber
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.icon
import si.goat.mobile.designsystem.theme.sheet
import si.goat.mobile.features.devtools.DiffLineItem
import si.goat.mobile.features.devtools.DiffLineKind

/** Selected diff line context for [ReviewAddCommentModalSheet]. */
data class DiffLineCommentTarget(
    val filePath: String,
    val line: DiffLineItem,
) {
    val unifiedLineNumber: Int? get() = line.newLine ?: line.oldLine
    val selectionLabel: String
        get() = unifiedLineNumber?.let { "LINE $it" } ?: "FILE COMMENT"
}

/**
 * RN `ReviewCommentComposerSheet` (`ThreadReviewComment--default.png`) 1:1 sheet body, usable
 * inside [ReviewAddCommentModalSheet] or hosted directly by the `ThreadReviewComment` route.
 */
@Composable
fun ReviewAddCommentSheetBody(
    target: DiffLineCommentTarget?,
    commentText: String,
    onCommentTextChange: (String) -> Unit,
    onDismiss: () -> Unit,
    onSubmit: () -> Unit,
    modifier: Modifier = Modifier,
    showGrabber: Boolean = false,
    filePathFallback: String? = null,
    scopeTitleFallback: String? = null,
    allowGeneralComment: Boolean = false,
) {
    val colors = GoatTheme.colors
    val closeLabel = stringResource(R.string.fleet_close)
    val addCommentLabel = stringResource(R.string.review_inline_add_comment)
    val commentLabel = stringResource(R.string.review_inline_comment)
    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.sheet)
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 20.dp)
            .padding(bottom = 28.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        if (showGrabber) GoatSheetGrabber()
        Row(
            modifier = Modifier.fillMaxWidth().heightIn(min = GoatLayout.MinTouchTarget),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                modifier = Modifier
                    .size(GoatLayout.MinTouchTarget)
                    .clip(CircleShape)
                    .clickable(role = Role.Button, onClick = onDismiss)
                    .semantics { contentDescription = closeLabel },
                contentAlignment = Alignment.Center,
            ) {
                Box(
                    modifier = Modifier.size(40.dp).clip(CircleShape).background(colors.groupedCard),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.Rounded.Close, contentDescription = null, tint = colors.icon, modifier = Modifier.size(18.dp))
                }
            }
            Text(
                text = addCommentLabel,
                style = GoatType.HeaderTitle,
                color = colors.foreground,
                textAlign = TextAlign.Center,
                modifier = Modifier.weight(1f).semantics { heading() },
            )
            Spacer(modifier = Modifier.size(GoatLayout.MinTouchTarget))
        }

        if (target == null && !allowGeneralComment) {
            Surface(
                shape = RoundedCornerShape(22.dp),
                color = colors.card,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 20.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = stringResource(R.string.review_inline_no_selection),
                        style = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                    )
                    Text(
                        text = stringResource(R.string.review_inline_select_line_first),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
            }
        } else {
            Column(modifier = Modifier.padding(horizontal = 4.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(
                    text = target?.selectionLabel
                        ?: if (!filePathFallback.isNullOrBlank()) "FILE COMMENT" else "REVIEW COMMENT",
                    style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Bold),
                    color = colors.foregroundMuted,
                )
                Text(
                    text = target?.filePath
                        ?: filePathFallback?.takeIf { it.isNotBlank() }
                        ?: scopeTitleFallback?.takeIf { it.isNotBlank() }
                        ?: "Review",
                    style = GoatTokens.MonoStyle,
                    color = colors.foregroundMuted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (target != null) {
                val (lineBg, lineFg, prefix) = when (target.line.kind) {
                    DiffLineKind.ADDITION -> Triple(colors.diffAddSurface, colors.diffAddForeground, "+")
                    DiffLineKind.DELETION -> Triple(colors.diffRemoveSurface, colors.diffRemoveForeground, "-")
                    else -> Triple(colors.card, colors.foreground, " ")
                }
                Surface(
                    shape = RoundedCornerShape(22.dp),
                    color = lineBg,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = target.unifiedLineNumber?.toString().orEmpty(),
                            style = GoatTokens.MonoStyle,
                            color = colors.foregroundMuted,
                            textAlign = TextAlign.End,
                            modifier = Modifier.width(34.dp),
                        )
                        Text(
                            text = "$prefix${target.line.content}",
                            style = GoatTokens.MonoStyle,
                            color = lineFg,
                            maxLines = 3,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
            }
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = commentLabel,
                    style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                )
                OutlinedTextField(
                    value = commentText,
                    onValueChange = onCommentTextChange,
                    placeholder = {
                        Text("Leave a comment...", style = MaterialTheme.typography.bodyLarge, color = colors.foregroundTertiary)
                    },
                    textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground),
                    shape = RoundedCornerShape(20.dp),
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = colors.focus,
                        unfocusedBorderColor = colors.border,
                        focusedContainerColor = colors.card,
                        unfocusedContainerColor = colors.card,
                        focusedTextColor = colors.foreground,
                        unfocusedTextColor = colors.foreground,
                    ),
                    modifier = Modifier.fillMaxWidth().heightIn(min = 128.dp),
                )
            }
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                Button(
                    onClick = onSubmit,
                    enabled = commentText.trim().isNotEmpty(),
                    shape = CircleShape,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.primary,
                        contentColor = colors.onPrimary,
                        disabledContainerColor = colors.secondarySurface,
                        disabledContentColor = colors.foregroundMuted,
                    ),
                    modifier = Modifier
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics { contentDescription = commentLabel },
                ) {
                    Text(commentLabel, style = MaterialTheme.typography.labelLarge)
                }
            }
        }
    }
}

/** Modal bottom sheet wrapper around [ReviewAddCommentSheetBody] for inline presentation from [DiffViewerScreen]. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ReviewAddCommentModalSheet(
    target: DiffLineCommentTarget?,
    commentText: String,
    onCommentTextChange: (String) -> Unit,
    onDismiss: () -> Unit,
    onSubmit: () -> Unit,
    filePathFallback: String? = null,
    scopeTitleFallback: String? = null,
    allowGeneralComment: Boolean = true,
) {
    val colors = GoatTheme.colors
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = colors.sheet,
        contentColor = colors.foreground,
        tonalElevation = 0.dp,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        dragHandle = { GoatSheetGrabber() },
    ) {
        ReviewAddCommentSheetBody(
            target = target,
            commentText = commentText,
            onCommentTextChange = onCommentTextChange,
            onDismiss = onDismiss,
            onSubmit = onSubmit,
            showGrabber = false,
            filePathFallback = filePathFallback,
            scopeTitleFallback = scopeTitleFallback,
            allowGeneralComment = allowGeneralComment,
        )
    }
}
