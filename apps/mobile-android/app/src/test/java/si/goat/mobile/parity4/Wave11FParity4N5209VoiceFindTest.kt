package si.goat.mobile.parity4

import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory

/**
 * Wave 11F parity pass 4 regression tests for N5-209 (voiceinput + conversationfind string resources).
 *
 * (a) Scans all Kotlin files in features/voiceinput and features/conversationfind to fail on hardcoded
 *     user-visible string literals in UI slots (Text, contentDescription, stateDescription,
 *     onClickLabel, label, title, confirmLabel, placeholder, status) or invented English copy.
 * (b) Verifies values/strings_w11f_voice_find.xml exists, uses w11f_voice_/w11f_find_ prefixes, and
 *     every string name defined there exists in all eight RN-translated locale XML files.
 */
class Wave11FParity4N5209VoiceFindTest {

    private val scopedKotlinFiles = listOf(
        "features/conversationfind/ConversationFindBar.kt",
        "features/conversationfind/ConversationFindModels.kt",
        "features/voiceinput/GlobalVoiceInputControl.kt",
        "features/voiceinput/GlobalVoiceInputRegistry.kt",
        "features/voiceinput/VoiceInputBar.kt",
        "features/voiceinput/VoiceInputControls.kt",
        "features/voiceinput/VoiceInputModels.kt",
        "features/voiceinput/VoiceInputViewModel.kt",
    )

    private val requiredLocales = listOf(
        "de",
        "es",
        "fr",
        "ja",
        "ko",
        "pt-rBR",
        "ru",
        "zh",
    )

    /**
     * Explicit allowlist of non-user-visible string literals in UI-named parameters.
     * Key = "<relativePath>::<exact trimmed line>", value = reason why it is not user-visible copy.
     */
    private val allowedUiSlotLines: Map<String, String> = mapOf(
        "features/voiceinput/GlobalVoiceInputControl.kt::label = \"EdgeDictationPillWidth\"," to
            "Compose animateDpAsState animation inspector debug label, never rendered to the user.",
    )

    private val forbiddenInventedCopy = listOf(
        "Dictate into composer",
        "Could not complete voice input.",
        "on remote host",
    )

    private fun androidMainDir(): File {
        val candidates = listOf(
            File("src/main"),
            File("app/src/main"),
            File("apps/mobile-android/app/src/main"),
        )
        return candidates.firstOrNull { it.isDirectory }
            ?: error("Android src/main directory not found from ${File(".").absolutePath}")
    }

    private fun stripComments(source: String): List<String> {
        val result = StringBuilder(source.length)
        var i = 0
        var inBlockComment = false
        var inString = false
        while (i < source.length) {
            val c = source[i]
            val next = source.getOrNull(i + 1)
            when {
                inBlockComment -> {
                    if (c == '*' && next == '/') {
                        inBlockComment = false
                        i += 2
                    } else {
                        if (c == '\n') result.append('\n')
                        i += 1
                    }
                }
                inString -> {
                    result.append(c)
                    if (c == '\\' && next != null) {
                        result.append(next)
                        i += 2
                    } else {
                        if (c == '"') inString = false
                        i += 1
                    }
                }
                c == '/' && next == '*' -> {
                    inBlockComment = true
                    i += 2
                }
                c == '/' && next == '/' -> {
                    while (i < source.length && source[i] != '\n') i += 1
                }
                c == '"' -> {
                    inString = true
                    result.append(c)
                    i += 1
                }
                else -> {
                    result.append(c)
                    i += 1
                }
            }
        }
        return result.toString().lines()
    }

    private fun extractStringLiterals(text: String): List<String> {
        val literals = mutableListOf<String>()
        var i = 0
        while (i < text.length) {
            if (text[i] == '"') {
                val sb = StringBuilder()
                i += 1
                while (i < text.length && text[i] != '"') {
                    if (text[i] == '\\' && i + 1 < text.length) {
                        sb.append(text[i])
                        sb.append(text[i + 1])
                        i += 2
                    } else {
                        sb.append(text[i])
                        i += 1
                    }
                }
                literals += sb.toString()
                i += 1
            } else {
                i += 1
            }
        }
        return literals
    }

