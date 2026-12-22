package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.w3c.dom.Element
import java.io.File
import javax.xml.XMLConstants
import javax.xml.parsers.DocumentBuilderFactory

class Wave8FLocalizationCompletenessTest {

    companion object {
        private val REQUIRED_LOCALE_DIRS: List<String> = listOf(
            "values",
            "values-de",
            "values-es",
            "values-fr",
            "values-ja",
            "values-ko",
            "values-pt-rBR",
            "values-ru",
            "values-zh",
        )

        private val BASELINE_KEYS: Map<String, String> = linkedMapOf(
            "tab_bots" to "Bots",
            "tab_threads" to "Threads",
            "tab_inbox" to "Inbox",
            "tab_library" to "Library",
            "action_new_thread" to "New thread",
            "action_pair_machine" to "Pair machine",
            "action_open_account" to "Account and connections",
            "action_back" to "Back",
        )

        private val REQUIRED_DOMAIN_PREFIXES: List<String> = listOf(
            "tab_",
            "threads_",
            "bots_",
            "inbox_",
            "library_",
            "pairing_",
            "composer_",
            "model_",
            "usage_",
            "diff_",
            "files_",
            "terminal_",
            "pr_",
            "gitwrite_",
            "notes_",
            "memory_",
            "media_studio_",
            "settings_",
            "machines_",
            "fleet_",
            "notifications_",
            "diagnostics_",
            "action_",
            "common_",
            "error_",
        )

        private val VALID_ANDROID_KEY_REGEX = Regex("^[a-z][a-z0-9_]*$")
        private val RN_TEMPLATE_LEAK_REGEX = Regex("\\{[A-Za-z0-9_#]+\\}")
    }

    private data class ParsedCatalog(
        val localeDir: String,
        val orderedKeys: List<String>,
        val entries: LinkedHashMap<String, String>,
        val duplicateKeys: List<String>,
    )

    private fun resolveResDir(): File {
        val candidates = listOf(
            File("src/main/res"),
            File("app/src/main/res"),
            File("apps/mobile-android/app/src/main/res"),
        )
        return candidates.firstOrNull { it.isDirectory }
            ?: error("Could not locate Android res directory from user.dir=${System.getProperty("user.dir")}")
    }

    private fun parseStringsXml(resDir: File, localeDir: String): ParsedCatalog {
        val file = File(resDir, "$localeDir/strings.xml")
        assertTrue("Missing strings.xml for $localeDir at ${file.path}", file.isFile)

        val factory = DocumentBuilderFactory.newInstance().apply {
            setFeature(XMLConstants.FEATURE_SECURE_PROCESSING, true)
            setFeature("http://apache.org/xml/features/disallow-doctype-decl", true)
            isExpandEntityReferences = false
        }
        val doc = factory.newDocumentBuilder().parse(file)
        val root = doc.documentElement
        assertEquals("$localeDir/strings.xml root must be <resources>", "resources", root.tagName)

        val nodes = root.getElementsByTagName("string")
        val orderedKeys = ArrayList<String>(nodes.length)
        val entries = LinkedHashMap<String, String>()
        val duplicates = mutableListOf<String>()

        for (i in 0 until nodes.length) {
            val element = nodes.item(i) as Element
            val name = element.getAttribute("name")
            assertTrue(
                "$localeDir/strings.xml has invalid Android key '$name'",
                VALID_ANDROID_KEY_REGEX.matches(name),
            )
            orderedKeys.add(name)
            if (entries.containsKey(name)) {
                duplicates.add(name)
            }
            entries[name] = element.textContent
        }

        return ParsedCatalog(
            localeDir = localeDir,
            orderedKeys = orderedKeys,
            entries = entries,
            duplicateKeys = duplicates,
        )
    }

