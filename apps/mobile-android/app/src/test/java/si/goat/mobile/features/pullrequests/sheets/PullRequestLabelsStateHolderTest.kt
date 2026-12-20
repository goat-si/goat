package si.goat.mobile.features.pullrequests.sheets

import si.goat.mobile.features.pullrequests.previewClientWithOfflineMachine
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.sheets.PullRequestLabelsStateHolder
import si.goat.mobile.features.prs.sheets.normalizePullRequestLabelHex

@OptIn(ExperimentalCoroutinesApi::class)
class PullRequestLabelsStateHolderTest {

    private val target6537 = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)

    @Test
    fun filtersByNameOrDescriptionInHostOrderAndTogglesLabels() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val client = previewClientWithOfflineMachine()
        val holder = PullRequestLabelsStateHolder(
            coreClient = client,
            target = target6537,
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        runCurrent()

        val originalOrder = holder.uiState.value.candidates.map { it.name }
        assertEquals(listOf("android", "needs review", "pen", "dependencies"), originalOrder)
        assertTrue(holder.uiState.value.allowed)
        assertNull(holder.uiState.value.readOnlyReason)

        val pen = holder.uiState.value.candidates.first { it.name == "pen" }
        assertFalse(pen.isApplied)
        holder.toggleLabel(pen)
        runCurrent()
        // Order must not change after toggling!
        assertEquals(originalOrder, holder.uiState.value.candidates.map { it.name })
        assertTrue(holder.uiState.value.candidates.first { it.name == "pen" }.isApplied)

        holder.updateQuery("relay")
        assertEquals(listOf("pen"), holder.uiState.value.candidates.map { it.name })
    }

    @Test
    fun rollsBackOptimisticSelectionOnFailure() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val delegate = previewClientWithOfflineMachine()
        val client = object : GoatCoreClient by delegate {
            override suspend fun setPullRequestLabels(
                ref: PullRequestRef,
                labels: List<String>,
                applied: Boolean,
            ): CoreValueResult<Unit> = CoreValueResult.Failure("Permission denied")
        }
        val holder = PullRequestLabelsStateHolder(
            coreClient = client,
            target = target6537,
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        runCurrent()

        val pen = holder.uiState.value.candidates.first { it.name == "pen" }
        holder.toggleLabel(pen)
        runCurrent()

        assertNull(holder.uiState.value.pending)
        assertFalse(holder.uiState.value.candidates.first { it.name == "pen" }.isApplied)
        assertEquals("Permission denied", holder.uiState.value.actionError)
    }

    @Test
    fun reportsReadOnlyReasonWhenTriageAccessMissing() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val delegate = previewClientWithOfflineMachine()
        val client = object : GoatCoreClient by delegate {
            override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> {
                val base = (delegate.loadPullRequestDetail(ref) as CoreValueResult.Success).value
                return CoreValueResult.Success(
                    base.copy(viewerPermissions = base.viewerPermissions.copy(labels = false)),
                )
            }
        }
        val holder = PullRequestLabelsStateHolder(
            coreClient = client,
            target = target6537,
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        runCurrent()

        assertFalse(holder.uiState.value.allowed)
        assertEquals(
            "Changing labels needs triage access on this repository.",
            holder.uiState.value.readOnlyReason,
        )
    }

    @Test
    fun parsesHexLabelColorStrictly() {
        assertEquals("#3DDC84", normalizePullRequestLabelHex("3DDC84"))
        assertEquals("#3DDC84", normalizePullRequestLabelHex("#3DDC84"))
        assertNull(normalizePullRequestLabelHex("xyz"))
        assertNull(normalizePullRequestLabelHex(null))
    }
}