    private fun parseStringResourceNames(xmlFile: File): Set<String> {
        val factory = DocumentBuilderFactory.newInstance()
        val doc = factory.newDocumentBuilder().parse(xmlFile)
        val nodes = doc.getElementsByTagName("string")
        val names = linkedSetOf<String>()
        for (idx in 0 until nodes.length) {
            val node = nodes.item(idx)
            val name = node.attributes?.getNamedItem("name")?.nodeValue
            if (!name.isNullOrBlank()) {
                names += name
            }
        }
        return names
    }

    @Test
    fun n5_209_noHardcodedUiStringLiteralsInVoiceAndFindSources() {
        val javaRoot = File(androidMainDir(), "java/si/goat/mobile")
        val uiSlotPattern = Regex(
            """\b(?:text|contentDescription|stateDescription|onClickLabel|label|title|confirmLabel|placeholder|status|collapsedAccessibilityHint|expandedLabelAccessibilityHint|cancelAccessibilityLabel)\s*=""",
        )
        val placeholderConstPattern = Regex(
            """\bval\s+(?:FIND_(?:THREAD_PLACEHOLDER|CHAT_PLACEHOLDER|SEARCH_HISTORY_LABEL)|DRAFT_UNAVAILABLE|ALREADY_ACTIVE|NOT_AVAILABLE|MIC_REQUIRED|BUSY|UNSUPPORTED_LOCALE|PREPARE_FAILED|START_FAILED|FINISH_FAILED|STALE|NO_SPEECH|TRANSCRIBE_FAILED|BACKGROUND|INTERRUPTED)\s*=\s*"""",
        )
        val violations = mutableListOf<String>()

        for (relativePath in scopedKotlinFiles) {
            val file = File(javaRoot, relativePath)
            assertTrue("Missing scoped Kotlin file: $relativePath", file.isFile)
            val lines = stripComments(file.readText())

            var inTextCall = false
            var textParenDepth = 0
            var inUiSlotMultiline = false

            lines.forEachIndexed { idx, rawLine ->
                val lineNo = idx + 1
                val trimmed = rawLine.trim()
                val allowKey = "$relativePath::$trimmed"

                for (invented in forbiddenInventedCopy) {
                    if (rawLine.contains("\"$invented\"")) {
                        violations += "$relativePath:$lineNo contains invented copy \"$invented\""
                    }
                }

                if (placeholderConstPattern.containsMatchIn(rawLine)) {
                    violations += "$relativePath:$lineNo hardcodes find placeholder/history constant as String literal: $trimmed"
                }

                if (allowedUiSlotLines.containsKey(allowKey)) {
                    inUiSlotMultiline = false
                    return@forEachIndexed
                }

                val literals = extractStringLiterals(rawLine)
                val nonPunctuationLiterals = literals.filter { lit -> lit.any { it.isLetter() } }

                if (rawLine.contains("Text(")) {
                    inTextCall = true
                    textParenDepth = 0
                }

                val startsUiSlot = uiSlotPattern.containsMatchIn(rawLine)
                if (startsUiSlot) {
                    if (nonPunctuationLiterals.isNotEmpty()) {
                        violations += "$relativePath:$lineNo UI slot uses hardcoded literal $nonPunctuationLiterals: $trimmed"
                    }
                    inUiSlotMultiline = !trimmed.endsWith(",") && !trimmed.endsWith(")") && !trimmed.endsWith("}")
                } else if (inUiSlotMultiline) {
                    if (nonPunctuationLiterals.isNotEmpty()) {
                        violations += "$relativePath:$lineNo multiline UI slot uses hardcoded literal $nonPunctuationLiterals: $trimmed"
                    }
                    if (trimmed.endsWith(",") || trimmed.endsWith(")") || trimmed.endsWith("}")) {
                        inUiSlotMultiline = false
                    }
                }

                if (inTextCall) {
                    if (!startsUiSlot && !inUiSlotMultiline && nonPunctuationLiterals.isNotEmpty()) {
                        violations += "$relativePath:$lineNo Text(...) call contains hardcoded literal $nonPunctuationLiterals: $trimmed"
                    }
                    for (ch in rawLine) {
                        if (ch == '(') textParenDepth += 1
                        else if (ch == ')') textParenDepth -= 1
                    }
                    if (textParenDepth <= 0) {
                        inTextCall = false
                        textParenDepth = 0
                    }
                }
            }
        }

        assertTrue(
            "Found hardcoded UI string literals in voiceinput/conversationfind:\n" +
                violations.joinToString("\n"),
            violations.isEmpty(),
        )
    }

