package si.goat.mobile.designsystem.components

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Lane A8's small kit for the Git sheets, Notes and Media screens until lane A4 ships shared equivalents.
 * Shapes follow RN `AndroidScreenHeader`, `SheetHeader.android.tsx`, `ListSection` (group radius 28 on
 * Android, `lib/designTokens.ts:6`) and `ListRow`, drawn with the iOS trunk's circle header buttons and
 * capsule buttons.
 */
object DomainKit {
    /** RN `MOBILE_SHAPE.group.android`. */
    val GroupRadius = 28.dp

    /** RN `MOBILE_COMPOSER.controlMinSize.android`. */
    val ControlMinSize = 48.dp
}

/**
 * RN `AndroidScreenHeader` / `SheetHeader`: back arrow ("Navigate up") for pushed cards, a close X for sheets
 * (RN puts the X leading when there is no back button and trailing after the actions when there is one).
 */
@Composable
fun DomainHeader(
    title: String,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    onBack: (() -> Unit)? = null,
    backLabel: String = stringResource(R.string.action_navigate_up),
    onClose: (() -> Unit)? = null,
    closeLabel: String = stringResource(R.string.action_close),
    showBottomBorder: Boolean = false,
    trailing: @Composable RowScope.() -> Unit = {},
) {
    val colors = GoatTheme.colors
    Column(modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 64.dp)
                .padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            when {
                onBack != null -> DomainHeaderIconButton(Icons.AutoMirrored.Filled.ArrowBack, backLabel, onBack)
                onClose != null -> DomainHeaderIconButton(Icons.Filled.Close, closeLabel, onClose)
                else -> Spacer(Modifier.width(12.dp))
            }
            Column(
                modifier = Modifier
                    .weight(1f)
                    .padding(horizontal = 8.dp),
            ) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleLarge,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.semantics { heading() },
                )
                if (!subtitle.isNullOrBlank()) {
                    Text(
                        text = subtitle,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                trailing()
                if (onBack != null && onClose != null) {
                    DomainHeaderIconButton(Icons.Filled.Close, closeLabel, onClose)
                }
            }
        }
        if (showBottomBorder) HorizontalDivider(color = colors.border, thickness = 0.5.dp)
    }
}

/** The iOS trunk's header circle button inside a 48dp touch target. */
@Composable
fun DomainHeaderIconButton(
    icon: ImageVector,
    contentDescription: String,
    onClick: () -> Unit,
    enabled: Boolean = true,
    selected: Boolean = false,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .size(GoatTokens.MinTouchTarget)
            .clip(CircleShape)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics { this.contentDescription = contentDescription },
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier
                .size(40.dp)
                .clip(CircleShape)
                .background(if (selected) colors.primary else colors.groupedCard),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = when {
                    !enabled -> colors.foregroundTertiary
                    selected -> colors.onPrimary
                    else -> colors.foreground
                },
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

/** RN `ListSection`: muted footnote title, a grouped card with radius 28, optional footer. */
@Composable
fun DomainSection(
    modifier: Modifier = Modifier,
    title: String? = null,
    footer: String? = null,
    trailing: @Composable RowScope.() -> Unit = {},
    content: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (title != null) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.bodySmall.copy(fontWeight = FontWeight.Medium),
                    color = colors.foregroundMuted,
                    modifier = Modifier.weight(1f).semantics { heading() },
                )
                trailing()
            }
        }
        Column(
            Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(DomainKit.GroupRadius))
                .background(colors.groupedCard),
        ) { content() }
        if (footer != null) {
            Text(
                text = footer,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                modifier = Modifier.padding(horizontal = 16.dp),
            )
        }
    }
}

/**
 * RN `ListRow` / `ListRowLayout`: label, optional description and trailing detail; a chevron when it
 * navigates. Spoken as "label, description, detail" like RN's accessibilityLabel.
 */
