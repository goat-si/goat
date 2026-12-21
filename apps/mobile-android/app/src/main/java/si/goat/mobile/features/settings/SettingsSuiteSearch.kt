package si.goat.mobile.features.settings

import java.text.Normalizer
import java.util.Locale
import si.goat.mobile.features.settings.pages.section

/**
 * Settings search. Fold ports paletteSearch.ts foldSearchQuery.
 * Label matches outrank keywords. A meaningful query shorter than 4 characters
 * must equal a whole keyword word. Row order stays the hub order.
 */
object SettingsSearch {
    const val EMPTY_TITLE = "No results"

    private val FILLER = setOf("a", "an", "and", "for", "in", "of", "on", "the", "to", "with")
    private val COMBINING = Regex("\\p{M}+")
    private val WHITESPACE = Regex("\\s+")
    private val WORD_SPLIT = Regex("[^\\p{L}\\p{N}]+")
    private val WRAPPING_QUOTES = wrappingQuotes()

    val SETTINGS_SEARCH_TERMS: Map<String, List<String>> = mapOf(
        "SettingsAccount" to listOf("account", "profile", "sign out", "delete account", "unbind", "mesh", "early access", "relay"),
        "SettingsEnvironments" to listOf("paired hosts", "direct host", "hosts", "devices", "fleet", "machines", "default machine", "environments", "servers", "connections", "pair", "add environment", "remote", "tailscale"),
        "SettingsNotifications" to listOf("push", "alerts", "live activity", "agent activity"),
        "SettingsAppearance" to listOf("theme", "dark mode", "light mode", "colors", "font size", "text size", "code", "diffs", "terminal", "word break", "math"),
        "SettingsKeyboard" to listOf("keyboard", "return", "enter", "send message", "new line", "prompt suggestions", "composer"),
        "SettingsLanguage" to listOf("language", "locale", "translation", "english"),
        "SettingsNavigation" to listOf("tabs", "tab order", "reorder", "hide tabs"),
        "SettingsMicrophone" to listOf("voice", "dictation", "audio input", "bluetooth"),
        "SettingsScheduledTasks" to listOf("automations", "schedule", "cron", "recurring", "webhook"),
        "SettingsProjectOverview" to listOf("project", "checkouts", "worktrees", "delete project"),
        "SettingsOrganization" to listOf("project grouping", "group projects", "organization", "sidebar"),
        "SettingsThreads" to listOf("auto-settle", "settle", "snooze", "usage limits", "auto-resume", "working section", "use last project", "tool calls in chat", "hide tool calls", "commands edits searches", "work log", "zen", "final answers only"),
        "SettingsFollowUp" to listOf("queue", "steer", "while the agent is running"),
        "SettingsArchive" to listOf("archive", "archived", "restore", "unarchive"),
        "SettingsProviderAccounts" to listOf("codex", "claude", "cursor", "opencode", "sign in", "login", "auth"),
        "SettingsEnvironmentNewThreads" to listOf("default workspace", "worktree", "submodules", "default permissions", "access"),
        "SettingsEnvironmentSourceControl" to listOf("git", "branch naming", "pull requests", "co-authors", "agent credits", "default branch", "automatically pull", "worktrees", "clone into host folders", "ghq", "start from remote"),
        "SettingsEnvironmentAgentBehavior" to listOf("response streaming", "preview browser", "browser access"),
        "SettingsEnvironmentMaintenance" to listOf("updates", "provider updates", "restart", "manage environments", "worktree cleanup", "keep recent worktrees", "unused days", "clean up when archived", "uncommitted changes", "keep snapshots"),
        "SettingsHubNodes" to listOf("hub", "devices", "nodes", "machines", "child", "ready", "continue setup"),
        "SettingsGoatBot" to listOf("bot", "home"),
        "SettingsChannels" to listOf("slack", "discord", "telegram", "channels", "oauth", "deep link", "bot", "workspace", "server", "link code", "manifest", "socket mode"),
        "SettingsConnectors" to listOf("connectors", "mcp", "gmail", "google workspace", "github", "notion", "linear", "figma", "apple apps", "oauth", "standing grants", "draft to send"),
        "SettingsDecisionInbox" to listOf("decisions", "questions", "approvals"),
        "SettingsAbout" to listOf("version", "diagnostics", "client storage", "cache", "legal", "privacy", "terms", "open source licenses", "experimental", "transport", "rust", "pen"),
    )