    private fun parseAllStringsInLocale(resDir: File, localeDir: String): ParsedCatalog {
        val dir = File(resDir, localeDir)
        assertTrue("Missing locale directory $localeDir at ${dir.path}", dir.isDirectory)
        val xmlFiles = dir.listFiles { f -> f.isFile && f.extension == "xml" }?.sortedBy { it.name }.orEmpty()
        assertTrue("No XML files found in $localeDir", xmlFiles.isNotEmpty())

        val factory = DocumentBuilderFactory.newInstance().apply {
            setFeature(XMLConstants.FEATURE_SECURE_PROCESSING, true)
            setFeature("http://apache.org/xml/features/disallow-doctype-decl", true)
            isExpandEntityReferences = false
        }
        val builder = factory.newDocumentBuilder()

        val orderedKeys = mutableListOf<String>()
        val entries = LinkedHashMap<String, String>()
        val duplicates = mutableListOf<String>()

        for (file in xmlFiles) {
            val doc = builder.parse(file)
            val root = doc.documentElement
            if (root.tagName != "resources") continue
            val nodes = root.getElementsByTagName("string")
            for (i in 0 until nodes.length) {
                val element = nodes.item(i) as Element
                if (element.getAttribute("translatable") == "false") continue
                val name = element.getAttribute("name")
                assertTrue(
                    "$localeDir/${file.name} has invalid Android key '$name'",
                    VALID_ANDROID_KEY_REGEX.matches(name),
                )
                orderedKeys.add(name)
                if (entries.containsKey(name)) {
                    duplicates.add("$name (${file.name})")
                }
                entries[name] = element.textContent
            }
        }

        return ParsedCatalog(
            localeDir = localeDir,
            orderedKeys = orderedKeys,
            entries = entries,
            duplicateKeys = duplicates,
        )
    }

    private data class FormatSpecParseResult(
        val specifiers: List<String>,
        val invalidTokens: List<String>,
    )

    /// Parses Android positional format specifiers (`%1$s`, `%2$d`, etc.), skipping `%%`.
    /// Flags non-positional `%s`/`%d` or iOS `%@`/`%lld` leaks as invalid tokens.
    private fun parseAndroidFormatSpecifiers(value: String): FormatSpecParseResult {
        val specifiers = mutableListOf<String>()
        val invalidTokens = mutableListOf<String>()
        var i = 0
        while (i < value.length) {
            if (value[i] == '%') {
                if (i + 1 < value.length && value[i + 1] == '%') {
                    i += 2
                    continue
                }
                val start = i
                i += 1
                val digits = StringBuilder()
                while (i < value.length && value[i].isDigit()) {
                    digits.append(value[i])
                    i += 1
                }
                if (digits.isNotEmpty() && i < value.length && value[i] == '$') {
                    i += 1
                    if (i < value.length && (value[i] == 's' || value[i] == 'd')) {
                        specifiers.add("%${digits}\$${value[i]}")
                        i += 1
                        continue
                    }
                }
                val end = minOf(i + 2, value.length)
                invalidTokens.add(value.substring(start, end))
                if (i < value.length) i += 1
            } else {
                i += 1
            }
        }
        return FormatSpecParseResult(specifiers, invalidTokens)
    }

    private fun hasUnescapedAndroidCharacter(rawText: String): String? {
        if (rawText.startsWith("\"") && rawText.endsWith("\"") && rawText.length >= 2) {
            return null
        }
        if (rawText.startsWith("@") || rawText.startsWith("?")) {
            return "unescaped leading '${rawText.first()}'"
        }
        var escaped = false
        for (ch in rawText) {
            if (escaped) {
                escaped = false
                continue
            }
            if (ch == '\\') {
                escaped = true
                continue
            }
            if (ch == '\'' || ch == '"') {
                return "unescaped quote ($ch)"
            }
        }
        if (escaped) {
            return "dangling trailing backslash"
        }
        return null
    }

    @Test
    fun allNineLocaleStringsXmlFilesExistAndParseCleanly() {
        val resDir = resolveResDir()
        val catalogs = REQUIRED_LOCALE_DIRS.map { parseStringsXml(resDir, it) }
        val defaultCatalog = catalogs.first()
        assertTrue(
            "Expected comprehensive Wave 8F catalog (>= 180 keys), found ${defaultCatalog.entries.size}",
            defaultCatalog.entries.size >= 180,
        )
        for (catalog in catalogs) {
            assertTrue(
                "${catalog.localeDir}/strings.xml contains duplicate keys: ${catalog.duplicateKeys}",
                catalog.duplicateKeys.isEmpty(),
            )
        }
    }

    @Test
    fun originalBaselineKeysArePreservedIntact() {
        val resDir = resolveResDir()
        val defaultCatalog = parseStringsXml(resDir, "values")
        for ((key, expectedValue) in BASELINE_KEYS) {
            assertEquals(
                "Original baseline key '$key' must be preserved verbatim in values/strings.xml",
                expectedValue,
                defaultCatalog.entries[key],
            )
        }
    }

