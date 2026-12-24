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
import si.goat.mobile.features.threads.ComposerSuggestion
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.threads.agents.ComposerTriggerAction
import si.goat.mobile.features.threads.agents.ComposerTriggerKind
import si.goat.mobile.features.threads.agents.ComposerTriggerMenuLogic
import si.goat.mobile.features.threads.agents.MentionKind
import si.goat.mobile.features.threads.agents.composerMenuHeading
import si.goat.mobile.features.threads.agents.ProviderSlashCommand
import si.goat.mobile.features.threads.agents.SlashCommandContext
import si.goat.mobile.features.threads.agents.TriggerCandidate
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
        insertText = "[@Computer](capability:computer-use) ",
        icon = ComposerPopoverIcon.COMPUTER,
        aliases = listOf("computer", "computer-use", "desktop", "cua", "screen"),
    ),
    ComposerCapabilitySpec(
        id = "capability:browser",
        title = "Browser",
        description = "Use the built-in browser for this turn",
        insertText = "[@Browser](capability:browser) ",
        icon = ComposerPopoverIcon.BROWSER,
        aliases = listOf("browser", "web", "preview"),
    ),
    ComposerCapabilitySpec(
        id = "capability:phone",
        title = "Phone",
        description = "See and operate a connected device or simulator for this turn",
        insertText = "[@Phone](capability:phone) ",
        icon = ComposerPopoverIcon.PHONE,
        aliases = listOf("phone", "phone-use", "device", "ios", "android", "simulator", "emulator", "mobile"),
    ),
)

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
    appRecordsBySuggestionId: Map<String, ComposerContextWireRecord.App> = emptyMap(),
    threadRecordsBySuggestionId: Map<String, ComposerContextWireRecord.Thread> = emptyMap(),
    computerUseUnavailableReason: String? = null,
    isLoading: Boolean = false,
    bots: List<ComposerBotMention> = emptyList(),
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
        )
        SuggestionTrigger.MENTION -> buildMentionPopoverState(
            trigger = activeTrigger,
            suggestions = suggestions,
            skills = mergedSkills,
            appRecordsBySuggestionId = appRecordsBySuggestionId,
            threadRecordsBySuggestionId = threadRecordsBySuggestionId,
            computerUseUnavailableReason = computerUseUnavailableReason,
            isLoading = isLoading,
            bots = bots,
        )
        SuggestionTrigger.SKILL -> buildSkillPopoverState(
            trigger = activeTrigger,
            skills = mergedSkills,
            isLoading = isLoading,
        )
        SuggestionTrigger.PULL_REQUEST -> buildPullRequestPopoverState(
            trigger = activeTrigger,
            suggestions = suggestions,
            isLoading = isLoading,
        )
    }
}

private fun mergeSkillCandidatesWithSuggestions(
    skills: List<TriggerCandidate>,
    suggestions: List<ComposerSuggestion>,
): List<TriggerCandidate> {
    val byKey = LinkedHashMap<String, TriggerCandidate>()
    for (s in skills) byKey.putIfAbsent(s.title.lowercase(Locale.ROOT), s)
    for (item in suggestions) {
        if (item.trigger != SuggestionTrigger.SKILL) continue
        val key = item.title.lowercase(Locale.ROOT)
        byKey.putIfAbsent(
            key,
            TriggerCandidate(
                id = item.id,
                kind = MentionKind.SKILL,
                title = item.title,
                description = item.subtitle.ifBlank { null },
                insertText = item.insertText.ifBlank { "$${item.title} " },
                sortKey = key,
            ),
        )
    }
    return byKey.values.toList()
}

private fun buildSkillPopoverState(
    trigger: ActiveTriggerQuery,
    skills: List<TriggerCandidate>,
    isLoading: Boolean,
): ComposerPopoverState {
    val ranked = ComposerTriggerMenuLogic.rankSkills(trigger.query, skills)
    val sections = ranked.map { section ->
        ComposerPopoverSection(
            title = section.label,
            rows = section.rows.map { row ->
                ComposerPopoverRow(
                    id = row.id,
                    title = row.title,
                    description = row.description.orEmpty(),
                    insertText = if (row.insertText.endsWith(" ")) row.insertText else "${row.insertText} ",
                    icon = ComposerPopoverIcon.SKILL,
                )
            },
        )
    }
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
    )
    val seenTitles = HashSet<String>()
    val allRows = ArrayList<ComposerPopoverRow>()
    for (section in menuSections) {
        for (row in section.rows) {
            seenTitles.add(row.title.lowercase(Locale.ROOT))
            val isSkillRow = row.title.startsWith("/skill:")
            allRows.add(
                ComposerPopoverRow(
                    id = row.id,
                    title = row.title,
                    description = row.description.orEmpty(),
                    insertText = row.insertText.ifEmpty { "${row.title} " },
                    icon = if (isSkillRow) ComposerPopoverIcon.SKILL else ComposerPopoverIcon.TERMINAL,
                    action = row.action,
                ),
            )
        }
    }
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
    val sections = if (allRows.isEmpty()) emptyList() else listOf(ComposerPopoverSection("Commands", allRows))
    val empty = if (sections.isEmpty()) {
        ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.SLASH_COMMAND, trigger.query, loading = false)
    } else {
        null
    }
    return ComposerPopoverState(trigger = trigger, sections = sections, emptyMessage = empty)
}