    @Test
    fun n5_209_voiceFindStringResourcesExistInAllEightLocales() {
        val resDir = File(androidMainDir(), "res")
        val stem = "strings_w11f_voice_find.xml"
        val baseXml = File(resDir, "values/$stem")
        assertTrue("Missing base string resource file: ${baseXml.path}", baseXml.isFile)

        val baseNames = parseStringResourceNames(baseXml)
        assertTrue("Expected at least one string in ${baseXml.path}", baseNames.isNotEmpty())

        val badPrefixes = baseNames.filterNot { it.startsWith("w11f_voice_") || it.startsWith("w11f_find_") }
        assertTrue(
            "All resource names in $stem must start with w11f_voice_ or w11f_find_, found: $badPrefixes",
            badPrefixes.isEmpty(),
        )

        val missingByLocale = mutableListOf<String>()
        for (locale in requiredLocales) {
            val localeXml = File(resDir, "values-$locale/$stem")
            if (!localeXml.isFile) {
                missingByLocale += "values-$locale/$stem (file missing)"
                continue
            }
            val localeNames = parseStringResourceNames(localeXml)
            val missing = baseNames - localeNames
            if (missing.isNotEmpty()) {
                missingByLocale += "values-$locale/$stem missing: $missing"
            }
        }

        assertTrue(
            "Missing translations in locale XMLs for $stem:\n" + missingByLocale.joinToString("\n"),
            missingByLocale.isEmpty(),
        )

        val enOnlyXml = File(resDir, "values/strings_w11f_voice_find_en_only.xml")
        assertTrue("Missing English-only RN resource file: ${enOnlyXml.path}", enOnlyXml.isFile)
        val enOnlyNames = parseStringResourceNames(enOnlyXml)
        val badEnOnlyPrefixes = enOnlyNames.filterNot { it.startsWith("w11f_voice_") || it.startsWith("w11f_find_") }
        assertTrue(
            "All resource names in strings_w11f_voice_find_en_only.xml must start with w11f_voice_ or w11f_find_, found: $badEnOnlyPrefixes",
            badEnOnlyPrefixes.isEmpty(),
        )

        val allDefined = baseNames + enOnlyNames
        val javaRoot = File(androidMainDir(), "java/si/goat/mobile")
        val refRegex = Regex("""R\.string\.(w11f_[a-z0-9_]+)""")
        val missingRefs = mutableListOf<String>()
        for (relativePath in scopedKotlinFiles) {
            val source = File(javaRoot, relativePath).readText()
            for (match in refRegex.findAll(source)) {
                val refName = match.groupValues[1]
                if (refName !in allDefined) {
                    missingRefs += "$relativePath references undefined R.string.$refName"
                }
            }
        }
        assertTrue(
            "Found undefined R.string references:\n" + missingRefs.joinToString("\n"),
            missingRefs.isEmpty(),
        )
    }
}