    @Test
    fun zeroMissingExtraOrEmptyKeysAcrossAllNineLocales() {
        val resDir = resolveResDir()
        val defaultCatalog = parseStringsXml(resDir, "values")
        val defaultKeys = defaultCatalog.entries.keys

        for (localeDir in REQUIRED_LOCALE_DIRS) {
            val catalog = parseStringsXml(resDir, localeDir)
            val missing = defaultKeys - catalog.entries.keys
            val extra = catalog.entries.keys - defaultKeys
            assertTrue("$localeDir/strings.xml missing keys: $missing", missing.isEmpty())
            assertTrue("$localeDir/strings.xml extra keys: $extra", extra.isEmpty())

            for ((key, value) in catalog.entries) {
                assertFalse(
                    "$localeDir/strings.xml key '$key' has empty/blank value",
                    value.trim().isEmpty(),
                )
                assertFalse(
                    "$localeDir/strings.xml key '$key' leaked RN template placeholder: $value",
                    RN_TEMPLATE_LEAK_REGEX.containsMatchIn(value),
                )
                val escapeIssue = hasUnescapedAndroidCharacter(value)
                assertEquals(
                    "$localeDir/strings.xml key '$key' has AAPT2 escaping issue in '$value'",
                    null,
                    escapeIssue,
                )
            }
        }
    }

    @Test
    fun positionalFormatSpecifiersMatchAcrossAllNineLocales() {
        val resDir = resolveResDir()
        val defaultCatalog = parseStringsXml(resDir, "values")
        val allCatalogs = REQUIRED_LOCALE_DIRS.associateWith { parseStringsXml(resDir, it) }

        var stringSpecCount = 0
        var intSpecCount = 0
        var multiSpecCount = 0

        for ((key, enValue) in defaultCatalog.entries) {
            val enParsed = parseAndroidFormatSpecifiers(enValue)
            assertTrue(
                "values/strings.xml key '$key' has invalid format tokens ${enParsed.invalidTokens} in '$enValue'",
                enParsed.invalidTokens.isEmpty(),
            )
            if (enParsed.specifiers.any { it.endsWith("\$s") }) stringSpecCount += 1
            if (enParsed.specifiers.any { it.endsWith("\$d") }) intSpecCount += 1
            if (enParsed.specifiers.size >= 2) multiSpecCount += 1

            val expectedSorted = enParsed.specifiers.sorted()
            for ((localeDir, catalog) in allCatalogs) {
                val value = catalog.entries.getValue(key)
                val parsed = parseAndroidFormatSpecifiers(value)
                assertTrue(
                    "$localeDir/strings.xml key '$key' has invalid format tokens ${parsed.invalidTokens} in '$value'",
                    parsed.invalidTokens.isEmpty(),
                )
                assertEquals(
                    "$localeDir/strings.xml key '$key' format specifiers ${parsed.specifiers} != $expectedSorted",
                    expectedSorted,
                    parsed.specifiers.sorted(),
                )
            }
        }

        assertTrue("Expected %1\$s string format entries", stringSpecCount > 0)
        assertTrue("Expected %1\$d integer format entries", intSpecCount > 0)
        assertTrue("Expected multi-argument positional entries", multiSpecCount > 0)
    }

    @Test
    fun allRequiredNativeMobileDomainsAreCovered() {
        val resDir = resolveResDir()
        val defaultKeys = parseStringsXml(resDir, "values").entries.keys
        for (prefix in REQUIRED_DOMAIN_PREFIXES) {
            assertTrue(
                "values/strings.xml missing domain coverage for prefix '$prefix'",
                defaultKeys.any { it.startsWith(prefix) },
            )
        }
    }

