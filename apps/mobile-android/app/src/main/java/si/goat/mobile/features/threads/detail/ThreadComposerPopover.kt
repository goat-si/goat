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
import si.goat.mobile.designsystem.l10n.threadCopy
import si.goat.mobile.core.ffi.RustSkillContext
import si.goat.mobile.features.threads.ComposerSuggestion
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.threads.agents.ComposerSkillZones
import si.goat.mobile.features.threads.agents.ComposerTriggerAction
import si.goat.mobile.features.threads.agents.ComposerTriggerKind
import si.goat.mobile.features.threads.agents.ComposerTriggerMenuLogic
import si.goat.mobile.features.threads.agents.MentionKind
import si.goat.mobile.features.threads.agents.composerMenuHeading
import si.goat.mobile.features.threads.agents.ProviderSlashCommand
import si.goat.mobile.features.threads.agents.SlashCommandContext
import si.goat.mobile.features.threads.agents.SkillRowBadge
import si.goat.mobile.features.threads.agents.TriggerCandidate
import si.goat.mobile.features.threads.agents.TriggerMenuRow
import si.goat.mobile.features.threads.agents.skillBadgeSpoken
import si.goat.mobile.features.threads.agents.skillBadgeText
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
    val contextRecord: ComposerContextWireRecord? = null,
    /** Drawn with its face in place of [icon]. */
    val bot: CrossThreadBot? = null,
    /** Where a skill comes from. */
    val badge: SkillRowBadge? = null,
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
 * Builds the sectioned RN-parity `/`, `@`, `$`, and `#` popover state from the active trigger,
 * live RPC candidates, provider slash catalog, and thread context.
 */
internal fun buildComposerPopoverState(
    activeTrigger: ActiveTriggerQuery?,
    suggestions: List<ComposerSuggestion>,
    hasBoard: Boolean = false,
    offersSideChat: Boolean = true,
    offersClear: Boolean = true,
    offersFork: Boolean = false,
    offersPlanMode: Boolean = false,
    providerOffersPlan: Boolean = offersPlanMode,
    reservesFork: Boolean = offersFork,
    hasCompactableConversation: Boolean = true,
    providerDriver: String? = null,
    providerCommands: List<ProviderSlashCommand> = emptyList(),
    skills: List<TriggerCandidate> = emptyList(),
    recordsBySuggestionId: Map<String, ComposerContextWireRecord> = emptyMap(),
    computerUseUnavailableReason: String? = null,
    isLoading: Boolean = false,
    bots: List<ComposerBotMention> = emptyList(),
    place: RustSkillContext = RustSkillContext(providerDriver),
    recentIds: List<String> = emptyList(),
): ComposerPopoverState? {
    if (activeTrigger == null) return null
    val mergedSkills = mergeSkillCandidatesWithSuggestions(skills, suggestions)
    return when (activeTrigger.trigger) {
        SuggestionTrigger.SLASH -> buildSlashPopoverState(
            trigger = activeTrigger,
            suggestions = suggestions,
            hasBoard = hasBoard,
            offersSideChat = offersSideChat,
            offersClear = offersClear,
            offersFork = offersFork,
            offersPlanMode = offersPlanMode,
            providerOffersPlan = providerOffersPlan,
            reservesFork = reservesFork,
            hasCompactableConversation = hasCompactableConversation,
            providerDriver = providerDriver,
            providerCommands = providerCommands,
            skills = mergedSkills,
            place = place,
        )
        SuggestionTrigger.MENTION -> buildMentionPopoverState(
            activeTrigger,
            ComposerMentionPool(suggestions, mergedSkills, bots, recordsBySuggestionId, computerUseUnavailableReason, isLoading, place, recentIds),
        )
        SuggestionTrigger.SKILL -> buildSkillPopoverState(
            trigger = activeTrigger,
            skills = mergedSkills,
            isLoading = isLoading,
            place = place,
        )
        SuggestionTrigger.PULL_REQUEST -> buildPullRequestPopoverState(
            trigger = activeTrigger,
            suggestions = suggestions,
            isLoading = isLoading,
        )
    }
}

