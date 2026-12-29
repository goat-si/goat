package si.goat.mobile.features.media.viewer

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTokens

/** The lightbox top bar: Close, title and caption, page counter, and Share or the caller actions. */
@Composable
internal fun LightboxTopChrome(
    title: String?,
    caption: String?,
    currentIndex: Int,
    totalCount: Int,
    scale: Float,
    ink: Color,
    canShare: Boolean,
    onClose: () -> Unit,
    onShare: () -> Unit,
    trailingActions: (@Composable () -> Unit)? = null,
) {
    val mutedInk = GoatTokens.DarkColors.foregroundMuted
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(GoatTokens.DarkScreen.copy(alpha = 0.88f))
            .windowInsetsPadding(WindowInsets.statusBars),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatLayout.HeaderHeight)
                .padding(horizontal = 11.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            LightboxHeaderCircleButton(
                icon = Icons.Outlined.Close,
                contentDescription = stringResource(R.string.media_close_image_viewer),
                tint = ink,
                onClick = onClose,
            )

            Column(
                modifier = Modifier
                    .weight(1f)
                    .padding(horizontal = 8.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                if (!title.isNullOrBlank()) {
                    Text(
                        text = title,
                        style = MaterialTheme.typography.titleMedium,
                        color = ink,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.semantics { heading() },
                    )
                }
                val sublabel = buildString {
                    if (totalCount > 1) {
                        append("${currentIndex + 1} / $totalCount")
                    }
                    if (LightboxMath.isZoomed(scale)) {
                        if (isNotEmpty()) append(" · ")
                        append("${(scale * 10f).roundToInt() / 10f}x")
                    }
                }
                if (sublabel.isNotEmpty()) {
                    Text(
                        text = sublabel,
                        style = GoatTokens.TabularNumericStyle,
                        color = mutedInk,
                        maxLines = 1,
                    )
                }
            }

            if (trailingActions != null) {
                trailingActions()
            } else if (canShare) {
                LightboxHeaderCircleButton(
                    icon = Icons.Outlined.Share,
                    contentDescription = stringResource(R.string.media_share_image),
                    tint = ink,
                    onClick = onShare,
                )
            } else {
                Spacer(modifier = Modifier.width(GoatLayout.MinTouchTarget))
            }
        }

        if (!caption.isNullOrBlank()) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = 88.dp)
                    .verticalScroll(rememberScrollState())
                    .padding(start = 16.dp, end = 16.dp, bottom = 8.dp),
            ) {
                GoatSelectionContainer {
                    Text(
                        text = caption,
                        style = MaterialTheme.typography.bodySmall,
                        color = mutedInk,
                    )
                }
            }
        }
    }
}

@Composable
private fun LightboxHeaderCircleButton(
    icon: ImageVector,
    contentDescription: String,
    tint: Color,
    onClick: () -> Unit,
) {
    Box(
        modifier = Modifier
            .sizeIn(minWidth = GoatLayout.MinTouchTarget, minHeight = GoatLayout.MinTouchTarget)
            .clip(CircleShape)
            .semantics { this.contentDescription = contentDescription }
            .clickable(role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier
                .size(GoatLayout.HeaderActionButtonSize)
                .clip(CircleShape)
                .background(GoatTokens.DarkCard.copy(alpha = 0.72f), CircleShape)
                .border(GoatLayout.BorderWidth, GoatTokens.DarkBorder.copy(alpha = 0.85f), CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = tint,
                modifier = Modifier.size(GoatLayout.HeaderIconSize),
            )
        }
    }
}
