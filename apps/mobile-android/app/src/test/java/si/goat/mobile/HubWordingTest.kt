package si.goat.mobile

import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.w3c.dom.Element

/** The texts of the app say "computer" and "main computer". "Hub" is a word of the code. */
class HubWordingTest {
    private val res = listOf(File("src/main/res"), File("app/src/main/res"), File("apps/mobile-android/app/src/main/res")).first { it.isDirectory }
    private val hub = Regex("""\b[Hh]ubs?\b|허브|ハブ|[Хх]аб|中枢|中心节点|(备用|主|此|连接|当前)中心""")

    /** The name of the tool that drives phones and simulators. */
    private val toolNames = setOf("w11f_device_tools_hub_name")

    @Test
    fun noTextInAnyLanguageSaysHub() {
        val folders = res.listFiles { file -> file.isDirectory && file.name.startsWith("values") }.orEmpty().sorted()
        val texts = folders.flatMap { folder ->
            folder.listFiles { file -> file.extension == "xml" }.orEmpty().sorted().flatMap { file ->
                val root = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(file).documentElement
                root.children().filter { it.tagName in setOf("string", "string-array", "plurals") }.flatMap { entry ->
                    val items = entry.children().filter { it.tagName == "item" }
                    (items.ifEmpty { listOf(entry) }).map { "${folder.name}/${entry.getAttribute("name")}" to it.textContent }
                }
            }
        }
        assertTrue("texts: ${texts.size}", texts.size > 50_000)
        assertEquals(
            emptyList<Pair<String, String>>(),
            texts.filter { (name, text) -> name.substringAfter('/') !in toolNames && hub.containsMatchIn(text) },
        )
    }

    private fun Element.children(): List<Element> = (0 until childNodes.length).mapNotNull { childNodes.item(it) as? Element }
}
