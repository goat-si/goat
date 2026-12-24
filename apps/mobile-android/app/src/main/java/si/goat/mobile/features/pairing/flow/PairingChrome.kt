package si.goat.mobile.features.pairing.flow

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * The look of the RN connection pages (`ConnectionsNewRouteScreen`, `PairingScanCard`, `PairingManualSection`,
 * `PairingViewCard`, `ConnectionsRouteScreen`): grouped 26dp cards, pill actions and the RN text scale
 * (`apps/mobile/global.css:32-45`). Lane A4 owns the shared components; these stay local until it ships them.
 */
internal object PairingText {
    private val sans = FontFamily.SansSerif
    val xs = TextStyle(fontFamily = sans, fontSize = 13.sp, lineHeight = 17.sp)
    val xsMedium = xs.copy(fontWeight = FontWeight.Medium)
    val sm = TextStyle(fontFamily = sans, fontSize = 14.sp, lineHeight = 19.sp)
    val smMedium = sm.copy(fontWeight = FontWeight.Medium)
    val base = TextStyle(fontFamily = sans, fontSize = 16.sp, lineHeight = 23.sp)
    val baseMedium = base.copy(fontWeight = FontWeight.Medium)
    val baseSemibold = base.copy(fontWeight = FontWeight.SemiBold)
    val title = TextStyle(fontFamily = sans, fontSize = 18.sp, lineHeight = 23.sp, fontWeight = FontWeight.SemiBold)
    val code = TextStyle(
        fontFamily = FontFamily.Monospace,
        fontSize = 30.sp,
        lineHeight = 36.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 3.sp,
        fontFeatureSettings = GoatTokens.TabularFontFeature,
    )
    val codeSmall = code.copy(fontSize = 26.sp, lineHeight = 32.sp)
}

/** RN `rounded-[26px] border-continuous` card radius. */
internal val PairingCardShape = RoundedCornerShape(26.dp)

/** RN `useToolbarLayout` height on a phone: max(48, 56 × scale) (components/ui/useToolbarLayout.ts:18-22). */
private val HEADER_HEIGHT = 56.dp

/** RN `rounded-[24px]` list card radius (LocalEnvironmentList). */
internal val PairingListShape = RoundedCornerShape(24.dp)

/** A trailing header action (RN `SettingsScreen` `actions`): an icon button that can show progress. */
internal class PairingHeaderAction(
    val contentDescription: String,
    val icon: ImageVector = Icons.Rounded.Check,
    val enabled: Boolean = true,
    val loading: Boolean = false,
    val circled: Boolean = false,
    val onClick: () -> Unit,
)

/**
 * The RN Android settings `AppBar` (`AndroidScreenHeader`): "Navigate up", the title and the trailing actions
 * in a 56dp row.
 */
@Composable
internal fun PairingPageHeader(
    title: String,
    onBack: (() -> Unit)?,
    actions: List<PairingHeaderAction> = emptyList(),
    bottomBorder: Boolean = false,
    centered: Boolean = false,
    /** False while the page shows its title itself. */
    showsTitle: Boolean = true,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = HEADER_HEIGHT)
            .then(if (bottomBorder) Modifier.drawBehind {
                val stroke = GoatTokens.BorderWidth.toPx()
                drawLine(colors.border, Offset(0f, size.height - stroke / 2), Offset(size.width, size.height - stroke / 2), stroke)
            } else Modifier)
            .padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (onBack != null) {
            IconButton(onClick = onBack, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = tr("Navigate up"), tint = colors.foreground)
            }
        } else if (centered && actions.isNotEmpty()) {
            Spacer(Modifier.width(GoatTokens.MinTouchTarget * actions.size))
        } else {
            Spacer(Modifier.width(12.dp))
        }
        if (!showsTitle) Spacer(Modifier.weight(1f)) else Text(
            text = title,
            style = PairingText.title,
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            textAlign = if (centered) androidx.compose.ui.text.style.TextAlign.Center else null,
            modifier = Modifier
                .weight(1f)
                .padding(horizontal = 4.dp)
                .semantics { heading() },
        )
        if (actions.isEmpty() && centered && onBack != null) {
            Spacer(Modifier.width(GoatTokens.MinTouchTarget))
        }
        actions.forEach { action ->
            IconButton(
                onClick = action.onClick,
                enabled = action.enabled && !action.loading,
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .semantics { contentDescription = action.contentDescription },
            ) {
                if (action.loading) {
                    CircularProgressIndicator(
                        strokeWidth = 2.dp,
                        color = colors.foreground,
                        modifier = Modifier.size(20.dp),
                    )
                } else if (action.circled) {
                    Box(
                        modifier = Modifier
                            .size(40.dp)
                            .clip(CircleShape)
                            .background(colors.card)
                            .border(GoatTokens.BorderWidth, colors.border, CircleShape),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = action.icon,
                            contentDescription = null,
                            tint = if (action.enabled) colors.foreground else colors.foregroundTertiary,
                            modifier = Modifier.size(20.dp),
                        )
                    }
                } else {
                    Icon(
                        imageVector = action.icon,
                        contentDescription = null,
                        tint = if (action.enabled) colors.foreground else colors.foregroundTertiary,
                    )
                }
            }
        }
    }
}

