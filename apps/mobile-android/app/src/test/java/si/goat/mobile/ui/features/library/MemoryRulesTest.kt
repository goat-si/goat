package si.goat.mobile.ui.features.library

import org.junit.Assert.*
import org.junit.Test
import si.goat.mobile.features.library.MemoryFile
import si.goat.mobile.features.library.memory.isMemoryUnavailable
import si.goat.mobile.features.library.memory.memoryRows
import si.goat.mobile.features.library.memory.prepareMemoryReadView

class MemoryRulesTest {
    private val files = listOf(
        MemoryFile("people/alice.md", 10, title = "Alice", summary = "Engineer"),
        MemoryFile("people/bob.md", 20, hasConflict = true),
        MemoryFile("root.md", 5),
    )

    @Test fun groupsFoldersAndFiltersAcrossAllFolders() {
        val root = memoryRows(files, null, "")
        assertEquals(listOf("people", "root.md"), root.map { it.name })
        assertEquals(2, root.first().count)
        assertTrue(root.first().conflict)
        assertEquals(listOf("Alice", "bob.md"), memoryRows(files, "people", "").map { it.name })
        assertEquals(listOf("Alice"), memoryRows(files, "people", "engineer").map { it.name })
    }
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