@Composable
fun DomainListRow(
    label: String,
    modifier: Modifier = Modifier,
    description: String? = null,
    detail: String? = null,
    icon: ImageVector? = null,
    destructive: Boolean = false,
    enabled: Boolean = true,
    showChevron: Boolean = false,
    onClick: (() -> Unit)? = null,
    trailing: (@Composable () -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val ink = when {
        !enabled -> colors.foregroundTertiary
        destructive -> colors.danger
        else -> colors.foreground
    }
    val spoken = listOfNotNull(label, description, detail).joinToString(", ")
    Row(
        modifier = modifier
            .fillMaxWidth()
            .defaultMinSize(minHeight = 56.dp)
            .then(
                if (onClick != null) {
                    Modifier.clickable(enabled = enabled, role = Role.Button, onClick = onClick)
                } else {
                    Modifier
                },
            )
            .semantics(mergeDescendants = true) { contentDescription = spoken }
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (icon != null) {
            Icon(icon, contentDescription = null, tint = if (destructive) colors.danger else colors.foregroundMuted, modifier = Modifier.size(22.dp))
        }
        Column(Modifier.weight(1f)) {
            Text(label, style = MaterialTheme.typography.bodyLarge, color = ink, maxLines = 2, overflow = TextOverflow.Ellipsis)
            if (!description.isNullOrBlank()) {
                Text(description, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 3, overflow = TextOverflow.Ellipsis)
            }
        }
        if (!detail.isNullOrBlank()) {
            Text(detail, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted, maxLines = 1)
        }
        trailing?.invoke()
        if (showChevron) {
            Icon(
                Icons.AutoMirrored.Filled.KeyboardArrowRight,
                contentDescription = null,
                tint = colors.foregroundTertiary,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

/** Hairline between rows inside a [DomainSection]. */
@Composable
fun DomainRowDivider() {
    HorizontalDivider(modifier = Modifier.padding(start = 16.dp), color = GoatTheme.colors.divider, thickness = 0.5.dp)
}

enum class DomainButtonTone { Primary, Secondary, Destructive, Text }

/** RN `Button`: a 48dp capsule (primary, secondary, destructive) or a text button; shows a spinner while loading. */
@Composable
fun DomainButton(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    tone: DomainButtonTone = DomainButtonTone.Primary,
    enabled: Boolean = true,
    loading: Boolean = false,
    icon: ImageVector? = null,
) {
    val colors = GoatTheme.colors
    val (container, ink) = when (tone) {
        DomainButtonTone.Primary -> colors.primary to colors.onPrimary
        DomainButtonTone.Secondary -> colors.secondarySurface to colors.onSecondarySurface
        DomainButtonTone.Destructive -> colors.danger to colors.onPrimary
        DomainButtonTone.Text -> colors.screen.copy(alpha = 0f) to colors.foreground
    }
    val active = enabled && !loading
    Row(
        modifier = modifier
            .heightIn(min = DomainKit.ControlMinSize)
            .clip(CircleShape)
            .background(if (active || tone == DomainButtonTone.Text) container else container.copy(alpha = 0.45f))
            .clickable(enabled = active, role = Role.Button, onClick = onClick)
            .semantics(mergeDescendants = true) { contentDescription = label }
            .padding(horizontal = 20.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.Center,
    ) {
        if (loading) {
            CircularProgressIndicator(modifier = Modifier.size(18.dp), color = ink, strokeWidth = 2.dp)
            Spacer(Modifier.width(8.dp))
        } else if (icon != null) {
            Icon(icon, contentDescription = null, tint = ink, modifier = Modifier.size(18.dp))
            Spacer(Modifier.width(8.dp))
        }
        Text(
            text = label,
            style = MaterialTheme.typography.labelLarge,
            color = if (active) ink else ink.copy(alpha = 0.6f),
            maxLines = 1,
        )
    }
}

/** RN `AppTextInput` on a grouped card: a rounded field with a placeholder. */
@Composable
fun DomainTextField(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    modifier: Modifier = Modifier,
    singleLine: Boolean = true,
    minLines: Int = 1,
    enabled: Boolean = true,
    keyboardOptions: KeyboardOptions = KeyboardOptions.Default,
    accessibilityLabel: String = placeholder,
) {
    val colors = GoatTheme.colors
    BasicTextField(
        value = value,
        onValueChange = onValueChange,
        enabled = enabled,
        singleLine = singleLine,
        minLines = minLines,
        keyboardOptions = keyboardOptions,
        textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground),
        cursorBrush = SolidColor(colors.focus),
        modifier = modifier
            .fillMaxWidth()
            .semantics { contentDescription = accessibilityLabel },
        decorationBox = { inner ->
            Box(
                Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(GoatTokens.CardRadius))
                    .background(colors.groupedCard)
                    .border(GoatTokens.BorderWidth, colors.border, RoundedCornerShape(GoatTokens.CardRadius))
                    .heightIn(min = DomainKit.ControlMinSize)
                    .padding(horizontal = 16.dp, vertical = 12.dp),
                contentAlignment = Alignment.CenterStart,
            ) {
                if (value.isEmpty()) {
                    Text(placeholder, style = MaterialTheme.typography.bodyLarge, color = colors.foregroundTertiary)
                }
                inner()
            }
        },
    )
}

/** Muted centered message used for empty and loading states (RN `EmptyState` text pair). */
@Composable
fun DomainEmptyState(title: String, modifier: Modifier = Modifier, message: String? = null) {
    val colors = GoatTheme.colors
    Column(
        modifier.fillMaxWidth().padding(vertical = 32.dp, horizontal = 24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text(title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        if (message != null) {
            Text(message, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
        }
        Spacer(Modifier.height(4.dp))
    }
}
