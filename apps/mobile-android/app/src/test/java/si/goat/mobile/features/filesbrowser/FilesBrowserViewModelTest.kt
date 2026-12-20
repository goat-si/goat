package si.goat.mobile.features.filesbrowser

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.devtools.files.FilePreviewLoadState
import si.goat.mobile.features.devtools.files.FilesBrowserViewModel
import si.goat.mobile.features.devtools.files.WorkspacePathValidator

@OptIn(ExperimentalCoroutinesApi::class)
class FilesBrowserViewModelTest {

    @Test
    fun treeBreadcrumbsPreviewFailClosedBinaryOversizedAndSearch() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val vm = FilesBrowserViewModel(threadId = "thread-m3b", coreClient = client, scope = backgroundScope)

        vm.load()
        assertFalse(vm.uiState.value.scopedEntries.isEmpty())
        assertEquals(listOf("Workspace"), vm.uiState.value.breadcrumbs.map { it.title })

        vm.navigateToDirectory("apps/mobile-ios")
        assertEquals(listOf("Workspace", "apps", "mobile-ios"), vm.uiState.value.breadcrumbs.map { it.title })
        assertTrue(vm.uiState.value.scopedEntries.all { it.path.startsWith("apps/mobile-ios/") })

        vm.openFilePreview("apps/mobile-ios/Package.swift")
        val textLoaded = vm.uiState.value.previewState as FilePreviewLoadState.Loaded
        assertFalse(textLoaded.result.meta.isBinary)
        assertFalse(textLoaded.result.meta.exceedsSizeLimit)
        assertEquals("swift", textLoaded.result.syntaxHint)
        assertEquals(6, textLoaded.result.slice?.lines?.size)

        vm.openFilePreview("assets/goat-icon.png")
        val binaryLoaded = vm.uiState.value.previewState as FilePreviewLoadState.Loaded
        assertTrue(binaryLoaded.result.meta.isBinary)
        assertNull(binaryLoaded.result.slice)

        vm.openFilePreview("fixtures/trace-dump.log")
        val largeLoaded = vm.uiState.value.previewState as FilePreviewLoadState.Loaded
        assertTrue(largeLoaded.result.meta.exceedsSizeLimit)
        assertTrue(largeLoaded.result.meta.totalBytes > largeLoaded.result.meta.maxPreviewBytes)
        assertNull(largeLoaded.result.slice)

        vm.updateSearchQuery("GoatTokens")
        assertTrue(vm.uiState.value.isSearchActive)
        assertEquals("GoatTokens.swift", vm.uiState.value.searchResults.first().name)
        vm.updateSearchQuery("")
        assertFalse(vm.uiState.value.isSearchActive)
        assertTrue(vm.uiState.value.searchResults.isEmpty())

        vm.navigateToDirectory("apps/mobile-ios")
        vm.navigateToDirectory("../etc")
        assertEquals("apps/mobile-ios", vm.uiState.value.currentDirectoryPath)
        assertTrue(vm.uiState.value.actionErrorMessage?.contains("traversal") == true)

        vm.openFilePreview("../etc/passwd")
        val traversalErr = vm.uiState.value.previewState as FilePreviewLoadState.Failed
        assertTrue(traversalErr.message.contains("traversal"))

        assertTrue(WorkspacePathValidator.validateRelativePath("apps\\secret", allowEmpty = false) != null)
        assertTrue(WorkspacePathValidator.validateRelativePath("apps/\u0000bad", allowEmpty = false) != null)

        vm.navigateToDirectory("")
        vm.refresh()
        assertEquals(listOf("Workspace"), vm.uiState.value.breadcrumbs.map { it.title })
    }
}
