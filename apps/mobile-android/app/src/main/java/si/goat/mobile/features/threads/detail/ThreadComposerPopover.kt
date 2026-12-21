package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.background
import androidx.compose.foundation.border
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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.AlternateEmail
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.Public
import androidx.compose.material.icons.outlined.Smartphone
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.outlined.Widgets
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import si.goat.mobile.features.threads.ComposerSuggestion
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.threads.agents.ComposerTriggerAction
import si.goat.mobile.features.threads.agents.ComposerTriggerKind
import si.goat.mobile.features.threads.agents.ComposerTriggerMenuLogic
import si.goat.mobile.features.threads.agents.MentionKind
import si.goat.mobile.features.threads.agents.SlashCommandContext
import si.goat.mobile.designsystem.components.goatDropShadow
import si.goat.mobile.designsystem.theme.GoatComposerStyle
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import java.util.Locale

private val POPOVER_CORNER_RADIUS = 16.dp
private val POPOVER_MAX_HEIGHT = 220.dp

enum class ComposerPopoverIcon {
    TERMINAL,
    COMPUTER,
    BROWSER,
    PHONE,
    SKILL,
    FOLDER,
    THREAD,
    MENTION,
}

data class ComposerPopoverRow(
    val id: String,
    val title: String,
    val description: String,
    val insertText: String,
    val icon: ComposerPopoverIcon,
    val trailingHint: String? = null,
    val action: ComposerTriggerAction? = null,
    val keepsMenuOpen: Boolean = false,
    val inactive: Boolean = false,
)

data class ComposerPopoverSection(
    val title: String,
    val rows: List<ComposerPopoverRow>,
)

data class ComposerPopoverState(
    val trigger: ActiveTriggerQuery,
    val sections: List<ComposerPopoverSection>,
    val emptyMessage: String?,
) {
    val isVisible: Boolean
        get() = sections.any { it.rows.isNotEmpty() } || emptyMessage != null
}

/**
 * Capability descriptors for bare `@` and `@<query>` matching RN
 * `ComposerCommandPopover.tsx` & `use-composer-command-menu.ts:107-118` (Screenshot 7).
 */
internal data class ComposerCapabilitySpec(
    val id: String,
    val title: String,
    val description: String,
    val insertText: String,
    val icon: ComposerPopoverIcon,
    val aliases: List<String>,
    val inactive: Boolean = false,
)

private val DEFAULT_CAPABILITIES: List<ComposerCapabilitySpec> = listOf(
    ComposerCapabilitySpec(
        id = "capability:computer",
        title = "Computer",
        description = "See and operate apps on the connected computer for this turn",
        insertText = "@computer ",
        icon = ComposerPopoverIcon.COMPUTER,
        aliases = listOf("computer", "computer-use", "desktop", "cua", "screen"),
    ),
    ComposerCapabilitySpec(
        id = "capability:browser",
        title = "Browser",
        description = "Use the built-in browser for this turn",
        insertText = "@browser ",
        icon = ComposerPopoverIcon.BROWSER,
        aliases = listOf("browser", "web", "preview"),
    ),
    ComposerCapabilitySpec(
        id = "capability:phone",
        title = "Phone",
        description = "See and operate a connected device or simulator for this turn",
        insertText = "@phone ",
        icon = ComposerPopoverIcon.PHONE,
        aliases = listOf("phone", "phone-use", "device", "ios", "android", "simulator", "emulator", "mobile"),
    ),
)

/**
 * Builds the sectioned RN-parity `/` slash commands and `@` capabilities/categories popover state
 * from the active trigger, snapshot suggestions, and thread context (Screenshots 6 & 7).
 */
internal fun buildComposerPopoverState(
    activeTrigger: ActiveTriggerQuery?,
    suggestions: List<ComposerSuggestion>,
    hasBoard: Boolean = false,
    offersSideChat: Boolean = true,
    offersClear: Boolean = true,
    offersFork: Boolean = false,
    offersPlanMode: Boolean = false,
    computerUseUnavailableReason: String? = null,
): ComposerPopoverState? {
    if (activeTrigger == null) return null
    return when (activeTrigger.trigger) {
        SuggestionTrigger.SLASH -> buildSlashPopoverState(
            trigger = activeTrigger,
            suggestions = suggestions,
            hasBoard = hasBoard,
            offersSideChat = offersSideChat,
            offersClear = offersClear,
            offersFork = offersFork,
            offersPlanMode = offersPlanMode,
        )
        SuggestionTrigger.MENTION -> buildMentionPopoverState(
            trigger = activeTrigger,
            suggestions = suggestions,
            computerUseUnavailableReason = computerUseUnavailableReason,
        )
        SuggestionTrigger.SKILL -> buildSimpleTriggerPopoverState(
            trigger = activeTrigger,
            suggestions = suggestions,
            sectionTitle = "Skills",
            icon = ComposerPopoverIcon.SKILL,
            emptyFallback = "No matching skills.",
        )
        SuggestionTrigger.PULL_REQUEST -> buildSimpleTriggerPopoverState(
            trigger = activeTrigger,
            suggestions = suggestions,
            sectionTitle = "Pull requests",
            icon = ComposerPopoverIcon.THREAD,
            emptyFallback = "No matching pull requests.",
        )
    }
}

