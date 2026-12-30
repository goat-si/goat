package si.goat.mobile.ui.features.library

import org.junit.Assert.*
import org.junit.Test
import si.goat.mobile.features.library.memory.isMemoryUnavailable
import si.goat.mobile.features.library.memory.prepareMemoryReadView

class MemoryRulesTest {
    @Test fun readerHidesFrontmatterAndAttachesFactMetadata() {
        val view = prepareMemoryReadView("---\ntitle: Alice\n---\n# Alice\n<!-- fact:x observed:2026-01-01 src:chat -->\n- Knows Kotlin\n```\n<!-- literal -->\n```")
        assertEquals("Alice", view.title)
        assertEquals(listOf("• Knows Kotlin", "<!-- literal -->"), view.lines.map { it.text })
        assertEquals("2026-01-01", view.lines.first().meta?.observed)
        assertEquals("chat", view.lines.first().meta?.source)
    }
    @Test fun unavailableErrorsAreNotConfusedWithHostFailures() {
        assertTrue(isMemoryUnavailable(Exception("permission_denied")))
        assertTrue(isMemoryUnavailable(Exception("Not allowed on a phone connection")))
        assertFalse(isMemoryUnavailable(Exception("Host busy")))
    }
}
