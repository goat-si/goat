package si.goat.mobile.features.settings.agentapprovals

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.hairline

private val APPROVAL_CARD_RADIUS = GoatRadius.DockWithComposer // 28.dp Android Recessed Precision card rhythm
private val CONTROL_RADIUS = 10.dp

@Composable
internal fun ApprovalsSectionCard(
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        modifier = modifier.fillMaxWidth(),
        color = colors.card,
        shape = RoundedCornerShape(APPROVAL_CARD_RADIUS),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 18.dp, vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            content()
        }
    }
}

@Composable
internal fun ApprovalsRowDivider() {
    HorizontalDivider(
        thickness = GoatLayout.HairlineWidth,
        color = GoatTheme.colors.hairline,
    )
}

/** Tactile monochrome outlined control (`PHIL-03`, `PHIL-05`, >= 48dp touch target). */
@Composable
internal fun ApprovalOutlineButton(
    label: String,
    enabled: Boolean,
    a11yLabel: String? = null,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val borderColor = if (enabled) colors.border else colors.hairline
    OutlinedButton(
        onClick = onClick,
        enabled = enabled,
        shape = RoundedCornerShape(CONTROL_RADIUS),
        border = BorderStroke(GoatLayout.BorderWidth, borderColor),
        contentPadding = PaddingValues(horizontal = 14.dp, vertical = 8.dp),
        colors = ButtonDefaults.outlinedButtonColors(
            containerColor = Color.Transparent,
            contentColor = colors.foreground,
            disabledContainerColor = Color.Transparent,
            disabledContentColor = colors.foregroundMuted,
        ),
        modifier = Modifier
            .defaultMinSize(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget)
            .semantics {
                if (a11yLabel != null && enabled) contentDescription = a11yLabel
            },
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelLarge,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
        )
    }
}

/** Quiet inline state pill: monochrome for neutral, semantic dot only on warn/danger (`PHIL-02`, `INV-01`). */
@Composable
internal fun ApprovalStatusBadge(
    label: String,
    tone: String,
) {
    val colors = GoatTheme.colors
    val (dotColor, textColor) = when (tone) {
        "danger" -> colors.danger to colors.danger
        "warn" -> colors.warning to colors.warning
        else -> null to colors.foregroundMuted
    }
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (dotColor != null) {
            Box(
                modifier = Modifier
                    .size(6.dp)
                    .background(dotColor, CircleShape),
            )
        }
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium,
            fontWeight = FontWeight.SemiBold,
            color = textColor,
        )
    }
}

/** Signed host-authored key/value facts (`SignedFacts` in `AgentApprovalsSection.tsx`). */
@Composable
internal fun SignedFactsBlock(
    fields: List<SignedDisplayField>,
    modifier: Modifier = Modifier,
) {
    if (fields.isEmpty()) return
    val colors = GoatTheme.colors
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        fields.forEach { field ->
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = field.label,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
                Text(
                    text = field.value,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foreground,
                    modifier = Modifier.weight(1f),
                )
            }
        }
    }
}

/**
 * Untrusted agent prose kept strictly apart from signed facts with a dashed hairline
 * and explicit label (`UnverifiedReason` in `AgentApprovalsSection.tsx`).
 */
@Composable
internal fun UnverifiedAgentReasonBox(
    reason: String?,
    label: String,
    modifier: Modifier = Modifier,
) {
    val words = reason?.trim().orEmpty()
    if (words.isEmpty()) return
    val colors = GoatTheme.colors
    val dashColor = colors.foregroundMuted.copy(alpha = 0.55f)
    val radius = 10.dp
    Column(
        modifier = modifier
            .fillMaxWidth()
            .drawBehind {
                val strokePx = GoatLayout.HairlineWidth.toPx().coerceAtLeast(1f)
                val dashPx = 5.dp.toPx()
                val gapPx = 4.dp.toPx()
                drawRoundRect(
                    color = dashColor,
                    cornerRadius = CornerRadius(radius.toPx(), radius.toPx()),
                    style = Stroke(
                        width = strokePx,
                        pathEffect = PathEffect.dashPathEffect(floatArrayOf(dashPx, gapPx), 0f),
                    ),
                )
            }
            .padding(horizontal = 12.dp, vertical = 9.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium,
            fontWeight = FontWeight.SemiBold,
            color = colors.foregroundMuted,
        )
        Text(
            text = words,
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
        )
    }
}