    @Test
    fun crossPlatformKeyAndFormatSignatureParityWithIosXcstrings() {
        val resDir = resolveResDir()
        val androidDefault = parseStringsXml(resDir, "values")
        val iosCatalogFile = resDir.canonicalFile
            .parentFile // main
            .parentFile // src
            .parentFile // app
            .parentFile // mobile-android
            .parentFile // apps
            .resolve("mobile-ios/Resources/Localizable.xcstrings")
        assertTrue(
            "Expected sibling iOS Localizable.xcstrings at ${iosCatalogFile.path}",
            iosCatalogFile.isFile,
        )

        val root = MinimalJsonParser(iosCatalogFile.readText(Charsets.UTF_8)).parseObject()
        @Suppress("UNCHECKED_CAST")
        val stringsObj = root["strings"] as Map<String, Any?>
        // iOS keeps every string in this one catalog; Android keeps newer areas in their own files, so iOS has more keys.
        assertEquals(
            "Every shared key in Android values/strings.xml must be in iOS Localizable.xcstrings",
            emptySet<String>(),
            androidDefault.entries.keys - stringsObj.keys,
        )

        val iosSpecRegex = Regex("%(?:\\d+\\\$)?(@|lld)")
        for ((key, androidEn) in androidDefault.entries) {
            @Suppress("UNCHECKED_CAST")
            val entry = stringsObj[key] as Map<String, Any?>
            @Suppress("UNCHECKED_CAST")
            val localizations = entry["localizations"] as Map<String, Any?>
            @Suppress("UNCHECKED_CAST")
            val enLoc = localizations["en"] as Map<String, Any?>
            @Suppress("UNCHECKED_CAST")
            val stringUnit = enLoc["stringUnit"] as Map<String, Any?>
            val iosEn = stringUnit["value"] as String

            val androidTypes = parseAndroidFormatSpecifiers(androidEn).specifiers
                .map { if (it.endsWith("\$s")) "s" else "d" }
                .sorted()
            val iosTypes = iosSpecRegex.findAll(iosEn.replace("%%", ""))
                .map { if (it.groupValues[1] == "@") "s" else "d" }
                .toList()
                .sorted()

            assertEquals(
                "Cross-platform format signature mismatch for '$key': Android=$androidTypes iOS=$iosTypes",
                androidTypes,
                iosTypes,
            )
        }
    }

    @Test
    fun allNineLocalesHaveFullStringResourceParityAcrossAllXmlFiles() {
        val resDir = resolveResDir()
        val defaultCatalog = parseAllStringsInLocale(resDir, "values")
        assertTrue(
            "Expected full Android catalog (>= 2076 translatable keys), found ${defaultCatalog.entries.size}",
            defaultCatalog.entries.size >= 2076,
        )
        assertTrue(
            "values/ contains duplicate keys across XML files: ${defaultCatalog.duplicateKeys}",
            defaultCatalog.duplicateKeys.isEmpty(),
        )

        val defaultKeys = defaultCatalog.entries.keys
        val failures = mutableListOf<String>()

        for (localeDir in REQUIRED_LOCALE_DIRS) {
            val catalog = parseAllStringsInLocale(resDir, localeDir)
            if (catalog.duplicateKeys.isNotEmpty()) {
                failures += "$localeDir duplicate keys: ${catalog.duplicateKeys.take(10)}"
            }
            val missing = defaultKeys - catalog.entries.keys
            val extra = catalog.entries.keys - defaultKeys
            if (missing.isNotEmpty()) {
                failures += "$localeDir missing ${missing.size} keys (sample: ${missing.sorted().take(10)})"
            }
            if (extra.isNotEmpty()) {
                failures += "$localeDir extra ${extra.size} keys (sample: ${extra.sorted().take(10)})"
            }
            for ((key, value) in catalog.entries) {
                if (value.trim().isEmpty()) {
                    failures += "$localeDir key '$key' has empty/blank value"
                }
                val escapeIssue = hasUnescapedAndroidCharacter(value)
                if (escapeIssue != null) {
                    failures += "$localeDir key '$key' has AAPT2 escaping issue ($escapeIssue) in '$value'"
                }
            }
        }

        assertTrue(
            "Full 9-locale string parity failures:\n${failures.joinToString("\n")}",
            failures.isEmpty(),
        )
    }

    @Test
    fun allNineLocalesHaveMatchingFormatSpecifiersAcrossAllXmlFiles() {
        val resDir = resolveResDir()
        val defaultCatalog = parseAllStringsInLocale(resDir, "values")
        val allCatalogs = REQUIRED_LOCALE_DIRS.associateWith { parseAllStringsInLocale(resDir, it) }
        val failures = mutableListOf<String>()

        for ((key, enValue) in defaultCatalog.entries) {
            val enParsed = parseAndroidFormatSpecifiers(enValue)
            if (enParsed.invalidTokens.isNotEmpty()) {
                failures += "values key '$key' has invalid format tokens ${enParsed.invalidTokens} in '$enValue'"
            }
            val expectedSpecs = enParsed.specifiers.sorted()
            val expectedPlaceholders = RN_TEMPLATE_LEAK_REGEX.findAll(enValue).map { it.value }.sorted().toList()

            for ((localeDir, catalog) in allCatalogs) {
                val value = catalog.entries[key] ?: continue
                val parsed = parseAndroidFormatSpecifiers(value)
                if (parsed.invalidTokens.isNotEmpty()) {
                    failures += "$localeDir key '$key' has invalid format tokens ${parsed.invalidTokens} in '$value'"
                }
                if (parsed.specifiers.sorted() != expectedSpecs) {
                    failures += "$localeDir key '$key' format specifiers ${parsed.specifiers} != $expectedSpecs"
                }
                val actualPlaceholders = RN_TEMPLATE_LEAK_REGEX.findAll(value).map { it.value }.sorted().toList()
                if (actualPlaceholders != expectedPlaceholders) {
                    failures += "$localeDir key '$key' template tokens $actualPlaceholders != $expectedPlaceholders"
                }
            }
        }

        assertTrue(
            "Full 9-locale format-specifier parity failures:\n${failures.joinToString("\n")}",
            failures.isEmpty(),
        )
    }

