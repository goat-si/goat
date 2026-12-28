package si.goat.mobile.features.settings

import java.text.Normalizer
import java.util.Locale
import si.goat.mobile.core.i18n.FormerKoreanWords
import si.goat.mobile.features.settings.pages.section

/**
 * Settings search. Fold ports paletteSearch.ts foldSearchQuery.
 * A page is found by its name on the screen, by its English name and by the former words of the app.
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
        "SettingsProviderAccounts" to listOf("codex", "claude", "opencode", "omo", "sign in", "login", "auth"),
        "SettingsEnvironmentNewThreads" to listOf("default workspace", "worktree", "submodules", "default permissions", "access"),
        "SettingsEnvironmentSourceControl" to listOf("git", "github", "branch naming", "pull requests", "co-authors", "agent credits", "default branch", "automatically pull", "worktrees", "clone into host folders", "ghq", "start from remote"),
        "SettingsEnvironmentAgentBehavior" to listOf("response streaming", "preview browser", "browser access"),
        "SettingsEnvironmentMaintenance" to listOf("updates", "provider updates", "restart", "manage environments", "worktree cleanup", "keep recent worktrees", "unused days", "clean up when archived", "uncommitted changes", "keep snapshots"),
        "SettingsHubNodes" to listOf("hub", "devices", "nodes", "machines", "child", "ready", "continue setup"),
        "SettingsGoatBot" to listOf("bot", "home"),
        "SettingsChannels" to listOf("slack", "discord", "telegram", "channels", "oauth", "deep link", "bot", "workspace", "server", "link code", "manifest", "socket mode"),
        "SettingsConnectors" to listOf("connectors", "mcp", "gmail", "google workspace", "notion", "linear", "figma", "apple apps", "oauth", "standing grants", "draft to send"),
        "SettingsAgentApprovals" to listOf("approvals", "agent approvals", "leases", "grants", "standing grants", "revoke", "receipts", "undo", "permissions"),
        "SettingsDecisionInbox" to listOf("decisions", "questions", "approvals"),
        "SettingsAbout" to listOf("version", "diagnostics", "client storage", "cache", "legal", "privacy", "terms", "open source licenses", "experimental", "transport", "rust", "pen"),
    )

    /** The Korean words iOS finds these pages by as well (SettingsHubModel.swift). */
    private val KOREAN_SEARCH_TERMS: Map<String, List<String>> = mapOf(
        "SettingsAccount" to listOf("계정", "로그인", "로그아웃"),
        "SettingsEnvironments" to listOf("연결된 호스트", "기기", "컴퓨터", "페어링"),
        "SettingsNotifications" to listOf("알림", "푸시"),
        "SettingsAppearance" to listOf("모양", "테마", "다크", "라이트", "글꼴", "크기"),
        "SettingsKeyboard" to listOf("키보드"),
        "SettingsLanguage" to listOf("언어", "한국어"),
        "SettingsMicrophone" to listOf("마이크", "음성"),
        "SettingsThreads" to listOf("스레드 동작", "스누즈"),
        "SettingsArchive" to listOf("보관"),
        "SettingsAgentApprovals" to listOf("에이전트 승인", "승인", "권한", "철회", "허용"),
    )

    fun emptyDetail(query: String): String = "No settings match \u201C" + query.trim() + "\u201D."

    fun fold(raw: String): String {
        val stripped = raw.replace(WRAPPING_QUOTES, "")
        val nfc = Normalizer.normalize(stripped, Normalizer.Form.NFC)
        return foldInPlace(nfc).split(WHITESPACE).filter { it.isNotEmpty() }.joinToString(" ")
    }

    fun score(query: String, label: String, keywords: List<String>): Double? = score(query, listOf(label), keywords)

    /** [labels] are the names of one page. */
    private fun score(query: String, labels: List<String>, keywords: List<String>): Double? {
        val foldedLabels = labels.map(::fold)
        val normalized = fold(query)
        if (normalized.isEmpty()) return null
        // The dot of "Memory · Mac" is no word to look for.
        val tokens = normalized.split(' ').filter { token -> token.any(Char::isLetterOrDigit) }
        val meaningful = tokens.filterNot { it in FILLER }.joinToString(" ")
        // A Korean, Chinese or Japanese word says as much in two characters as an English one in five.
        val short = (meaningful.ifEmpty { normalized }).let { it.length < 4 && !hasUnspacedScript(it) }
        val fillerOptional = tokens.any { it !in FILLER }
        var total = 0.0
        var counted = 0
        for (token in tokens) {
            var best = foldedLabels.maxOf { matchToken(token, it, wholeWordsOnly = false) }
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
        if (normalized in foldedLabels) quality += 0.5
        else if (tokens.size > 1 && foldedLabels.any { it.contains(normalized) }) quality += 0.25
        return quality
    }

    /** [nameOnScreen] turns the English name of a page or section into the one that is shown. */
    fun filter(
        sections: List<SettingsHubSectionRows>,
        query: String,
        goatConnectEnabled: Boolean = false,
        nameOnScreen: (String) -> String = { it },
    ): List<SettingsHubSectionRows> {
        if (fold(query).isEmpty()) return sections.filter { it.rows.isNotEmpty() }
        val queries = listOfNotNull(query, FormerKoreanWords.inCurrentWords(query))
        return sections.mapNotNull { section ->
            val title = section.section.title
            val titles = listOfNotNull(title, title?.let(nameOnScreen)).distinct()
            val kept = section.rows.filter { row ->
                val names = listOf(row.label, nameOnScreen(row.label)).distinct()
                val keywords = titles + keywordsFor(row, goatConnectEnabled)
                queries.any { score(it, names, keywords) != null }
            }
            if (kept.isEmpty()) null else section.copy(rows = kept)
        }
    }

    private fun keywordsFor(row: SettingsHubRow, goatConnectEnabled: Boolean): List<String> =
        buildList {
            addAll(row.searchTerms)
            addAll(SETTINGS_SEARCH_TERMS[row.id].orEmpty())
            addAll(KOREAN_SEARCH_TERMS[row.id].orEmpty())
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
        if ((token.length >= 4 || hasUnspacedScript(token)) && text.contains(token)) return 0.3
        return 0.0
    }

    /** Chinese and Japanese put no spaces between words, and Korean joins them often, so there a word starts anywhere. */
    private fun hasUnspacedScript(text: String): Boolean = text.any {
        when (Character.UnicodeScript.of(it.code)) {
            Character.UnicodeScript.HAN, Character.UnicodeScript.HANGUL, Character.UnicodeScript.HIRAGANA, Character.UnicodeScript.KATAKANA -> true
            else -> false
        }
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
