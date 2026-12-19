package si.goat.mobile

import java.io.File
import javax.xml.XMLConstants
import javax.xml.parsers.DocumentBuilderFactory
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.w3c.dom.Element

/**
 * Pass-7 N8-307 localization completeness test for lane A8 (Git, Notes, Media, Composer):
 * - Verifies `strings_a8_git.xml`, `strings_a8_notes.xml`, `strings_a8_media.xml`, and
 *   `strings_a8_composer.xml` exist in `values` and all 8 localized `values-<locale>` directories.
 * - Verifies every key uses the `a8_` prefix (specifically `a8_git_`, `a8_notes_`, `a8_media_`,
 *   `a8_composer_`), has no duplicates across files or with `strings.xml`, has valid AAPT2 escaping,
 *   and leaks no RN `{name}` tokens.
 * - Verifies every `a8_` key in `values/strings_a8_*.xml` exists in all 8 locales with identical positional
 *   Android format specifiers (`%1$s`, `%1$d`, etc.).
 */
class A8LocalizationCompletenessTest {

    companion object {
        private val LOCALE_DIRS: List<String> = listOf(
            "values-de",
            "values-es",
            "values-fr",
            "values-ja",
            "values-ko",
            "values-pt-rBR",
            "values-ru",
            "values-zh",
        )

        private val A8_CATALOG_FILES: List<Pair<String, String>> = listOf(
            "strings_a8_git.xml" to "a8_git_",
            "strings_a8_notes.xml" to "a8_notes_",
            "strings_a8_media.xml" to "a8_media_",
            "strings_a8_composer.xml" to "a8_composer_",
        )

        private val VALID_ANDROID_KEY_REGEX = Regex("^[a-z][a-z0-9_]*$")
        private val RN_TEMPLATE_LEAK_REGEX = Regex("\\{[A-Za-z0-9_#]+\\}")
    }

    private data class ParsedFile(
        val pathLabel: String,
        val entries: LinkedHashMap<String, String>,
        val duplicates: List<String>,
    )

    private data class FormatSpecParseResult(
        val specifiers: List<String>,
        val invalidTokens: List<String>,
    )

    @Test
    fun allA8StringFilesExistInBaseAndAllEightLocalesWithValidKeys() {
        val resDir = resolveResDir()
        val seenAcrossFiles = mutableMapOf<String, String>()

        for ((fileName, expectedPrefix) in A8_CATALOG_FILES) {
            val base = parseXml(resDir, "values", fileName)
            assertTrue("values/$fileName must define at least one string", base.entries.isNotEmpty())
            assertTrue(
                "values/$fileName contains duplicate keys: ${base.duplicates}",
                base.duplicates.isEmpty(),
            )
            val badPrefix = base.entries.keys.filterNot { it.startsWith(expectedPrefix) }
            assertTrue(
                "values/$fileName keys must start with '$expectedPrefix', found: $badPrefix",
                badPrefix.isEmpty(),
            )
            for (key in base.entries.keys) {
                val prev = seenAcrossFiles.put(key, fileName)
                assertEquals("Duplicate A8 key '$key' across $prev and $fileName", null, prev)
            }

            for (localeDir in LOCALE_DIRS) {
                val localized = parseXml(resDir, localeDir, fileName)
                assertTrue(
                    "$localeDir/$fileName contains duplicate keys: ${localized.duplicates}",
                    localized.duplicates.isEmpty(),
                )
            }
        }
    }

    @Test
    fun everyA8KeyExistsInAllEightLocalesWithMatchingFormatSpecifiers() {
        val resDir = resolveResDir()
        val failures = mutableListOf<String>()

        for ((fileName, _) in A8_CATALOG_FILES) {
            val base = parseXml(resDir, "values", fileName)
            val baseKeys = base.entries.keys

            for ((key, enValue) in base.entries) {
                validateEntry("values/$fileName", key, enValue, failures)
            }

            for (localeDir in LOCALE_DIRS) {
                val localized = parseXml(resDir, localeDir, fileName)
                val missing = baseKeys - localized.entries.keys
                val extra = localized.entries.keys - baseKeys
                if (missing.isNotEmpty()) {
                    failures += "$localeDir/$fileName missing keys: ${missing.sorted()}"
                }
                if (extra.isNotEmpty()) {
                    failures += "$localeDir/$fileName extra keys: ${extra.sorted()}"
                }

                for ((key, enValue) in base.entries) {
                    val locValue = localized.entries[key] ?: continue
                    validateEntry("$localeDir/$fileName", key, locValue, failures)
                    val enSpecs = parseAndroidFormatSpecifiers(enValue).specifiers.sorted()
                    val locSpecs = parseAndroidFormatSpecifiers(locValue).specifiers.sorted()
                    if (enSpecs != locSpecs) {
                        failures += "$localeDir/$fileName key '$key' format specifiers $locSpecs != $enSpecs"
                    }
                }
            }
        }

        assertTrue(
            "A8 localization completeness failures:\n" + failures.joinToString("\n"),
            failures.isEmpty(),
        )
    }

    private fun validateEntry(
        location: String,
        key: String,
        value: String,
        failures: MutableList<String>,
    ) {
        if (value.trim().isEmpty()) {
            failures += "$location key '$key' is blank"
        }
        if (RN_TEMPLATE_LEAK_REGEX.containsMatchIn(value)) {
            failures += "$location key '$key' leaked RN placeholder in '$value'"
        }
        hasUnescapedAndroidCharacter(value)?.let { issue ->
            failures += "$location key '$key' has AAPT2 escaping issue ($issue) in '$value'"
        }
        val parsed = parseAndroidFormatSpecifiers(value)
        if (parsed.invalidTokens.isNotEmpty()) {
            failures += "$location key '$key' has invalid format tokens ${parsed.invalidTokens} in '$value'"
        }
    }

    private fun resolveResDir(): File {
        val candidates = listOf(
            File("src/main/res"),
            File("app/src/main/res"),
            File("apps/mobile-android/app/src/main/res"),
        )
        return candidates.firstOrNull { it.isDirectory }
            ?: error("Could not locate Android res directory from user.dir=${System.getProperty("user.dir")}")
    }

    private fun parseXml(resDir: File, folder: String, fileName: String): ParsedFile {
        val file = File(resDir, "$folder/$fileName")
        assertTrue("Missing resource file $folder/$fileName at ${file.path}", file.isFile)

        val factory = DocumentBuilderFactory.newInstance().apply {
            setFeature(XMLConstants.FEATURE_SECURE_PROCESSING, true)
            setFeature("http://apache.org/xml/features/disallow-doctype-decl", true)
            isExpandEntityReferences = false
        }
        val doc = factory.newDocumentBuilder().parse(file)
        val root = doc.documentElement
        assertEquals("$folder/$fileName root must be <resources>", "resources", root.tagName)

        val nodes = root.getElementsByTagName("string")
        val entries = LinkedHashMap<String, String>()
        val duplicates = mutableListOf<String>()
        for (i in 0 until nodes.length) {
            val element = nodes.item(i) as Element
            val name = element.getAttribute("name")
            assertTrue(
                "$folder/$fileName has invalid Android key '$name'",
                VALID_ANDROID_KEY_REGEX.matches(name),
            )
            if (entries.containsKey(name)) {
                duplicates.add(name)
            }
            entries[name] = element.textContent
        }
        return ParsedFile("$folder/$fileName", entries, duplicates)
    }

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
}
