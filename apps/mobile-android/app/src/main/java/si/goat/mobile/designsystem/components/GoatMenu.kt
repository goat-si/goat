package si.goat.mobile.designsystem.components

import androidx.annotation.DrawableRes
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.MenuDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.icon
import si.goat.mobile.designsystem.theme.iconMuted

/**
 * One entry of a [GoatMenu], shaped after RN `AppBarMenuItem` (`components/ui/AppBar.types.ts`).
 */
@Immutable
sealed interface GoatMenuItem {
    val id: String
}

/** A tappable row. [selected] draws a check mark (RN `selected` / menu state "on"). */
@Immutable
data class GoatMenuAction(
    override val id: String,
    val title: String,
    val onClick: () -> Unit,
    val icon: ImageVector? = null,
    val subtitle: String? = null,
    val enabled: Boolean = true,
    val selected: Boolean = false,
    val destructive: Boolean = false,
) : GoatMenuItem

/**
 * Nested items. [inline] shows them in place as a section (with [title] as its heading when set),
 * otherwise the group is a row that opens a submenu.
 */
@Immutable
data class GoatMenuGroup(
    override val id: String,
    val items: List<GoatMenuItem>,
    val title: String? = null,
    val icon: ImageVector? = null,
    val inline: Boolean = false,
) : GoatMenuItem

private val MenuShape = RoundedCornerShape(14.dp)
private val MenuMinWidth = 220.dp
private val MenuIconSize = 20.dp

/**
 * Header or overflow menu with inline sections, submenus, check marks and destructive rows.
 *
 * Mirrors the iOS trunk's header menus (system `Menu` with `Section` titles, a title and quiet
 * subtitle per row, nested `Menu` submenus and `Button(role: .destructive)`, e.g.
 * `ThreadHeaderToolbar.swift:73-175`) and RN `AppBarMenu`. The popup is the platform
 * [DropdownMenu] (focus, outside-tap and Back dismissal, TalkBack popup semantics) drawn on the card
 * colour with a hairline border and 14dp corners.
 *
 * Android deviations: a submenu replaces the menu contents with a back row (Android has no nested
 * popup menus); rows keep a 48dp minimum height; choosing an action closes the menu first.
 */
@Composable
fun GoatMenu(
    expanded: Boolean,
    onDismissRequest: () -> Unit,
    items: List<GoatMenuItem>,
    modifier: Modifier = Modifier,
    title: String? = null,
) {
    val colors = GoatTheme.colors
    DropdownMenu(
        expanded = expanded,
        onDismissRequest = onDismissRequest,
        modifier = modifier.widthIn(min = MenuMinWidth),
        shape = MenuShape,
        containerColor = colors.card,
        tonalElevation = 0.dp,
        shadowElevation = 8.dp,
        border = BorderStroke(GoatLayout.BorderWidth, colors.border),
    ) {
        GoatMenuPanel(items = items, onDismissRequest = onDismissRequest, title = title)
    }
}

/**
 * The rows of a [GoatMenu]: the top level or the open submenu with its back row. It leaves
 * composition when the menu closes, so a reopened menu starts at the top level.
 */
@Composable
internal fun GoatMenuPanel(
    items: List<GoatMenuItem>,
    onDismissRequest: () -> Unit,
    title: String?,
    modifier: Modifier = Modifier,
) {
    var path by remember { mutableStateOf(emptyList<GoatMenuGroup>()) }
    val open = path.lastOrNull()
    Column(modifier = modifier) {
        if (open == null) {
            if (title != null) GoatMenuSectionTitle(title)
            GoatMenuEntries(items, onDismissRequest, onOpen = { path = path + it })
        } else {
            GoatMenuBackRow(open.title.orEmpty(), onClick = { path = path.dropLast(1) })
            GoatHairline()
            GoatMenuEntries(open.items, onDismissRequest, onOpen = { path = path + it })
        }
    }
}

/**
 * Header circle button that opens a [GoatMenu] (RN `AppBarMenu`, the iOS toolbar `Menu`).
 * TalkBack reads [contentDescription] and "Menu"; the open state lives here.
 */
@Composable
fun GoatHeaderMenuButton(
    icon: ImageVector,
    contentDescription: String,
    items: List<GoatMenuItem>,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    title: String? = null,
) {
    var expanded by remember { mutableStateOf(false) }
    val menu = stringResource(R.string.b25_a4_menu)
    Box(modifier = modifier) {
        GoatHeaderCircleButton(
            icon = icon,
            contentDescription = contentDescription,
            onClick = { expanded = true },
            enabled = enabled,
            modifier = Modifier.semantics { stateDescription = menu },
        )
        GoatMenu(expanded = expanded, onDismissRequest = { expanded = false }, items = items, title = title)
    }
}

