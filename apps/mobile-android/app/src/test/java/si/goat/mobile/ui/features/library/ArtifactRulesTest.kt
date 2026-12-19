package si.goat.mobile.ui.features.library

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.ArtifactRecord

class ArtifactRulesTest {
    @Test fun filtersTitlesAndKindsAndSeparatesPinnedFromRecent() {
        val records = listOf(
            ArtifactRecord("1", "Notes", "markdown", 1, 10, pinnedCount = 1),
            ArtifactRecord("2", "Notes chart", "chart_json", 1, 20),
            ArtifactRecord("3", "Other", "markdown", 1, 30),
        )
        val groups = groupLibraryArtifacts(records, " notes ", "markdown")
        assertEquals(listOf("1"), groups.pinned.map { it.id })
        assertEquals(emptyList<String>(), groups.recent.map { it.id })
        assertEquals(listOf("2"), groupLibraryArtifacts(records, "notes", "all").recent.map { it.id })
    }

    @Test fun renameAndExportFollowArtifactRules() {
        assertFalse(validArtifactTitle("  "))
        assertFalse(validArtifactTitle("a\u0000b"))
        assertFalse(validArtifactTitle("x".repeat(201)))
        assertTrue(validArtifactTitle("😀".repeat(200)))
        assertEquals("Plan_notes.md", artifactExportName(ArtifactRecord("x", "Plan notes", "markdown", 1, 0)))
        assertEquals("kt", artifactSourceLanguage(ArtifactRecord("x", "Plan.KT", "code", 1, 0)))
        assertEquals("code", artifactSourceLanguage(ArtifactRecord("x", "Plan.unknown", "code", 1, 0)))
    }

    @Test fun deletionRequiresAnExplicitConfirmation() {
        val state = ArtifactDeleteConfirmation()
        assertFalse(state.confirm())
        state.request()
        state.cancel()
        assertFalse(state.confirm())
        state.request()
        assertTrue(state.confirm())
        assertFalse(state.confirm())
    }
}
