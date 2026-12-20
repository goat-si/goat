package si.goat.mobile.features.richcontent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.w3c.dom.Element
import org.w3c.dom.Node
import java.io.File
import javax.xml.XMLConstants
import javax.xml.parsers.DocumentBuilderFactory

class A12LocalizationCompletenessTest {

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

        private val EXPECTED_A12_PLURALS: Set<String> = setOf(
            "files_zip_file_count",
            "files_zip_filter_placeholder",
        )

        private val VALID_QUANTITIES: Set<String> = setOf(
            "zero",
            "one",
            "two",
            "few",
            "many",
            "other",
        )

        private val REQUIRED_A12_DOMAIN_PREFIXES: List<String> = listOf(
            "artifacts_",
            "mcp_app_",
            "chart_",
            "genui_",
            "mermaid_",
            "math_",
            "media_",
            "files_",
            "rich_",
        )

        private val RN_TEMPLATE_LEAK_REGEX = Regex("\\{[A-Za-z0-9_#]+\\}")
        private val VALID_ANDROID_KEY_REGEX = Regex("^[a-z][a-z0-9_]*$")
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

    private fun parseXml(file: File): Element {
        assertTrue("Missing strings.xml at ${file.path}", file.isFile)
        val factory = DocumentBuilderFactory.newInstance().apply {
            setFeature(XMLConstants.FEATURE_SECURE_PROCESSING, true)
            setFeature("http://apache.org/xml/features/disallow-doctype-decl", true)
            isExpandEntityReferences = false
        }
        val doc = factory.newDocumentBuilder().parse(file)
        return doc.documentElement
    }

    private fun parseLocaleXmlFiles(resDir: File, localeDir: String): List<Element> =
        listOf("strings.xml", "strings_android_native.xml")
            .map { File(resDir, "$localeDir/$it") }
            .filter { it.isFile }
            .also { assertTrue("Missing strings XML files in $localeDir", it.isNotEmpty()) }
            .map(::parseXml)

    private fun parsePlurals(roots: List<Element>, localeDir: String): LinkedHashMap<String, LinkedHashMap<String, String>> {
        val result = LinkedHashMap<String, LinkedHashMap<String, String>>()
        for (root in roots) {
            val nodes = root.getElementsByTagName("plurals")
            for (i in 0 until nodes.length) {
                val pluralEl = nodes.item(i) as Element
                val name = pluralEl.getAttribute("name")
                assertTrue("$localeDir has invalid plural key '$name'", VALID_ANDROID_KEY_REGEX.matches(name))
                assertFalse("$localeDir has duplicate plural key '$name'", result.containsKey(name))

                val items = LinkedHashMap<String, String>()
                val itemNodes = pluralEl.getElementsByTagName("item")
                for (j in 0 until itemNodes.length) {
                    val itemEl = itemNodes.item(j) as Element
                    val quantity = itemEl.getAttribute("quantity")
                    assertTrue(
                        "$localeDir plural '$name' has invalid quantity '$quantity'",
                        quantity in VALID_QUANTITIES,
                    )
                    assertFalse(
                        "$localeDir plural '$name' has duplicate quantity '$quantity'",
                        items.containsKey(quantity),
                    )
                    items[quantity] = itemEl.textContent
                }
                result[name] = items
            }
        }
        return result
    }

    private fun parseLaneA12Strings(roots: List<Element>): LinkedHashMap<String, String> {
        val result = LinkedHashMap<String, String>()
        for (root in roots) {
            val children = root.childNodes
            for (i in 0 until children.length) {
                val node = children.item(i)
                if (node.nodeType == Node.ELEMENT_NODE && node.nodeName == "string") {
                    val el = node as Element
                    val name = el.getAttribute("name")
                    if (REQUIRED_A12_DOMAIN_PREFIXES.any { name.startsWith(it) }) {
                        result[name] = el.textContent
                    }
                }
            }
        }
        return result
    }

