package si.goat.mobile

import java.io.File
import javax.xml.XMLConstants
import javax.xml.parsers.DocumentBuilderFactory
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.w3c.dom.Element
import si.goat.mobile.designsystem.l10n.CopyTranslator
import si.goat.mobile.features.settings.SettingsTextCatalog

/** Every language carries every text of the app, the store name is GOAT2, and no web page can end the app. */
class Beta29LocalizationTest {
    private val res = root("src/main/res")
    private val sources = root("src/main/java")

    private fun root(path: String): File =
        listOf(File(path), File("app/$path"), File("apps/mobile-android/app/$path")).first { it.isDirectory }

    private data class Texts(val strings: Map<String, String>, val arrays: Map<String, List<String>>)

    private fun texts(folder: String): Texts {
        val factory = DocumentBuilderFactory.newInstance().apply {
            setFeature(XMLConstants.FEATURE_SECURE_PROCESSING, true)
            setFeature("http://apache.org/xml/features/disallow-doctype-decl", true)
        }
        val strings = LinkedHashMap<String, String>()
        val arrays = LinkedHashMap<String, List<String>>()
        File(res, folder).listFiles { file -> file.extension == "xml" }.orEmpty().sorted().forEach { file ->
            val items = factory.newDocumentBuilder().parse(file).documentElement.childNodes
            for (index in 0 until items.length) {
                val item = items.item(index) as? Element ?: continue
                val name = item.getAttribute("name")
                if (item.getAttribute("translatable") == "false") continue
                when (item.tagName) {
                    "string" -> assertEquals("$folder has $name twice", null, strings.put(name, item.textContent))
                    "string-array", "plurals" -> {
                        val children = item.getElementsByTagName("item")
                        arrays[item.tagName + ":" + name] = (0 until children.length).map { children.item(it).textContent }
                    }
                }
            }
        }
        return Texts(strings, arrays)
    }

    private fun slots(text: String) = SLOT.findAll(text).map { it.value }.sorted().toList()

    private fun copySlots(text: String) = COPY_SLOT.findAll(text).map { it.value }.sorted().toList()

    @Test
    fun everyLanguageHasTheSameNamesWithFilledTexts() {
        val english = texts("values")
        for (locale in LOCALES) {
            val own = texts("values-$locale")
            assertEquals("$locale misses", emptySet<String>(), english.strings.keys - own.strings.keys)
            assertEquals("$locale has extra", emptySet<String>(), own.strings.keys - english.strings.keys)
            own.strings.forEach { (name, text) ->
                assertTrue("$locale $name is empty", text.isNotBlank())
                assertEquals("$locale $name", slots(english.strings.getValue(name)), slots(text))
            }
            assertEquals("$locale lists", english.arrays.keys, own.arrays.keys)
            own.arrays.filterKeys { it.startsWith("string-array:") }.forEach { (name, items) ->
                val source = english.arrays.getValue(name)
                assertEquals("$locale $name", source.size, items.size)
                assertTrue("$locale $name has an empty item", items.none { it.isBlank() })
                source.zip(items).forEach { (from, to) -> assertEquals("$locale $name: $from", copySlots(from), copySlots(to)) }
            }
        }
    }

    @Test
    fun theComposerAsksInEveryLanguage() {
        val korean = texts("values-ko").strings
        assertEquals("무엇이든 물어보세요", korean["b29_composer_ask_anything"])
        assertEquals("피드백과 함께 거절", korean["b29_composer_decline_with_feedback"])
        assertEquals("메시지를 보내려면 호스트를 연결하세요", korean["b29_composer_connect_host"])
        val english = texts("values").strings
        for (locale in LOCALES) for (name in listOf("b29_composer_ask_anything", "b29_composer_decline_with_feedback", "b29_composer_connect_host")) {
            assertFalse("$locale $name is English", texts("values-$locale").strings[name] in listOf(null, english[name]))
        }
        for (path in listOf("threads/newtask/NewTaskDraftScreen.kt", "threads/newtask/NewTaskDraftComposer.kt", "bots/chat/GoatBotComposerBar.kt", "threads/detail/ThreadComposerBeta19Support.kt")) {
            assertTrue("$path shows the translated placeholder", "b29_composer_ask_anything" in File(sources, "si/goat/mobile/features/$path").readText())
        }
    }