/** [GoatHeaderMenuButton] with a drawable glyph. */
@Composable
fun GoatHeaderMenuButton(
    @DrawableRes iconRes: Int,
    contentDescription: String,
    items: List<GoatMenuItem>,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    title: String? = null,
) {
    var expanded by remember { mutableStateOf(false) }
    val menu = stringResource(R.string.b25_a4_menu)
    Box(modifier = modifier) {
        GoatHeaderCircleButton(
            iconRes = iconRes,
            contentDescription = contentDescription,
            onClick = { expanded = true },
            enabled = enabled,
            modifier = Modifier.semantics { stateDescription = menu },
        )
        GoatMenu(expanded = expanded, onDismissRequest = { expanded = false }, items = items, title = title)
    }
}

@Composable
private fun GoatMenuEntries(
    items: List<GoatMenuItem>,
    onDismissRequest: () -> Unit,
    onOpen: (GoatMenuGroup) -> Unit,
) {
    items.forEachIndexed { index, item ->
        when (item) {
            is GoatMenuAction -> GoatMenuActionRow(item, onDismissRequest)
            is GoatMenuGroup -> if (item.inline) {
                // A section: separated from what came before, with its heading when it has one.
                if (index > 0) GoatHairline()
                if (item.title != null) GoatMenuSectionTitle(item.title)
                GoatMenuEntries(item.items, onDismissRequest, onOpen)
                if (index < items.lastIndex) GoatHairline()
            } else {
                GoatMenuSubmenuRow(item, onClick = { onOpen(item) })
            }
        }
    }
}

@Composable
private fun GoatMenuActionRow(action: GoatMenuAction, onDismissRequest: () -> Unit) {
    val colors = GoatTheme.colors
    val ink = if (action.destructive) colors.danger else colors.foreground
    DropdownMenuItem(
        text = { GoatMenuRowText(action.title, action.subtitle) },
        onClick = {
            onDismissRequest()
            action.onClick()
        },
        modifier = Modifier.semantics { if (action.selected) selected = true },
        leadingIcon = action.icon?.let { icon -> { Icon(icon, null, Modifier.size(MenuIconSize)) } },
        trailingIcon = if (action.selected) {
            { Icon(Icons.Rounded.Check, null, Modifier.size(MenuIconSize)) }
        } else {
            null
        },
        enabled = action.enabled,
        colors = MenuDefaults.itemColors(
            textColor = ink,
            leadingIconColor = if (action.destructive) colors.danger else colors.icon,
            trailingIconColor = colors.icon,
            disabledTextColor = colors.iconMuted,
            disabledLeadingIconColor = colors.iconMuted,
            disabledTrailingIconColor = colors.iconMuted,
        ),
    )
}

@Composable
private fun GoatMenuSubmenuRow(group: GoatMenuGroup, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val submenu = stringResource(R.string.b23_set_submenu)
    DropdownMenuItem(
        text = { GoatMenuRowText(group.title.orEmpty(), null) },
        onClick = onClick,
        modifier = Modifier.semantics { stateDescription = submenu },
        leadingIcon = group.icon?.let { icon -> { Icon(icon, null, Modifier.size(MenuIconSize)) } },
        trailingIcon = { Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, null, Modifier.size(MenuIconSize)) },
        colors = MenuDefaults.itemColors(
            textColor = colors.foreground,
            leadingIconColor = colors.icon,
            trailingIconColor = colors.iconMuted,
        ),
    )
}

@Composable
private fun GoatMenuBackRow(title: String, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    DropdownMenuItem(
        text = { Text(title, style = GoatType.SectionTitle, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        onClick = onClick,
        leadingIcon = { Icon(Icons.AutoMirrored.Rounded.ArrowBack, stringResource(R.string.action_back), Modifier.size(MenuIconSize)) },
        colors = MenuDefaults.itemColors(textColor = colors.foreground, leadingIconColor = colors.icon),
    )
}

@Composable
private fun GoatMenuRowText(title: String, subtitle: String?) {
    val colors = GoatTheme.colors
    Column {
        Text(title, style = GoatType.Body, maxLines = 2, overflow = TextOverflow.Ellipsis)
        if (subtitle != null) {
            Text(subtitle, style = GoatType.Caption, color = colors.foregroundMuted, maxLines = 2)
        }
    }
}

@Composable
private fun GoatMenuSectionTitle(title: String) {
    Text(
        text = title,
        style = GoatType.Caption,
        color = GoatTheme.colors.foregroundMuted,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = Modifier
            .padding(horizontal = 16.dp, vertical = 8.dp)
            .semantics { heading() },
    )
}