/** [skills], and the suggested ones whose name none of them has. */
private fun mergeSkillCandidatesWithSuggestions(
    skills: List<TriggerCandidate>,
    suggestions: List<ComposerSuggestion>,
): List<TriggerCandidate> {
    val known = skills.mapTo(HashSet()) { it.title.lowercase(Locale.ROOT) }
    return skills + suggestions.filter { it.trigger == SuggestionTrigger.SKILL && known.add(it.title.lowercase(Locale.ROOT)) }.map { item ->
        TriggerCandidate(
            id = item.id,
            kind = MentionKind.SKILL,
            title = item.title,
            description = item.subtitle.ifBlank { null },
            insertText = item.insertText.ifBlank { "$${item.title} " },
            sortKey = item.title.lowercase(Locale.ROOT),
        )
    }
}

private fun buildSkillPopoverState(
    trigger: ActiveTriggerQuery,
    skills: List<TriggerCandidate>,
    isLoading: Boolean,
    place: RustSkillContext,
): ComposerPopoverState {
    val sections = ComposerSkillZones.sections(trigger.query, skills, place)
        .map { section -> ComposerPopoverSection(section.label, section.rows.map(TriggerMenuRow::toSkillRow)) }
    val empty = if (sections.isEmpty()) {
        ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.SKILL, trigger.query, loading = isLoading)
    } else {
        null
    }
    return ComposerPopoverState(trigger = trigger, sections = sections, emptyMessage = empty)
}

private fun buildPullRequestPopoverState(
    trigger: ActiveTriggerQuery,
    suggestions: List<ComposerSuggestion>,
    isLoading: Boolean,
): ComposerPopoverState {
    val needle = trigger.query.trim().lowercase(Locale.ROOT)
    val rows = suggestions
        .filter { it.trigger == SuggestionTrigger.PULL_REQUEST }
        .filter { item ->
            needle.isEmpty() ||
                item.title.lowercase(Locale.ROOT).contains(needle) ||
                item.subtitle.lowercase(Locale.ROOT).contains(needle)
        }
        .map { item ->
            ComposerPopoverRow(
                id = item.id,
                title = item.title,
                description = item.subtitle,
                insertText = item.insertText,
                icon = ComposerPopoverIcon.THREAD,
            )
        }
    val empty = if (rows.isEmpty()) {
        ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.PULL_REQUEST, trigger.query, loading = isLoading)
    } else {
        null
    }
    return ComposerPopoverState(
        trigger = trigger,
        sections = if (rows.isEmpty()) emptyList() else listOf(ComposerPopoverSection("Pull requests", rows)),
        emptyMessage = empty,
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
    providerOffersPlan: Boolean,
    reservesFork: Boolean,
    hasCompactableConversation: Boolean,
    providerDriver: String?,
    providerCommands: List<ProviderSlashCommand>,
    skills: List<TriggerCandidate>,
    place: RustSkillContext,
): ComposerPopoverState {
    val context = SlashCommandContext(
        atMessageStart = trigger.startIndex == 0,
        offersBoard = hasBoard,
        offersPlanMode = offersPlanMode,
        offersFork = offersFork,
        offersClear = offersClear,
        offersSideChat = offersSideChat,
        providerCommands = providerCommands,
    )
    val menuSections = ComposerTriggerMenuLogic.slashCommands(
        query = trigger.query,
        context = context,
        skills = skills,
        providerOffersPlan = providerOffersPlan,
        reservesFork = reservesFork,
        hasCompactableConversation = hasCompactableConversation,
        offersUsageLimits = true,
        hasThread = true,
        providerDriver = providerDriver,
        offersSecret = true,
        place = place,
    )
    val (commandSections, otherSections) = menuSections.partition { it.label == "Commands" }
    val allRows = commandSections.flatMapTo(ArrayList()) { it.rows }.mapTo(ArrayList(), TriggerMenuRow::toSlashRow)
    val seenTitles = menuSections.flatMap { it.rows }.mapTo(HashSet()) { it.title.lowercase(Locale.ROOT) }
    val needle = trigger.query.trim().lowercase(Locale.ROOT)
    for (item in suggestions) {
        if (item.trigger != SuggestionTrigger.SLASH) continue
        val normalized = item.title.lowercase(Locale.ROOT)
        if (normalized in seenTitles) continue
        if (needle.isNotEmpty() && !normalized.contains(needle) && !item.subtitle.lowercase(Locale.ROOT).contains(needle)) continue
        allRows.add(
            ComposerPopoverRow(
                id = item.id,
                title = item.title,
                description = item.subtitle,
                insertText = item.insertText,
                icon = ComposerPopoverIcon.TERMINAL,
            ),
        )
    }
    val sections = listOfNotNull(ComposerPopoverSection("Commands", allRows).takeIf { allRows.isNotEmpty() }) +
        otherSections.map { section -> ComposerPopoverSection(section.label, section.rows.map(TriggerMenuRow::toSkillRow)) }
    val empty = if (sections.isEmpty()) {
        ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.SLASH_COMMAND, trigger.query, loading = false)
    } else {
        null
    }
    return ComposerPopoverState(trigger = trigger, sections = sections, emptyMessage = empty)
}