    @Test
    fun theAppIsCalledGoat2() {
        for (folder in listOf("values") + LOCALES.map { "values-$it" }) {
            val own = texts(folder)
            (own.strings.toList() + own.arrays.flatMap { (name, items) -> items.map { name to it } }).forEach { (name, text) ->
                assertFalse("$folder $name: $text", OLD_NAME.containsMatchIn(text))
                assertFalse("$folder $name: $text", text.startsWith("GOAT Connect ·"))
            }
        }
        for (path in listOf("features/library/projects/signing/AndroidBiometricApprovalSigner.kt", "features/library/projects/QrVerification.kt", "features/pairing/flow/PairingQrModels.kt", "features/settings/secretproviders/SecretProvidersText.kt")) {
            val copy = File(sources, "si/goat/mobile/$path").readLines().filterNot { it.trim().startsWith("*") || it.trim().startsWith("//") }
            assertEquals(path, emptyList<String>(), copy.filter { OLD_NAME.containsMatchIn(it) })
        }
        assertTrue(
            "the sentence an older computer sends keeps its words",
            "\"Update GOAT 2 on \"" in File(sources, "si/goat/mobile/features/inbox/DecisionNotices.kt").readText(),
        )
    }

    @Test
    fun theAccountTextsOfTheModelPickerAreReady() {
        for (text in ACCOUNT_TEXTS) assertNotNull(text, SettingsTextCatalog.exact(text) ?: SettingsTextCatalog.template(text))
        val english = texts("values").strings
        val names = english.filterValues { it.replace("\\'", "'") in ACCOUNT_TEXTS }.keys
        assertEquals(ACCOUNT_TEXTS.size, names.size)
        for (locale in LOCALES) {
            val own = texts("values-$locale").strings
            names.forEach { name -> assertTrue("$locale $name", own[name].let { it != null && it != english[name] }) }
        }
    }

    private fun copyArray(folder: String, name: String): List<String> {
        val file = when {
            name.startsWith("b25_pr_") -> "strings_b25_a3.xml"
            name.startsWith("b30_picker_") -> "strings_b30_l1.xml"
            else -> "strings_b29_l10n.xml"
        }
        val nodes = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(File(res, "$folder/$file")).getElementsByTagName("string-array")
        val list = (0 until nodes.length).map { nodes.item(it) as Element }.single { it.getAttribute("name") == name }.getElementsByTagName("item")
        return (0 until list.length).map { index -> ESCAPES.fold(list.item(index).textContent) { text, (raw, plain) -> text.replace(raw, plain) } }
    }

    @Test
    fun sentencesFromTheLogicFilesAreTranslatedAndNamesAreNot() {
        val source = copyArray("values", "b29_copy_source")
        assertEquals("no sentence twice", source.size, source.toSet().size)
        val korean = CopyTranslator(source, copyArray("values-ko", "b29_copy_text"))
        assertEquals("이 풀 리퀘스트을(를) 편집할 수 없어요.", korean("You can't edit this pull request."))
        assertEquals("다음 월요일", korean("Next Monday"))
        assertEquals("대기 중인 줄 댓글 3개", korean("3 pending line comments"))
        assertEquals("경로: /work/In 2 hours", korean("Path: /work/In 2 hours"))
        assertEquals("feature/login", korean("feature/login"))
        val refusal = "In {0}: the host said no"
        assertEquals("a message of the computer stays whole", refusal, korean.phrase(refusal))
        val english = CopyTranslator(source, copyArray("values", "b29_copy_text"))
        // A number slot takes only digits, so it is tried with one.
        source.map { NUMBER_SLOT.replace(it, "7").replace("*}", "}") }.forEach { assertEquals(it, it, english(it)) }
    }

    /** The catalog the app uses: the pull request phrases and the rest. */
    private fun shipped(locale: String) = CopyTranslator(
        copyArray("values", "b25_pr_source") + copyArray("values", "b29_copy_source") + copyArray("values", "b30_picker_source"),
        copyArray("values-$locale", "b25_pr_text") + copyArray("values-$locale", "b29_copy_text") + copyArray("values-$locale", "b30_picker_text"),
    )

    /** The last of two equal sentences would win without a word. */
    @Test
    fun thePickerCopyRepeatsNoOtherSentence() {
        val older = (copyArray("values", "b25_pr_source") + copyArray("values", "b29_copy_source")).toSet()
        val own = copyArray("values", "b30_picker_source")
        assertEquals(own.size, own.toSet().size)
        assertEquals(emptyList<String>(), own.filter { it in older })
        assertEquals("the English phone reads the same words", own, copyArray("values", "b30_picker_text"))
    }

    /** "Drop" is also the shape of a face. Only that text may say it in Korean as a drop of water. */
    @Test
    fun droppingAMessageIsNotADropOfWater() {
        val korean = texts("values-ko")
        assertEquals("버리기", korean.strings["b30_resend_drop"])
        val water = korean.strings.filterValues { "물방울" in it }.keys + korean.arrays.filterValues { items -> items.any { "물방울" in it } }.keys
        assertEquals(setOf("bot_roster_shape_drop"), water)
        for (locale in LOCALES) texts("values-$locale").strings.let { assertFalse(locale, it["b30_resend_drop"] == it["bot_roster_shape_drop"]) }
    }

