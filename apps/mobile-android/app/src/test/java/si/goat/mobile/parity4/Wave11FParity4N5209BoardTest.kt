package si.goat.mobile.parity4

import java.io.File
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * N5-209 regression & resource completeness test for Wave 11F Thread Board:
 * (a) Scans every Kotlin source in features/threadboard/ and fails on any hardcoded UI string literal
 *     (outside an explicit, documented allowlist of non-UI protocol codes, LazyColumn keys, and RN-unlocalized tokens).
 * (b) Verifies values/strings_w11f_board.xml exists, all names start with w11f_board_, and every name
 *     is present in all 8 localized values-<locale>/strings_w11f_board.xml files.
 */
class Wave11FParity4N5209BoardTest {

    private val boardFiles = listOf(
        "ThreadBoardModels.kt",
        "ThreadBoardViewModel.kt",
        "ThreadBoardScreen.kt",
        "ThreadBoardOverview.kt",
        "ThreadBoardHandoff.kt",
    )

    private val locales = listOf("de", "es", "fr", "ja", "ko", "pt-rBR", "ru", "zh")

    /**
     * Explicit allowlist of exact string literals permitted in features/threads/board Kotlin sources, with a reason per entry.
     */
    private val allowedLiterals: Map<String, String> = mapOf(
        // Empty string defaults and fallback args
        "" to "empty string default / empty interpolation arg",
        // Protocol / RPC error codes & wire identifiers (not UI copy)
        "plan_conflict" to "host RPC refusal code (BOARD_PLAN_CONFLICT_CODE)",
        "forbidden" to "host RPC refusal code in boardResolveErrorMessage",
        "unavailable" to "client/host RPC refusal code",
        "all" to "board channel protocol identifier (BOARD_CHANNEL_ALL)",
        "main" to "board channel protocol identifier (BOARD_CHANNEL_MAIN)",
        "goat2-remote:" to "remote machine thread id wire prefix (REMOTE_MACHINE_ID_PREFIX)",
        "remote_outdated" to "remote board refusal code (BOARD_ERROR_REMOTE_OUTDATED)",
        "not_available" to "remote board refusal code (BOARD_ERROR_NOT_AVAILABLE)",
        "conflicting_machine" to "remote board refusal code (BOARD_CONFLICTING_MACHINE_CODE)",
        // URI percent-encoding & wake regex constants
        "0123456789ABCDEF" to "hex digit table for encodeUriComponent",
        ":" to "remote thread id separator in encodeRemoteMachineThreadId",
        """^\[board wake\] (?:Board (\S+) has event |Your board\.wait on board (\S+) has )""" to
            "host system board wake prefix regex (BOARD_WAKE_ID)",
        // LazyColumn item keys in ThreadBoardScreen.kt
        "overview" to "LazyColumn item key",
        "needs-you" to "LazyColumn item key",
        "channels" to "LazyColumn item key",
        "activity-head" to "LazyColumn item key",
        "activity-foot" to "LazyColumn item key",
        // Non-localized typographic separators, prefixes & RN protocol handles/tokens
        " · " to "typographic middot separator matching RN threadBoardEntry.ts:63",
        "@owner" to "RN boardPresentation.ts:89 literal handle (not localized in RN)",
        "@" to "handle/host prefix",
        "@\$it" to "host name token prefix matching RN MobileBoardOverview.tsx:80,136",
        "#" to "channel/sequence token prefix matching RN MobileBoardOverview.tsx:65",
        "#\$it" to "channel token prefix matching RN MobileBoardOverview.tsx:79,137",
        "#\$seq" to "sequence label token matching RN seqLabel (boardPresentation.ts:71)",
        "#\$name" to "channel token prefix matching RN MobileBoardTimeline.tsx:94",
        "#\$channel" to "channel token prefix matching RN MobileBoardTimeline.tsx:94",
        "r#" to "last-read sequence prefix matching RN MobileBoardOverview.tsx:138",
        "\$base \$it" to "localized Outcomes heading + count matching RN MobileBoardHandoff.tsx:90",
        // Client-layer fallback error strings matching RN useMobileBoard.ts:372,375 (unlocalized in RN, not in en.json)
        "Board is unavailable." to
            "RN useMobileBoard.ts:372 unlocalized client refusal message (not in en.json, wrapped in Wave11FText.Raw)",
        "The thread and board must be on the same machine." to
            "RN useMobileBoard.ts:375 unlocalized client refusal message (not in en.json, wrapped in Wave11FText.Raw)",
    )

    private val uiSlotPatterns = listOf(
        Regex("""\b(?:Text|BoardText|BoardSectionLabel|BoardTextButton)\s*\("""),
        Regex("""\bcontentDescription\s*="""),
        Regex("""\bstateDescription\s*="""),
        Regex("""\bplaceholder\s*="""),
        Regex("""\blabel\s*="""),
        Regex("""\bdescription\s*="""),
        Regex("""\bonClickLabel\s*="""),
    )