    private fun parseFormatSpecifiers(value: String): Pair<List<String>, List<String>> {
        val specifiers = mutableListOf<String>()
        val invalid = mutableListOf<String>()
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
                invalid.add(value.substring(start, minOf(i + 2, value.length)))
                if (i < value.length) i += 1
            } else {
                i += 1
            }
        }
        return specifiers to invalid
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
        if (escaped) return "dangling trailing backslash"
        return null
    }

    @Test
    fun a12PluralsExistAcrossAllNineLocalesWithMatchingFormatSpecifiers() {
        val resDir = resolveResDir()
        val defaultPlurals = parsePlurals(parseLocaleXmlFiles(resDir, "values"), "values")
        for (expectedKey in EXPECTED_A12_PLURALS) {
            assertTrue("values strings XML missing plural '$expectedKey'", expectedKey in defaultPlurals)
        }

        for (localeDir in REQUIRED_LOCALE_DIRS) {
            val plurals = parsePlurals(parseLocaleXmlFiles(resDir, localeDir), localeDir)
            assertEquals(
                "$localeDir/strings.xml plural key set must match values/strings.xml",
                defaultPlurals.keys,
                plurals.keys,
            )

            for ((key, defaultItems) in defaultPlurals) {
                val expectedSpecs = parseFormatSpecifiers(defaultItems.getValue("other")).first.sorted()
                val localeItems = plurals.getValue(key)
                assertTrue("$localeDir plural '$key' must define 'other' quantity", "other" in localeItems)
                if (localeDir in setOf("values", "values-de", "values-es", "values-fr", "values-pt-rBR", "values-ru")) {
                    assertTrue("$localeDir plural '$key' must define 'one' quantity", "one" in localeItems)
                }
                if (localeDir in setOf("values-es", "values-fr", "values-pt-rBR")) {
                    assertTrue("$localeDir plural '$key' must define 'many' quantity", "many" in localeItems)
                }
                if (localeDir == "values-ru") {
                    assertTrue("values-ru plural '$key' must define 'few' quantity", "few" in localeItems)
                    assertTrue("values-ru plural '$key' must define 'many' quantity", "many" in localeItems)
                }

                for ((quantity, value) in localeItems) {
                    assertFalse(
                        "$localeDir plural '$key'[$quantity] must not be blank",
                        value.trim().isEmpty(),
                    )
                    assertFalse(
                        "$localeDir plural '$key'[$quantity] leaked RN template: $value",
                        RN_TEMPLATE_LEAK_REGEX.containsMatchIn(value),
                    )
                    assertEquals(
                        "$localeDir plural '$key'[$quantity] AAPT2 escaping issue in '$value'",
                        null,
                        hasUnescapedAndroidCharacter(value),
                    )
                    val (specs, invalid) = parseFormatSpecifiers(value)
                    assertTrue(
                        "$localeDir plural '$key'[$quantity] invalid format tokens $invalid in '$value'",
                        invalid.isEmpty(),
                    )
                    assertEquals(
                        "$localeDir plural '$key'[$quantity] format specifiers $specs != $expectedSpecs",
                        expectedSpecs,
                        specs.sorted(),
                    )
                }
            }
        }
    }

    @Test
    fun laneA12StringsBlockCoversAllDomainsAndMatchesAcrossAllNineLocales() {
        val resDir = resolveResDir()
        val defaultA12 = parseLaneA12Strings(parseLocaleXmlFiles(resDir, "values"))
        assertTrue(
            "Expected >= 250 Lane A12 string keys in values strings XML, found ${defaultA12.size}",
            defaultA12.size >= 250,
        )
        for (prefix in REQUIRED_A12_DOMAIN_PREFIXES) {
            assertTrue(
                "Lane A12 strings block missing domain prefix '$prefix'",
                defaultA12.keys.any { it.startsWith(prefix) },
            )
        }

        for (localeDir in REQUIRED_LOCALE_DIRS) {
            val localeA12 = parseLaneA12Strings(parseLocaleXmlFiles(resDir, localeDir))
            assertEquals(
                "$localeDir/strings.xml Lane A12 string keys must match values/strings.xml",
                defaultA12.keys,
                localeA12.keys,
            )
            for ((key, enValue) in defaultA12) {
                val expectedSpecs = parseFormatSpecifiers(enValue).first.sorted()
                val localeValue = localeA12.getValue(key)
                val (specs, invalid) = parseFormatSpecifiers(localeValue)
                assertTrue(
                    "$localeDir key '$key' invalid format tokens $invalid in '$localeValue'",
                    invalid.isEmpty(),
                )
                assertEquals(
                    "$localeDir key '$key' format specifiers $specs != $expectedSpecs",
                    expectedSpecs,
                    specs.sorted(),
                )
            }
        }
    }
}
