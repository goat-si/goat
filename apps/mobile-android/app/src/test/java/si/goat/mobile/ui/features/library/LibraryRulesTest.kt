package si.goat.mobile.ui.features.library

import org.junit.Assert.*
import org.junit.Test
import si.goat.mobile.features.library.LibraryProject
import si.goat.mobile.features.library.memory.FilesEmptyState
import si.goat.mobile.features.library.memory.LibrarySearchState
import si.goat.mobile.features.library.memory.LibrarySegment
import si.goat.mobile.features.library.memory.filterLibraryProjects
import si.goat.mobile.features.library.memory.libraryFilesEmptyState

class LibraryRulesTest {
    @Test fun defaultAndSearchFollowSelectedSegment() {
        val state = LibrarySearchState()
        assertEquals(listOf(LibrarySegment.FILES, LibrarySegment.MEMORY, LibrarySegment.ARTIFACTS), LibrarySegment.entries)
        assertEquals(LibrarySegment.MEMORY, state.segment)
        assertEquals("Filter memory files", state.placeholder)
        state.toggleSearch()
        state.query = "draft"
        state.segment = LibrarySegment.FILES
        assertEquals("Filter projects by name or path", state.placeholder)
        state.toggleSearch()
        assertFalse(state.searchOpen)
        assertEquals("", state.query)
    }

    @Test fun filtersProjectsByNameOrPathIgnoringCase() {
        val projects = listOf(LibraryProject("m", "1", "Alpha", "/work/one", 1), LibraryProject("m", "2", "Beta", "/work/Two", 0))
        assertEquals(listOf(projects[0]), filterLibraryProjects(projects, " ALP "))
        assertEquals(listOf(projects[1]), filterLibraryProjects(projects, "two"))
    }

    @Test fun filesEmptyStateDistinguishesPairRemoteEmptyAndSearch() {
        assertEquals(FilesEmptyState.PAIR, libraryFilesEmptyState(false, false, 0, ""))
        assertEquals(FilesEmptyState.REMOTE, libraryFilesEmptyState(false, true, 0, ""))
        assertEquals(FilesEmptyState.EMPTY, libraryFilesEmptyState(true, false, 0, "query"))
        assertEquals(FilesEmptyState.NO_MATCH, libraryFilesEmptyState(true, false, 2, "query"))
    }
}
