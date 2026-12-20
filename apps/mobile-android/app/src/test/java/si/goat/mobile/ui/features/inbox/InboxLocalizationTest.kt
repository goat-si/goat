package si.goat.mobile.ui.features.inbox

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory

class InboxLocalizationTest {
    @Test fun inboxCatalogsHaveTheSameKeysAndFormatArguments() {
        val root = listOf(File("src/main/res"), File("app/src/main/res"), File("apps/mobile-android/app/src/main/res"))
            .first { it.isDirectory }
        fun read(dir: String): Map<String, String> {
            val nodes = DocumentBuilderFactory.newInstance().newDocumentBuilder()
                .parse(File(root, "$dir/inbox_queue.xml")).getElementsByTagName("string")
            return (0 until nodes.length).associate { i ->
                val item = nodes.item(i)
                item.attributes.getNamedItem("name").nodeValue to item.textContent
            }.also { assertEquals(nodes.length, it.size) }
        }
        val base = read("values")
        assertEquals(55, base.size)
        val format = Regex("%\\d+\\$[ds]")
        for (dir in listOf("values-de", "values-es", "values-fr", "values-ja", "values-ko", "values-pt-rBR", "values-ru", "values-zh")) {
            val translated = read(dir)
            assertEquals(base.keys, translated.keys)
            for ((key, english) in base) {
                val text = translated.getValue(key)
                assertTrue("$dir/$key must be translated", text.isNotBlank())
                assertEquals("$dir/$key format arguments", format.findAll(english).map { it.value }.toList().sorted(),
                    format.findAll(text).map { it.value }.toList().sorted())
            }
        }
    }
}
