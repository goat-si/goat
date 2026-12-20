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
import si.goat.mobile.features.prs.data.PullRequestEditComment
import si.goat.mobile.features.prs.data.PullRequestEditField
import si.goat.mobile.features.prs.data.PullRequestEditableCommentKind
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.sheets.PullRequestEditStateHolder

@OptIn(ExperimentalCoroutinesApi::class)
class PullRequestEditStateHolderTest {

    private val target6537 = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
    private val offlineTarget = PullRequestTarget("host-cc03-ts", "proj-goat", "goat-si/goat", 6537)

    @Test
    fun editsTitleValidatesBlankAndSavesTrimmedTitle() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val client = previewClientWithOfflineMachine()
        var dismissed = false
        val holder = PullRequestEditStateHolder(
            coreClient = client,
            target = target6537,
            field = PullRequestEditField.TITLE,
            comment = null,
            scope = backgroundScope,
            dispatcher = dispatcher,
            onDismiss = { dismissed = true },
        )
        runCurrent()

        assertFalse(holder.uiState.value.canSave)
        holder.updateValue("   ")
        assertTrue(holder.uiState.value.invalid)
        assertFalse(holder.uiState.value.canSave)

        holder.updateValue("  Updated Android PR title  ")
        assertTrue(holder.uiState.value.canSave)
        holder.save()
        runCurrent()

        assertTrue(dismissed)
        val updated = (client.loadPullRequestDetail(target6537.ref) as CoreValueResult.Success).value
        assertEquals("Updated Android PR title", updated.title)
    }

    @Test
    fun editsCommentAndReportsReadOnlyReasonWhenDifferentAuthor() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val client = previewClientWithOfflineMachine()
        val ownComment = PullRequestEditComment("c1", PullRequestEditableCommentKind.ISSUE_COMMENT, "Before", "jun")
        var updatedBody: String? = null
        val delegate = previewClientWithOfflineMachine()
        val spyClient = object : GoatCoreClient by delegate {
            override suspend fun updatePullRequestComment(
                ref: PullRequestRef,
                commentId: String,
                kind: PullRequestEditableCommentKind,
                body: String,
            ): CoreValueResult<Unit> {
                updatedBody = body
                return CoreValueResult.Success(Unit)
            }
        }
        var dismissed = false
        val holder = PullRequestEditStateHolder(
            coreClient = spyClient,
            target = target6537,
            field = PullRequestEditField.COMMENT,
            comment = ownComment,
            scope = backgroundScope,
            dispatcher = dispatcher,
            onDismiss = { dismissed = true },
        )
        runCurrent()

        assertNull(holder.uiState.value.readOnlyReason)
        holder.updateValue("After edit")
        holder.save()
        runCurrent()
        assertTrue(dismissed)
        assertEquals("After edit", updatedBody)

        val otherComment = ownComment.copy(authorLogin = "mina")
        val readOnlyHolder = PullRequestEditStateHolder(
            coreClient = client,
            target = target6537,
            field = PullRequestEditField.COMMENT,
            comment = otherComment,
            scope = backgroundScope,
            dispatcher = dispatcher,
            onDismiss = {},
        )
        runCurrent()
        assertEquals("You can't edit this comment.", readOnlyHolder.uiState.value.readOnlyReason)
        assertFalse(readOnlyHolder.uiState.value.canSave)
    }

    @Test
    fun readOnlyReasonExplainsNoWriteScope() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val delegate = previewClientWithOfflineMachine()
        val client = object : GoatCoreClient by delegate {
            override suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> {
                val base = (delegate.loadPullRequestEnvironments() as CoreValueResult.Success).value
                return CoreValueResult.Success(base.map { it.copy(canWriteSourceControl = false) })
            }
        }
        val holder = PullRequestEditStateHolder(
            coreClient = client,
            target = target6537,
            field = PullRequestEditField.BODY,
            comment = null,
            scope = backgroundScope,
            dispatcher = dispatcher,
            onDismiss = {},
        )
        runCurrent()

        assertEquals(
            "This device isn't allowed to change source control on this environment.",
            holder.uiState.value.readOnlyReason,
        )
    }

    @Test
    fun offlineEnvironmentSurfacesLoadError() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val holder = PullRequestEditStateHolder(
            coreClient = previewClientWithOfflineMachine(),
            target = offlineTarget,
            field = PullRequestEditField.BODY,
            comment = null,
            scope = backgroundScope,
            dispatcher = dispatcher,
            onDismiss = {},
        )
        runCurrent()
        assertEquals("This environment is offline.", holder.uiState.value.loadError)
    }

    @Test
    fun editsBodyAndKeepsErrorOpenWhenProviderRefuses() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val delegate = previewClientWithOfflineMachine()
        var fail = true
        val client = object : GoatCoreClient by delegate {
            override suspend fun updatePullRequest(
                input: si.goat.mobile.features.prs.data.PullRequestUpdateInput,
            ): CoreValueResult<Unit> = if (fail) {
                CoreValueResult.Failure("Server rejected update")
            } else {
                delegate.updatePullRequest(input)
            }
        }
        var dismissed = false
        val holder = PullRequestEditStateHolder(
            coreClient = client,
            target = target6537,
            field = PullRequestEditField.BODY,
            comment = null,
            scope = backgroundScope,
            dispatcher = dispatcher,
            onDismiss = { dismissed = true },
        )
        runCurrent()

        holder.updateValue("Updated markdown body")
        holder.save()
        runCurrent()
        assertFalse(dismissed)
        assertEquals("Server rejected update", holder.uiState.value.saveError)

        fail = false
        holder.save()
        runCurrent()
        assertTrue(dismissed)
        val updated = (delegate.loadPullRequestDetail(target6537.ref) as CoreValueResult.Success).value
        assertEquals("Updated markdown body", updated.body)
    }
}
