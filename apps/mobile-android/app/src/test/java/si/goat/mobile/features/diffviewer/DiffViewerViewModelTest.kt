package si.goat.mobile.features.diffviewer

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.devtools.diff.DiffReviewFilter
import si.goat.mobile.features.devtools.diff.DiffViewerLoadState
import si.goat.mobile.features.devtools.diff.DiffViewerViewModel

@OptIn(ExperimentalCoroutinesApi::class)
class DiffViewerViewModelTest {

    @Test
    fun loadsScopeFiltersFilesTogglesReviewedCopiesUnifiedDiffAndShowsReviewComments() =
        runTest(UnconfinedTestDispatcher()) {
            val client = PreviewGoatCoreClient()
            val vm = DiffViewerViewModel(threadId = "thread-m3b", coreClient = client, scope = backgroundScope)

            vm.load()
            assertEquals(DiffScope.WORKING_TREE, vm.uiState.value.snapshot?.scope)
            assertEquals(4, vm.uiState.value.snapshot?.totalFiles)
            assertEquals(1, vm.uiState.value.snapshot?.reviewedFiles)
            assertEquals(
                "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift",
                vm.uiState.value.selectedFilePath,
            )
            assertEquals(2, vm.uiState.value.selectedFileDetail?.hunks?.size)
            assertEquals(2, vm.uiState.value.reviewComments.size)

            val firstHunk = vm.uiState.value.selectedFileDetail!!.hunks.first()
            val hunkComments = vm.commentsFor(firstHunk)
            assertEquals(1, hunkComments.size)
            assertEquals("Reviewer", hunkComments.first().author)

            val boundaryHunk = si.goat.mobile.features.devtools.DiffHunkItem(
                id = "hunk-boundary",
                header = "@@ -80,4 +80,4 @@",
                oldStart = 80,
                oldCount = 4,
                newStart = 80,
                newCount = 4,
                lines = emptyList(),
            )
            assertTrue(vm.commentsFor(boundaryHunk).isEmpty())

            vm.toggleHunkExpanded(firstHunk.id)
            assertTrue(firstHunk.id in vm.uiState.value.collapsedHunkIds)
            vm.setAllHunksExpanded(false)
            assertTrue(vm.uiState.value.areAllHunksCollapsed)
            vm.setAllHunksExpanded(true)
            assertFalse(vm.uiState.value.areAllHunksCollapsed)

            val copiedFile = vm.copySelectedFileDiff()
            assertNotNull(copiedFile)
            assertTrue(copiedFile!!.contains("+++ b/apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift"))
            assertTrue(copiedFile.contains("+    public let diffAddForeground: GoatHexColor"))

            val copiedHunk = vm.copyHunk(firstHunk)
            assertTrue(copiedHunk.startsWith("@@ -80,6 +80,11 @@"))

            vm.updateSearchQuery("Terminal")
            assertEquals(
                listOf("apps/mobile-ios/Sources/Features/Terminal/TerminalViewModel.swift"),
                vm.uiState.value.filteredFiles.map { it.path },
            )
            vm.resetFilters()
            vm.selectReviewFilter(DiffReviewFilter.REVIEWED)
            assertEquals(1, vm.uiState.value.filteredFiles.size)
            vm.selectReviewFilter(DiffReviewFilter.UNREVIEWED)
            assertEquals(3, vm.uiState.value.filteredFiles.size)

            vm.toggleReviewed("apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift")
            assertEquals(2, vm.uiState.value.snapshot?.reviewedFiles)
            vm.toggleReviewed("apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift")
            assertEquals(1, vm.uiState.value.snapshot?.reviewedFiles)

            vm.loadFile("apps/mobile-ios/SupportingFiles/goat-mark.png")
            assertEquals(true, vm.uiState.value.selectedFileDetail?.summary?.isBinary)
            assertTrue(vm.uiState.value.selectedFileDetail?.hunks?.isEmpty() == true)

            vm.loadFile("apps/mobile-ios/Generated/uniffi_bindings_dump.swift")
            assertEquals(true, vm.uiState.value.selectedFileDetail?.summary?.isTruncated)
            assertNotNull(vm.uiState.value.selectedFileDetail?.truncationReason)

            vm.selectScope(DiffScope.STAGED)
            assertEquals(DiffScope.STAGED, vm.uiState.value.snapshot?.scope)
            assertEquals(1, vm.uiState.value.snapshot?.totalFiles)
        }

    @Test
    fun surfacesOfflineErrorsAndUnboundClientFailsClosed() = runTest(UnconfinedTestDispatcher()) {
        val preview = PreviewGoatCoreClient()
        preview.setOfflineMode(true)
        val offlineVm = DiffViewerViewModel(coreClient = preview, scope = backgroundScope)
        offlineVm.load()
        assertTrue(offlineVm.uiState.value.snapshotState is DiffViewerLoadState.Failed)

        val unboundVm = DiffViewerViewModel(coreClient = UnboundGoatCoreClient(), scope = backgroundScope)
        unboundVm.load()
        val failed = unboundVm.uiState.value.snapshotState as? DiffViewerLoadState.Failed
        assertNotNull(failed)
        assertTrue(failed!!.message.contains("not linked"))
    }
}