    /** Lazy list identities (item(key = "..."), items(..., key = { "..." })); nobody sees them. */
    private val lazyListKeyRegex = Regex("""\bkey\s*=\s*(?:\{\s*)?"(?:\\.|[^"\\])*"""")
    private val stringLiteralRegex = Regex("\"(?:\\\\.|[^\"\\\\])*\"")
    private val tripleQuoteRegex = Regex("\"\"\"(.*?)\"\"\"")
    private val stringResourceNameRegex = Regex("<string\\s+name=\"([^\"]+)\"")

    @Test
    fun n5_209_noHardcodedUiStringsInThreadBoardSources() {
        val dir = File(androidMainRoot(), "java/si/goat/mobile/features/threads/board")
        assertTrue("thread board source directory not found: ${dir.absolutePath}", dir.isDirectory)

        val violations = mutableListOf<String>()
        for (name in boardFiles) {
            val file = File(dir, name)
            assertTrue("missing source file: ${file.absolutePath}", file.isFile)
            var inBlockComment = false
            file.readLines().forEachIndexed { idx, rawLine ->
                val lineNumber = idx + 1
                val trimmed = rawLine.trim()
                if (inBlockComment) {
                    if (trimmed.contains("*/")) inBlockComment = false
                    return@forEachIndexed
                }
                if (trimmed.startsWith("/*")) {
                    if (!trimmed.contains("*/")) inBlockComment = true
                    return@forEachIndexed
                }
                if (trimmed.startsWith("//") || trimmed.startsWith("*")) return@forEachIndexed

                val code = rawLine.substringBefore("//").replace(lazyListKeyRegex, "")
                val literals = extractStringLiterals(code)
                if (literals.isEmpty()) return@forEachIndexed

                val isUiSlot = uiSlotPatterns.any { it.containsMatchIn(code) }
                for (literal in literals) {
                    if (allowedLiterals.containsKey(literal)) continue
                    val reason = if (isUiSlot) "UI slot literal" else "unallowlisted literal"
                    violations += "$name:$lineNumber ($reason): \"$literal\""
                }
            }
        }

        assertTrue(
            "Found hardcoded strings in features/threads/board:\n" + violations.joinToString("\n"),
            violations.isEmpty(),
        )
    }

    @Test
    fun n5_209_boardStringResourcesPresentInBaseAndAllEightLocales() {
        val resDir = File(androidMainRoot(), "res")
        val baseFile = File(resDir, "values/strings_w11f_board.xml")
        assertTrue("missing base resource file: ${baseFile.absolutePath}", baseFile.isFile)

        val baseNames = parseStringNames(baseFile)
        assertTrue("values/strings_w11f_board.xml must define at least one string", baseNames.isNotEmpty())

        val badPrefix = baseNames.filterNot { it.startsWith("w11f_board_") }
        assertTrue("all resource names must start with w11f_board_, found: $badPrefix", badPrefix.isEmpty())

        val missingByLocale = mutableListOf<String>()
        for (locale in locales) {
            val localeFile = File(resDir, "values-$locale/strings_w11f_board.xml")
            if (!localeFile.isFile) {
                missingByLocale += "values-$locale/strings_w11f_board.xml (file missing)"
                continue
            }
            val localeNames = parseStringNames(localeFile)
            val missing = baseNames - localeNames
            if (missing.isNotEmpty()) {
                missingByLocale += "values-$locale: missing ${missing.sorted()}"
            }
        }

        assertFalse(
            "Missing localized board strings:\n" + missingByLocale.joinToString("\n"),
            missingByLocale.isNotEmpty(),
        )
    }

    private fun extractStringLiterals(line: String): List<String> {
        val found = mutableListOf<String>()
        var remaining = line
        tripleQuoteRegex.findAll(remaining).forEach { match ->
            found += match.groupValues[1]
        }
        remaining = tripleQuoteRegex.replace(remaining, "")
        stringLiteralRegex.findAll(remaining).forEach { match ->
            val raw = match.value
            found += raw.substring(1, raw.length - 1)
        }
        return found
    }

    private fun parseStringNames(xmlFile: File): Set<String> =
        stringResourceNameRegex.findAll(xmlFile.readText()).map { it.groupValues[1] }.toSet()

    private fun androidMainRoot(): File {
        val candidates = listOf(
            File("src/main"),
            File("app/src/main"),
            File("apps/mobile-android/app/src/main"),
        )
        return candidates.firstOrNull { it.isDirectory }
            ?: error("Android src/main not found from " + File(".").absolutePath)
    }
}