private fun buildSimpleTriggerPopoverState(
    trigger: ActiveTriggerQuery,
    suggestions: List<ComposerSuggestion>,
    sectionTitle: String,
    icon: ComposerPopoverIcon,
    emptyFallback: String,
): ComposerPopoverState {
    val rows = suggestions
        .filter { it.trigger == trigger.trigger }
        .filter { item ->
            trigger.query.isEmpty() ||
                item.title.lowercase(Locale.ROOT).contains(trigger.query) ||
                item.subtitle.lowercase(Locale.ROOT).contains(trigger.query)
        }
        .map { item ->
            ComposerPopoverRow(
                id = item.id,
                title = item.title,
                description = item.subtitle,
                insertText = item.insertText,
                icon = icon,
            )
        }
    return ComposerPopoverState(
        trigger = trigger,
        sections = if (rows.isEmpty()) emptyList() else listOf(ComposerPopoverSection(sectionTitle, rows)),
        emptyMessage = if (rows.isEmpty()) emptyFallback else null,
    )
}

private fun buildSlashPopoverState(
    trigger: ActiveTriggerQuery,
    suggestions: List<ComposerSuggestion>,
    hasBoard: Boolean,
    offersSideChat: Boolean,
    offersClear: Boolean,
    offersFork: Boolean,
    offersPlanMode: Boolean,
): ComposerPopoverState {
    val context = SlashCommandContext(
        atMessageStart = trigger.startIndex == 0,
        offersBoard = hasBoard,
        offersPlanMode = offersPlanMode,
        offersFork = offersFork,
        offersClear = offersClear,
        offersSideChat = offersSideChat,
    )
    val builtinRows = ComposerTriggerMenuLogic.slashCommands(trigger.query, context)
        .flatMap { it.rows }
        .map { row ->
            ComposerPopoverRow(
                id = row.id,
                title = row.title,
                description = row.description.orEmpty(),
                insertText = row.insertText.ifEmpty { "${row.title} " },
                icon = ComposerPopoverIcon.TERMINAL,
                action = row.action,
            )
        }
    val seenTitles = builtinRows.mapTo(HashSet()) { it.title.lowercase(Locale.ROOT) }
    val extraRows = suggestions
        .filter { it.trigger == SuggestionTrigger.SLASH }
        .filter { item ->
            val normalized = item.title.lowercase(Locale.ROOT)
            normalized !in seenTitles &&
                (trigger.query.isEmpty() ||
                    normalized.contains(trigger.query) ||
                    item.subtitle.lowercase(Locale.ROOT).contains(trigger.query))
        }
        .map { item ->
            ComposerPopoverRow(
                id = item.id,
                title = item.title,
                description = item.subtitle,
                insertText = item.insertText,
                icon = ComposerPopoverIcon.TERMINAL,
            )
        }
    val allRows = builtinRows + extraRows
    val sections = if (allRows.isEmpty()) emptyList() else listOf(ComposerPopoverSection("Commands", allRows))
    val empty = if (allRows.isEmpty()) {
        ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.SLASH_COMMAND, trigger.query, loading = false)
    } else {
        null
    }
    return ComposerPopoverState(trigger = trigger, sections = sections, emptyMessage = empty)
}