    /// Dependency-free strict JSON parser so JVM unit tests never touch Android's stubbed org.json.
    private class MinimalJsonParser(private val src: String) {
        private var pos = 0

        fun parseObject(): Map<String, Any?> {
            skipWhitespace()
            val result = readObject()
            skipWhitespace()
            check(pos == src.length) { "Unexpected trailing JSON token at index $pos" }
            return result
        }

        private fun readValue(): Any? {
            skipWhitespace()
            check(pos < src.length) { "Unexpected end of JSON input" }
            return when (src[pos]) {
                '{' -> readObject()
                '[' -> readArray()
                '"' -> readString()
                't' -> { expectLiteral("true"); true }
                'f' -> { expectLiteral("false"); false }
                'n' -> { expectLiteral("null"); null }
                else -> readNumber()
            }
        }

        private fun readObject(): Map<String, Any?> {
            expectChar('{')
            val map = LinkedHashMap<String, Any?>()
            skipWhitespace()
            if (pos < src.length && src[pos] == '}') {
                pos += 1
                return map
            }
            while (true) {
                skipWhitespace()
                val key = readString()
                skipWhitespace()
                expectChar(':')
                map[key] = readValue()
                skipWhitespace()
                check(pos < src.length) { "Unterminated JSON object" }
                when (src[pos]) {
                    ',' -> pos += 1
                    '}' -> {
                        pos += 1
                        return map
                    }
                    else -> error("Expected ',' or '}' at index $pos")
                }
            }
        }

        private fun readArray(): List<Any?> {
            expectChar('[')
            val list = mutableListOf<Any?>()
            skipWhitespace()
            if (pos < src.length && src[pos] == ']') {
                pos += 1
                return list
            }
            while (true) {
                list.add(readValue())
                skipWhitespace()
                check(pos < src.length) { "Unterminated JSON array" }
                when (src[pos]) {
                    ',' -> pos += 1
                    ']' -> {
                        pos += 1
                        return list
                    }
                    else -> error("Expected ',' or ']' at index $pos")
                }
            }
        }

        private fun readString(): String {
            expectChar('"')
            val sb = StringBuilder()
            while (pos < src.length) {
                val ch = src[pos++]
                when (ch) {
                    '"' -> return sb.toString()
                    '\\' -> {
                        check(pos < src.length) { "Unterminated escape in JSON string" }
                        when (val esc = src[pos++]) {
                            '"', '\\', '/' -> sb.append(esc)
                            'b' -> sb.append('\b')
                            'f' -> sb.append('\u000C')
                            'n' -> sb.append('\n')
                            'r' -> sb.append('\r')
                            't' -> sb.append('\t')
                            'u' -> {
                                val hex = src.substring(pos, pos + 4)
                                sb.append(hex.toInt(16).toChar())
                                pos += 4
                            }
                            else -> error("Invalid JSON escape \\$esc")
                        }
                    }
                    else -> sb.append(ch)
                }
            }
            error("Unterminated JSON string")
        }

        private fun readNumber(): Number {
            val start = pos
            while (pos < src.length && src[pos] in "-0123456789.eE+") {
                pos += 1
            }
            val token = src.substring(start, pos)
            return token.toLongOrNull() ?: token.toDouble()
        }

        private fun expectChar(expected: Char) {
            check(pos < src.length && src[pos] == expected) {
                "Expected '$expected' at index $pos"
            }
            pos += 1
        }

        private fun expectLiteral(literal: String) {
            check(src.startsWith(literal, pos)) { "Expected '$literal' at index $pos" }
            pos += literal.length
        }

        private fun skipWhitespace() {
            while (pos < src.length && src[pos].isWhitespace()) {
                pos += 1
            }
        }
    }
}