/**
 * Raised opaque pairing card (`colors.card`: `#FDFDFE` light / `#24262C` dark) resting on the
 * recessed sheet well (`colors.screen`), matching RN `rounded-[26px] bg-grouped-card`.
 */
@Composable
internal fun PairingCard(
    modifier: Modifier = Modifier,
    bordered: Boolean = false,
    borderColor: Color? = null,
    contentPadding: androidx.compose.foundation.layout.PaddingValues =
        androidx.compose.foundation.layout.PaddingValues(16.dp),
    verticalSpacing: androidx.compose.ui.unit.Dp = 12.dp,
    content: @Composable ColumnScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    val stroke = when {
        borderColor != null -> BorderStroke(GoatTokens.BorderWidth, borderColor)
        bordered -> BorderStroke(GoatTokens.BorderWidth, colors.border)
        else -> null
    }
    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(PairingCardShape)
            .background(colors.card)
            .then(if (stroke != null) Modifier.border(stroke, PairingCardShape) else Modifier)
            .padding(contentPadding),
        verticalArrangement = Arrangement.spacedBy(verticalSpacing),
        content = content,
    )
}

/** Tone of [PairingPill]: Primary (`colors.foreground`), Secondary (`colors.secondarySurface`), or flat Text. */
internal enum class PairingPillTone { Primary, Secondary, Text }

/** RN `ScanActionPill` / `ActionButton`: a rounded-full pill with an optional leading icon. */
@Composable
internal fun PairingPill(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    tone: PairingPillTone = PairingPillTone.Secondary,
    enabled: Boolean = true,
) {
    val colors = GoatTheme.colors
    val bgColor = when (tone) {
        PairingPillTone.Primary -> colors.foreground
        PairingPillTone.Secondary -> colors.secondarySurface
        PairingPillTone.Text -> Color.Transparent
    }
    val ink = if (tone == PairingPillTone.Primary) colors.screen else colors.foreground
    Row(
        modifier = modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clip(RoundedCornerShape(percent = 50))
            .background(bgColor)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .alpha(if (enabled) 1f else 0.5f)
            .padding(horizontal = if (tone == PairingPillTone.Primary) 20.dp else 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
    ) {
        if (icon != null) {
            Icon(icon, contentDescription = null, tint = ink, modifier = Modifier.size(16.dp))
        }
        Text(text = label, style = PairingText.smMedium, color = ink)
    }
}

/** RN `px-4 text-sm leading-normal text-foreground-muted` helper line under a card. */
@Composable
internal fun PairingCaption(text: String, modifier: Modifier = Modifier, color: Color? = null) {
    Text(
        text = text,
        style = PairingText.sm,
        color = color ?: GoatTheme.colors.foregroundMuted,
        modifier = modifier.padding(horizontal = 16.dp),
    )
}

/** RN `px-4 text-sm font-goat-medium text-foreground-muted` section label. */
@Composable
internal fun PairingSectionLabel(text: String, modifier: Modifier = Modifier) {
    Text(
        text = text,
        style = PairingText.smMedium,
        color = GoatTheme.colors.foregroundMuted,
        modifier = modifier.padding(horizontal = 16.dp),
    )
}

/** RN `ml-4 border-t border-border-subtle` row divider inside a grouped card. */
@Composable
internal fun PairingRowDivider() {
    Box(
        Modifier
            .padding(start = 16.dp)
            .fillMaxWidth()
            .height(0.5.dp)
            .background(GoatTheme.colors.divider),
    )
}