    @Test
    fun wordsOfTheComputerAndNamesAreNotRewritten() {
        for (locale in LOCALES) {
            val tr = shipped(locale)
            for (text in listOf(
                "The path is outside of the workspace.",
                "Permission denied and the lock could not be removed",
                "Your changes conflict with 3 of 5 files",
                "Could not read the list of files",
                "Research and Development",
                "Two of a kind",
            )) {
                assertEquals("$locale: $text", text, tr(text))
                assertEquals("$locale message: $text", text, tr.message(text))
            }
            for (text in listOf("Open the lock file first", "Remove node_modules?", "Archive is damaged", "Next step is unknown")) {
                assertEquals("$locale message: $text", text, tr.message(text))
            }
        }
    }

    @Test
    fun countsAndSentencesOfTheAppAreStillTranslated() {
        val tr = shipped("ko")
        assertEquals("2 / 14", tr("2 of 14"))
        assertEquals("파일 1,204개", tr("1,204 files"))
        assertEquals("환경에 연결하지 못했어요: mini", tr.message("Couldn't reach environment: mini"))
        assertEquals("Open source app은(는) 아직 보관 상태예요. 나중에 다시 시도하세요.", tr.message("Open source app is still archived. Try again later."))
        assertEquals("라벨을 불러오지 못했어요", tr.message("Couldn't load labels"))
        assertEquals("안 함", tr("Never"))
        val stack = tr("Merge #12 → #14 into main using squash. Layers above #14 stay open.")
        assertTrue(stack, stack.endsWith("#12 → #14을(를) main에 병합해요. #14 위의 레이어는 열린 상태로 유지돼요."))
        assertTrue("“Fix login”은(는) mini에서 삭제돼요." in tr.message("“Fix login” is deleted on mini. Only mini can restore it, from its Recently deleted list if it keeps one."))
        assertEquals("정리", tr("Settle"))
    }

    /** All pages share one renderer process. Android ends the app when any page does not answer for its loss. */
    @Test
    fun everyWebPageAnswersWhenItsRendererIsGone() {
        var clients = 0
        sources.walkTopDown().filter { it.extension == "kt" }.forEach { file ->
            val code = file.readText()
            WEB_CLIENT.findAll(code).forEach { match ->
                clients++
                val body = block(code, code.indexOf('{', match.range.last))
                val answer = body.indexOf("override fun onRenderProcessGone(")
                assertTrue("${file.name} has a page that ends the app with its renderer", answer >= 0)
                val answerBody = block(body, body.indexOf('{', answer))
                assertTrue("${file.name} must return true", Regex("return true\\s*\\}$").containsMatchIn(answerBody))
                assertFalse("${file.name} must always return true", "return false" in answerBody || "super.onRenderProcessGone" in answerBody)
            }
            if (WEB_VIEW.containsMatchIn(code)) assertTrue("${file.name} opens a page without a client", "webViewClient = " in code)
        }
        assertTrue("The scan found $clients clients", clients >= 6)
    }

    private fun block(code: String, open: Int): String {
        var depth = 0
        for (index in open until code.length) {
            if (code[index] == '{') depth++
            if (code[index] == '}' && --depth == 0) return code.substring(open, index + 1)
        }
        error("Unclosed block")
    }

    private companion object {
        val LOCALES = listOf("ko", "ja", "zh", "es", "fr", "de", "pt-rBR", "ru")
        val SLOT = Regex("%(?:\\d+\\$)?[sdf]")
        val COPY_SLOT = Regex("\\{\\d\\*?\\}")
        val NUMBER_SLOT = Regex("\\{\\d#\\}")
        val OLD_NAME = Regex("GOAT 2(?! \\(?Dev)")
        val WEB_CLIENT = Regex(":\\s*WebViewClient\\(\\)")
        val WEB_VIEW = Regex("(?<![A-Za-z])WebView\\((?!\\))")
        val ESCAPES = listOf("\\u0020" to " ", "\\n" to "\n", "\\'" to "'", "\\\"" to "\"")
        val ACCOUNT_TEXTS = listOf(
            "Add another account",
            "Edit account",
            "Automatic color",
            "The color is kept on this phone.",
            "Another account already has this name.",
            "Could not save the account.",
            "The account was added. Sign in to it from the list when it is ready.",
            "This deletes the account's settings and sign-in on %1\$s.",
            "Use account %1\$s",
        )
    }
}