private fun buildMentionPopoverState(
    trigger: ActiveTriggerQuery,
    suggestions: List<ComposerSuggestion>,
    computerUseUnavailableReason: String?,
): ComposerPopoverState {
    val capabilities = DEFAULT_CAPABILITIES.map { spec ->
        if (spec.id == "capability:computer" && !computerUseUnavailableReason.isNullOrBlank()) {
            spec.copy(description = computerUseUnavailableReason, inactive = true)
        } else {
            spec
        }
    }
    val categories = ComposerTriggerMenuLogic.bareAtCategories().rows.map { row ->
        val icon = when (row.insertText) {
            "@skill:" -> ComposerPopoverIcon.SKILL
            "@app:" -> ComposerPopoverIcon.COMPUTER
            "@file:" -> ComposerPopoverIcon.FOLDER
            "@thread:" -> ComposerPopoverIcon.THREAD
            else -> ComposerPopoverIcon.MENTION
        }
        ComposerPopoverRow(
            id = row.id,
            title = row.title,
            description = row.description.orEmpty(),
            insertText = row.insertText,
            icon = icon,
            trailingHint = row.insertText,
            keepsMenuOpen = true,
        )
    }

    val parsed = ComposerTriggerMenuLogic.parseMentionQuery(trigger.query)
    if (parsed.kind == null && parsed.text.isBlank()) {
        // Bare '@' matches Screenshot 7: CAPABILITIES first, then CATEGORIES with right-aligned @prefix: hints.
        val capRows = capabilities.map { spec ->
            ComposerPopoverRow(
                id = spec.id,
                title = spec.title,
                description = spec.description,
                insertText = spec.insertText,
                icon = spec.icon,
                inactive = spec.inactive,
            )
        }
        val sections = listOf(
            ComposerPopoverSection("Capabilities", capRows),
            ComposerPopoverSection("Categories", categories),
        )
        return ComposerPopoverState(trigger = trigger, sections = sections, emptyMessage = null)
    }

    val needle = parsed.text.trim().lowercase(Locale.ROOT)
    val sections = ArrayList<ComposerPopoverSection>()

    if (parsed.kind == null || parsed.kind == MentionKind.CAPABILITY) {
        val matchingCaps = capabilities.filter { spec ->
            needle.isEmpty() ||
                spec.title.lowercase(Locale.ROOT).contains(needle) ||
                spec.description.lowercase(Locale.ROOT).contains(needle) ||
                spec.aliases.any { it.contains(needle) }
        }.map { spec ->
            ComposerPopoverRow(
                id = spec.id,
                title = spec.title,
                description = spec.description,
                insertText = spec.insertText,
                icon = spec.icon,
                inactive = spec.inactive,
            )
        }
        if (matchingCaps.isNotEmpty()) {
            sections.add(ComposerPopoverSection("Capabilities", matchingCaps))
        }
    }

    val mentionSuggestions = suggestions.filter { it.trigger == SuggestionTrigger.MENTION }.filter { item ->
        val titleLower = item.title.lowercase(Locale.ROOT)
        val subLower = item.subtitle.lowercase(Locale.ROOT)
        val kindMatch = when (parsed.kind) {
            null -> true
            MentionKind.FILE -> titleLower.contains('.') || subLower.contains('/') || item.id.contains("file")
            MentionKind.SKILL -> item.id.contains("skill") || subLower.contains("skill")
            MentionKind.APP -> item.id.contains("app") || subLower.contains("app")
            MentionKind.THREAD -> item.id.contains("thread") || subLower.contains("thread")
            MentionKind.CAPABILITY -> false
            MentionKind.MODEL -> item.id.contains("model")
        }
        kindMatch && (needle.isEmpty() || titleLower.contains(needle) || subLower.contains(needle))
    }.map { item ->
        val icon = when {
            item.title.contains('.') || item.subtitle.contains('/') -> ComposerPopoverIcon.FOLDER
            parsed.kind == MentionKind.SKILL -> ComposerPopoverIcon.SKILL
            parsed.kind == MentionKind.THREAD -> ComposerPopoverIcon.THREAD
            else -> ComposerPopoverIcon.MENTION
        }
        ComposerPopoverRow(
            id = item.id,
            title = item.title,
            description = item.subtitle,
            insertText = item.insertText,
            icon = icon,
        )
    }
    if (mentionSuggestions.isNotEmpty()) {
        val sectionTitle = parsed.kind?.sectionLabel ?: "Mentions"
        sections.add(ComposerPopoverSection(sectionTitle, mentionSuggestions))
    }

    if (parsed.kind == null) {
        val matchingCategories = categories.filter { row ->
            row.title.lowercase(Locale.ROOT).contains(needle) ||
                row.description.lowercase(Locale.ROOT).contains(needle)
        }
        if (matchingCategories.isNotEmpty()) {
            sections.add(ComposerPopoverSection("Categories", matchingCategories))
        }
    }

    val empty = if (sections.isEmpty()) {
        ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.PATH, trigger.query, loading = false)
    } else {
        null
    }
    return ComposerPopoverState(trigger = trigger, sections = sections, emptyMessage = empty)
}

/**
 * Floating `/` slash commands & `@` capabilities/categories popover anchored directly above the
 * thread composer, matching RN `ComposerCommandPopover.tsx` (Screenshots 6 & 7).
 */