private fun TriggerMenuRow.toSlashRow(): ComposerPopoverRow = if (title.startsWith("/skill:")) {
    toSkillRow()
} else {
    ComposerPopoverRow(
        id = id,
        title = title,
        description = description.orEmpty(),
        insertText = insertText.ifEmpty { "$title " },
        icon = ComposerPopoverIcon.TERMINAL,
        action = action,
    )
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
                    text = threadCopy()(state.emptyMessage.orEmpty()),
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
    val dismiss = threadCopy()("Dismiss suggestions")
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = 14.dp, end = if (showDismiss) 4.dp else 14.dp, top = 8.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = composerMenuHeading(title).uppercase(Locale.ROOT),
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
                    .semantics { contentDescription = dismiss },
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
    val copy = threadCopy()
    // Only the app's own rows have a title to translate. The others are named by a person or a computer.
    val title = if (row.keepsMenuOpen || row.id.startsWith("capability:")) composerMenuHeading(copy.phrase(row.title)) else row.title
    val description = when {
        row.bot != null -> row.description
        row.icon == ComposerPopoverIcon.THREAD && !row.keepsMenuOpen -> copy.threadLine(row.description)
        // The names of apps, windows and tabs are not the app's to translate.
        row.contextRecord != null -> row.description
        row.keepsMenuOpen -> composerMenuHeading(copy.message(row.description))
        else -> copy.message(row.description)
    }
    val badge = row.badge?.let { skillBadgeText(it) }
    val badgeSpoken = row.badge?.let { skillBadgeSpoken(it) }
    val rowA11y = buildString {
        append(title)
        if (row.description.isNotBlank()) append(", $description")
        if (!row.trailingHint.isNullOrBlank()) append(", ${row.trailingHint}")
        if (badgeSpoken != null) append(", $badgeSpoken")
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
            if (row.bot != null) {
                CrossThreadBotFace(row.bot, 18.dp)
            } else {
                Icon(
                    imageVector = popoverIconVector(row.icon),
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
            }
            Text(
                text = title,
                color = if (row.inactive) colors.foregroundMuted else colors.foreground,
                fontSize = 15.sp,
                fontWeight = FontWeight.Medium,
                maxLines = 1,
            )
            if (row.description.isNotBlank()) {
                Text(
                    text = description,
                    color = colors.foregroundMuted,
                    fontSize = 12.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
            } else {
                Spacer(modifier = Modifier.weight(1f))
            }
            val trailing = badge ?: row.trailingHint
            if (!trailing.isNullOrBlank()) {
                Text(
                    text = trailing,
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
