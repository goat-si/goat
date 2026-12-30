package si.goat.mobile

import java.text.Normalizer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.core.i18n.FormerKoreanWords
import si.goat.mobile.features.adaptive.palette.CommandPaletteItem
import si.goat.mobile.features.adaptive.palette.CommandPaletteItemKind
import si.goat.mobile.features.adaptive.palette.filterCommandPaletteItems

/** Command palette normalization and matching for former Korean terminology. */
class KoreanOneWordTest {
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