@Composable
internal fun ThreadComposerPopover(
    state: ComposerPopoverState,
    onSelect: (ComposerPopoverRow) -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(POPOVER_CORNER_RADIUS)
    val shadowAlpha = if (colors.isDark) GoatComposerStyle.ShadowAlphaDark else GoatComposerStyle.ShadowAlphaLight
    val shadowRadius = if (colors.isDark) GoatComposerStyle.ShadowRadiusDark else GoatComposerStyle.ShadowRadiusLight

    Box(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 4.dp)
            .goatDropShadow(
                shape = shape,
                color = Color.Black.copy(alpha = shadowAlpha),
                radius = shadowRadius,
                offsetY = 2.dp,
            )
            .clip(shape)
            .background(colors.card, shape)
            .border(GoatTokens.BorderWidth, colors.border, shape),
    ) {
        if (state.sections.isEmpty()) {
            Column(modifier = Modifier.fillMaxWidth()) {
                val fallbackHeader = when (state.trigger.trigger) {
                    SuggestionTrigger.SLASH -> "Commands"
                    SuggestionTrigger.SKILL -> "Skills"
                    SuggestionTrigger.PULL_REQUEST -> "Pull requests"
                    SuggestionTrigger.MENTION -> "Mentions"
                }
                PopoverSectionHeader(
                    title = fallbackHeader,
                    showDismiss = true,
                    onDismiss = onDismiss,
                )
                Text(
                    text = state.emptyMessage.orEmpty(),
                    color = colors.foregroundTertiary,
                    fontSize = 12.sp,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                )
            }
        } else {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = POPOVER_MAX_HEIGHT)
                    .verticalScroll(rememberScrollState()),
            ) {
                state.sections.forEachIndexed { sectionIndex, section ->
                    if (section.rows.isEmpty()) return@forEachIndexed
                    if (sectionIndex > 0) {
                        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                    }
                    PopoverSectionHeader(
                        title = section.title,
                        showDismiss = sectionIndex == 0,
                        onDismiss = onDismiss,
                    )
                    section.rows.forEachIndexed { rowIndex, row ->
                        val isLastOverall = sectionIndex == state.sections.lastIndex && rowIndex == section.rows.lastIndex
                        PopoverInlineRow(
                            row = row,
                            showBottomDivider = !isLastOverall && rowIndex < section.rows.lastIndex,
                            onClick = { onSelect(row) },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun PopoverSectionHeader(
    title: String,
    showDismiss: Boolean,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = 14.dp, end = if (showDismiss) 4.dp else 14.dp, top = 8.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = title.uppercase(Locale.ROOT),
            color = colors.foregroundMuted,
            fontSize = 12.sp,
            fontWeight = FontWeight.Bold,
            letterSpacing = 0.06.em,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier
                .weight(1f)
                .semantics { heading() },
        )
        if (showDismiss) {
            Box(
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .clip(CircleShape)
                    .clickable(role = Role.Button, onClick = onDismiss)
                    .semantics { contentDescription = "Dismiss suggestions" },
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.Close,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
    }
}

@Composable
private fun PopoverInlineRow(
    row: ComposerPopoverRow,
    showBottomDivider: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val rowA11y = buildString {
        append(row.title)
        if (row.description.isNotBlank()) append(", ${row.description}")
        if (!row.trailingHint.isNullOrBlank()) append(", ${row.trailingHint}")
    }
    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(enabled = !row.inactive, role = Role.Button, onClick = onClick)
                .padding(horizontal = 14.dp, vertical = 10.dp)
                .semantics(mergeDescendants = true) { contentDescription = rowA11y },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(
                imageVector = popoverIconVector(row.icon),
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(16.dp),
            )
            Text(
                text = row.title,
                color = if (row.inactive) colors.foregroundMuted else colors.foreground,
                fontSize = 15.sp,
                fontWeight = FontWeight.Medium,
                maxLines = 1,
            )
            if (row.description.isNotBlank()) {
                Text(
                    text = row.description,
                    color = colors.foregroundMuted,
                    fontSize = 12.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
            } else {
                Spacer(modifier = Modifier.weight(1f))
            }
            if (!row.trailingHint.isNullOrBlank()) {
                Text(
                    text = row.trailingHint,
                    color = colors.foregroundTertiary,
                    fontSize = 12.sp,
                    maxLines = 1,
                )
            }
        }
        if (showBottomDivider) {
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
        }
    }
}

private fun popoverIconVector(icon: ComposerPopoverIcon): ImageVector = when (icon) {
    ComposerPopoverIcon.TERMINAL -> Icons.Outlined.Terminal
    ComposerPopoverIcon.COMPUTER -> Icons.Outlined.Computer
    ComposerPopoverIcon.BROWSER -> Icons.Outlined.Public
    ComposerPopoverIcon.PHONE -> Icons.Outlined.Smartphone
    ComposerPopoverIcon.SKILL -> Icons.Outlined.Widgets
    ComposerPopoverIcon.FOLDER -> Icons.Outlined.Folder
    ComposerPopoverIcon.THREAD -> Icons.Outlined.ChatBubbleOutline
    ComposerPopoverIcon.MENTION -> Icons.Outlined.AlternateEmail
}