    fun emptyDetail(query: String): String = "No settings match \u201C" + query.trim() + "\u201D."

    fun fold(raw: String): String {
        val stripped = raw.replace(WRAPPING_QUOTES, "")
        val nfc = Normalizer.normalize(stripped, Normalizer.Form.NFC)
        return foldInPlace(nfc).split(WHITESPACE).filter { it.isNotEmpty() }.joinToString(" ")
    }

    fun score(query: String, label: String, keywords: List<String>): Double? {
        val normalized = fold(query)
        if (normalized.isEmpty()) return null
        val tokens = normalized.split(' ')
        val meaningful = tokens.filterNot { it in FILLER }.joinToString(" ")
        val short = (meaningful.ifEmpty { normalized }).length < 4
        val fillerOptional = tokens.any { it !in FILLER }
        var total = 0.0
        var counted = 0
        for (token in tokens) {
            var best = matchToken(token, fold(label), wholeWordsOnly = false)
            for (keyword in keywords) {
                val matched = matchToken(token, fold(keyword), wholeWordsOnly = short)
                if (matched <= 0.0) continue
                val weighted = matched * if (short) 0.8 else 0.6
                if (weighted > best) best = weighted
            }
            if (best <= 0.0) {
                if (fillerOptional && token in FILLER) continue
                return null
            }
            total += best
            counted += 1
        }
        if (counted == 0) return null
        var quality = total / counted
        val foldedLabel = fold(label)
        if (foldedLabel == normalized) quality += 0.5
        else if (tokens.size > 1 && foldedLabel.contains(normalized)) quality += 0.25
        return quality
    }

    fun filter(
        sections: List<SettingsHubSectionRows>,
        query: String,
        goatConnectEnabled: Boolean = false,
    ): List<SettingsHubSectionRows> {
        if (fold(query).isEmpty()) return sections.filter { it.rows.isNotEmpty() }
        return sections.mapNotNull { section ->
            val kept = section.rows.filter { row ->
                score(query, row.label, keywordsFor(row, section.section.title, goatConnectEnabled)) != null
            }
            if (kept.isEmpty()) null else section.copy(rows = kept)
        }
    }

    private fun keywordsFor(row: SettingsHubRow, sectionTitle: String?, goatConnectEnabled: Boolean): List<String> =
        buildList {
            addAll(row.searchTerms)
            if (sectionTitle != null) add(sectionTitle)
            addAll(SETTINGS_SEARCH_TERMS[row.id].orEmpty())
            if (goatConnectEnabled && row.id == "SettingsHubNodes") {
                add("connect")
                add("access")
                add("grant")
                add("revoke")
            }
        }

    private fun foldInPlace(text: String): String {
        val builder = StringBuilder(text.length)
        for (character in text) {
            if (character.code in 0x80..0xFFFF) {
                val folded = foldCharacter(character.toString())
                if (folded.length == 1) builder.append(folded) else builder.append(character)
            } else {
                builder.append(character)
            }
        }
        return builder.toString().lowercase(Locale.ROOT)
    }

    private fun foldCharacter(character: String): String {
        val stripped = Normalizer.normalize(character, Normalizer.Form.NFKD).replace(COMBINING, "")
        return stripped.lowercase(Locale.ROOT)
            .replace("\u03C2", "\u03C3")
            .replace('\u2018', '\'')
            .replace('\u2019', '\'')
    }

    private fun matchToken(token: String, text: String, wholeWordsOnly: Boolean): Double {
        if (token.isEmpty() || text.isEmpty()) return 0.0
        val words = text.split(WORD_SPLIT).filter { it.isNotEmpty() }
        if (words.any { it == token }) return 1.0
        if (wholeWordsOnly) return 0.0
        if (words.any { it.startsWith(token) }) return 0.8
        if (token.length >= 4 && text.contains(token)) return 0.3
        return 0.0
    }

    private fun wrappingQuotes(): Regex {
        val marks = StringBuilder()
        marks.append('"')
        marks.append('\'')
        marks.append(Char(96))
        marks.append('\u201C')
        marks.append('\u201D')
        marks.append('\u2018')
        marks.append('\u2019')
        val body = marks.toString()
        return Regex("^\\s*[" + body + "]+|[" + body + "]+\\s*$")
    }
}
