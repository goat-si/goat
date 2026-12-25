package si.goat.mobile

import java.io.File
import java.text.Normalizer
import javax.xml.parsers.DocumentBuilderFactory
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.w3c.dom.Element
import si.goat.mobile.core.i18n.FormerKoreanWords
import si.goat.mobile.features.adaptive.palette.CommandPaletteItem
import si.goat.mobile.features.adaptive.palette.CommandPaletteItemKind
import si.goat.mobile.features.adaptive.palette.filterCommandPaletteItems

/**
 * One word for one thing in Korean, as on the web: 기기 is a computer, 모바일 기기 a phone or simulator, 새 대화 a chat a person
 * starts. 스레드 stays the word for a thread that exists, and for one that a scheduled task starts.
 */
class KoreanOneWordTest {
    private val main = listOf(File("src/main"), File("app/src/main"), File("apps/mobile-android/app/src/main")).first { it.isDirectory }

    /** A scheduled task starts these threads. */
    private val startedByTasks = setOf("b23_task_thread_new", "b23_task_footer_new", "b25_task_needs_thread")

    private fun resourceTexts(): List<Pair<String, String>> =
        File(main, "res/values-ko").listFiles { file -> file.extension == "xml" }.orEmpty().sorted().flatMap { file ->
            val root = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(file).documentElement
            root.children().flatMap { entry ->
                val items = entry.children()
                (if (entry.tagName == "string" || items.isEmpty()) listOf(entry) else items).map { entry.getAttribute("name") to it.textContent }
            }
        }

    /** The Korean string literals of the Kotlin files. Comments do not count. */
    private fun kotlinTexts(): List<Pair<String, String>> {
        // Possessive, because a plain alternation overflows the stack on a long literal.
        val literal = Regex("\"[^\"\\\\]*+(?:\\\\.[^\"\\\\]*+)*+\"")
        val korean = Regex("[가-힣]")
        return File(main, "java").walkTopDown().filter { it.extension == "kt" && it.name != "FormerKoreanWords.kt" }.flatMap { file ->
            file.readLines().filterNot { it.trimStart().startsWith("//") || it.trimStart().startsWith("*") }
                .flatMap { line -> literal.findAll(line).map { file.name to it.value }.filter { korean in it.second }.toList() }
        }.toList()
    }

    private fun Element.children(): List<Element> = (0 until childNodes.length).mapNotNull { childNodes.item(it) as? Element }

    @Test
    fun koreanTextsKeepOneWordForOneThing() {
        val resources = resourceTexts()
        val kotlin = kotlinTexts()
        assertTrue("resources: ${resources.size}", resources.size > 6_000)
        assertTrue("Kotlin: ${kotlin.size}", kotlin.size > 300)
        val texts = resources + kotlin
        val none = emptyList<Pair<String, String>>()
        assertEquals(
            "a computer is 기기, a phone or simulator 모바일 기기",
            none, texts.filter { (_, text) -> Regex("머신|디바이스") in text.replace("가상 머신", "") },
        )
        assertEquals(
            "a chat that a person starts is 새 대화",
            none, texts.filter { (name, text) -> Regex("새 ?(스레드|채팅)") in text && name !in startedByTasks },
        )
        assertEquals(
            "a real phone is 실물 기기, the main machine of a bot 주 기기",
            none, texts.filter { (_, text) -> Regex("실기기|실제 기기|주 컴퓨터") in text },
        )
        assertEquals("the tabs of a bot are 대화", none, texts.filter { (_, text) -> Regex("채팅 (닫기|이름)|닫은 채팅") in text })
    }

    @Test
    fun theCommandPaletteStillFindsRowsByTheFormerWords() {
        assertEquals("새 대화", FormerKoreanWords.inCurrentWords("새스레드"))
        assertEquals("기기 부하", FormerKoreanWords.inCurrentWords(Normalizer.normalize("머신 부하", Normalizer.Form.NFD)))
        assertNull(FormerKoreanWords.inCurrentWords("기기"))

        fun action(title: String) =
            CommandPaletteItem(key = title, kind = CommandPaletteItemKind.ACTION, title = title, searchTerms = emptyList(), run = {})
        val items = listOf(action("새 대화를 시작할 프로젝트 선택…"), action("새 스레드 이름 고치기"), action("사용량"))
        fun titles(query: String) = filterCommandPaletteItems(items, query, emptyList()).map { it.item.title }.toSet()
        assertEquals(setOf("새 대화를 시작할 프로젝트 선택…", "새 스레드 이름 고치기"), titles("새 스레드"))
        assertEquals(setOf("새 대화를 시작할 프로젝트 선택…"), titles("> 새 채팅"))
    }
}
