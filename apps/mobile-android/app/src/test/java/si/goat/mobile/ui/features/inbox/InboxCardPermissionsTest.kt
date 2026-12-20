package si.goat.mobile.ui.features.inbox

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test
import si.goat.mobile.features.inbox.InboxHandoffAction
import si.goat.mobile.features.inbox.InboxHandoffKind
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.inbox.acceptsSecret
import si.goat.mobile.features.inbox.allowsHandoff
import si.goat.mobile.features.inbox.InboxQueueState
import si.goat.mobile.features.inbox.InboxQueueViewModel

@OptIn(ExperimentalCoroutinesApi::class)
class InboxCardPermissionsTest {
    @Test fun firstFocusDoesNotSubmitAndStaleProvidersCannotAnswer() = runTest {
        val client = PreviewGoatCoreClient()
        val vm = InboxQueueViewModel(client, backgroundScope)
        val item = client.inboxQueue.value.items.single { it.kind == InboxQueueKind.SECRET }
        vm.markSecretOpened(item)
        runCurrent()
        val opened = client.inboxQueue.value.items.single { it.id == item.id }
        assertFalse(opened.secretPendingHandoff)
        val reference = InboxSecretReply.Reference("demo", "op://sample/entry/field")
        assertTrue(opened.acceptsSecret(reference))
        assertFalse(opened.acceptsSecret(InboxSecretReply.Reference("demo", "invalid")))
        assertFalse(opened.acceptsSecret(InboxSecretReply.Reference("other", "op://sample/entry/field")))
        assertFalse(opened.copy(paused = true).acceptsSecret(reference))
        assertFalse(opened.copy(secretKind = InboxSecretKind.LOGIN).acceptsSecret(reference))
        client.setPreviewInboxQueue(InboxQueueSnapshot(listOf(opened.copy(secretProviders = emptyList()))))
        vm.secret(opened, reference)
        runCurrent()
        assertEquals(1, client.inboxQueue.value.items.size)
        var cleared = false
        vm.secret(opened, InboxSecretReply.Decline()) { cleared = true }
        runCurrent()
        assertTrue(cleared)
        assertTrue(client.inboxQueue.value.items.isEmpty())
    }

    @Test fun computerAccessNeedsTargetPermissionReviewAndExplicitScope() = runTest {
        val client = PreviewGoatCoreClient()
        val original = client.inboxQueue.value.items.single { it.kind == InboxQueueKind.HANDOFF }
        val request = original.copy(handoffKind = InboxHandoffKind.COMPUTER_APPS, handoffApps = listOf("Editor"),
            handoffActions = InboxHandoffAction.entries.toSet())
        assertFalse(request.allowsHandoff(InboxHandoffAction.OPENED))
        val permitted = request.copy(handoffCanTarget = true)
        assertTrue(permitted.allowsHandoff(InboxHandoffAction.OPENED))
        assertFalse(permitted.allowsHandoff(InboxHandoffAction.ALLOW_ALWAYS))
        val reviewed = permitted.copy(handoffOpened = true)
        assertFalse(reviewed.allowsHandoff(InboxHandoffAction.COMPLETED))
        assertFalse(reviewed.allowsHandoff(InboxHandoffAction.CANCELLED))
        assertTrue(reviewed.allowsHandoff(InboxHandoffAction.ALLOW_SESSION))
        assertTrue(reviewed.allowsHandoff(InboxHandoffAction.ALLOW_ALWAYS))
        assertFalse(reviewed.copy(handoffCanTarget = false).allowsHandoff(InboxHandoffAction.ALLOW_ALWAYS))
        assertFalse(reviewed.copy(paused = true).allowsHandoff(InboxHandoffAction.ALLOW_SESSION))
    }

    @Test fun filteredFocusAdvancesOnlyWithinTheCurrentMachineAndKind() {
        val items = PreviewGoatCoreClient().inboxQueue.value.items
        val state = InboxQueueState(items = items, selectedMachineId = "host-cc03-ts")
        assertEquals(listOf("handoff", "secret", "decision"), state.focusOrder(listOf("decision")).map { it.id })
        assertEquals("secret", state.copy(selectedKind = InboxQueueKind.SECRET).focusOrder(emptyList()).single().id)
    }
}