private fun buildMentionPopoverState(
    trigger: ActiveTriggerQuery,
    suggestions: List<ComposerSuggestion>,
    skills: List<TriggerCandidate>,
    appRecordsBySuggestionId: Map<String, ComposerContextWireRecord.App>,
    threadRecordsBySuggestionId: Map<String, ComposerContextWireRecord.Thread>,
    computerUseUnavailableReason: String?,
    isLoading: Boolean,
    bots: List<ComposerBotMention>,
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
        val sections = listOfNotNull(
            botMentionSection(parsed, bots),
            ComposerPopoverSection("Capabilities", capRows),
            ComposerPopoverSection("Categories", categories),
        )
        return ComposerPopoverState(trigger = trigger, sections = sections, emptyMessage = null)
    }

    val needle = parsed.text.trim().lowercase(Locale.ROOT)
    val sections = ArrayList<ComposerPopoverSection>()
    // A bot and a thread of the same name: the bot is the one to talk to, so it comes first.
    botMentionSection(parsed, bots)?.let(sections::add)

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

    var unprefixedCount = 0
    if (parsed.kind == MentionKind.SKILL || (parsed.kind == null && needle.isNotEmpty())) {
        val skillRows = ComposerTriggerMenuLogic.rankSkills(parsed.text, skills)
            .flatMap { it.rows }
            .let { if (parsed.kind == null) it.take(3) else it }
            .map { row ->
                ComposerPopoverRow(
                    id = row.id,
                    title = row.title,
                    description = row.description.orEmpty(),
                    insertText = if (row.insertText.endsWith(" ")) row.insertText else "${row.insertText} ",
                    icon = ComposerPopoverIcon.SKILL,
                )
            }
        if (skillRows.isNotEmpty()) {
            sections.add(ComposerPopoverSection("Skills", skillRows))
            if (parsed.kind == null) unprefixedCount += skillRows.size
        }
    }

    val mentionSuggestions = suggestions.filter { it.trigger == SuggestionTrigger.MENTION }.filter { item ->
        val titleLower = item.title.lowercase(Locale.ROOT)
        val subLower = item.subtitle.lowercase(Locale.ROOT)
        val kindMatch = when (parsed.kind) {
            null -> when {
                item.id.startsWith("app:") -> false
                item.id.startsWith("model:") -> needle.length >= 2
                else -> true
            }
            MentionKind.FILE -> item.id.startsWith("file:")
            MentionKind.SKILL -> false // Skills handled by ranked skill section above.
            MentionKind.APP -> item.id.startsWith("app:")
            MentionKind.THREAD -> item.id.startsWith("thread:")
            MentionKind.BOT, MentionKind.CAPABILITY -> false
            MentionKind.MODEL -> item.id.startsWith("model:")
        }
        kindMatch && (needle.isEmpty() || titleLower.contains(needle) || subLower.contains(needle))
    }.map { item ->
        val inferredKind = when {
            item.id.startsWith("file:") -> MentionKind.FILE
            item.id.startsWith("app:") -> MentionKind.APP
            item.id.startsWith("thread:") -> MentionKind.THREAD
            item.id.startsWith("model:") -> MentionKind.MODEL
            else -> parsed.kind ?: MentionKind.FILE
        }
        val icon = when {
            item.id.startsWith("file:") -> ComposerPopoverIcon.FOLDER
            item.id.startsWith("app:") -> ComposerPopoverIcon.COMPUTER
            item.id.startsWith("thread:") -> ComposerPopoverIcon.THREAD
            item.id.startsWith("skill:") -> ComposerPopoverIcon.SKILL
            else -> ComposerPopoverIcon.MENTION
        }
        inferredKind to ComposerPopoverRow(
            id = item.id,
            title = item.title,
            description = item.subtitle,
            insertText = item.insertText,
            icon = icon,
            contextRecord = appRecordsBySuggestionId[item.id] ?: threadRecordsBySuggestionId[item.id],
        )
    }
    if (mentionSuggestions.isNotEmpty()) {
        if (parsed.kind != null) {
            sections.add(ComposerPopoverSection(parsed.kind.sectionLabel, mentionSuggestions.map { it.second }))
        } else {
            val buckets = LinkedHashMap<MentionKind, MutableList<ComposerPopoverRow>>()
            for ((kind, row) in mentionSuggestions) {
                if (unprefixedCount >= 8) break
                val bucket = buckets.getOrPut(kind) { mutableListOf() }
                if (bucket.size >= 3) continue
                bucket.add(row)
                unprefixedCount += 1
            }
            for ((kind, rows) in buckets) {
                if (rows.isNotEmpty()) sections.add(ComposerPopoverSection(kind.sectionLabel, rows))
            }
        }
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
        val loadingMsg = if (isLoading && parsed.kind != MentionKind.FILE) "Loading…" else null
        loadingMsg ?: ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.PATH, trigger.query, loading = isLoading)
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
    val title = if (row.keepsMenuOpen || row.id.startsWith("capability:")) copy.phrase(row.title) else row.title
    val description = when {
        row.bot != null -> row.description
        row.icon == ComposerPopoverIcon.THREAD && !row.keepsMenuOpen -> copy.threadLine(row.description)
        else -> copy.message(row.description)
    }
    val rowA11y = buildString {
        append(title)
        if (row.description.isNotBlank()) append(", $description")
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
