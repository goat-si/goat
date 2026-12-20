package si.goat.mobile.ui.features.thread

import org.junit.Assert.*
import org.junit.Test
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.navigation.*
import si.goat.mobile.features.richcontent.genui.card.GenUiIntentKind
import si.goat.mobile.features.richcontent.genui.card.genUiCanHandleIntentKind
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.threads.detail.forReply
import si.goat.mobile.features.threads.detail.threadRichScope

class ThreadRichScopeTest {
    private val registry = GoatDestinationRegistry()
    private val navigator = GoatNavigator(GoatNavigationState(), registry)
    private val ref = GoatThreadRef("machine", "thread")
    private fun scope(operate: Boolean = true, online: Boolean = true) =
        threadRichScope(PreviewGoatCoreClient(), ref, "Local", operate, online, navigator)

    private fun RichContentScope.canHandle(kind: GenUiIntentKind) = genUiCanHandleIntentKind(
        kind, canOperateHost, onGenUiFollowUp != null, onGenUiComposerPrefill != null, onGenUiOpenFile != null,
    )

    @Test fun noHostActionUntilTheRouteIsRegisteredAndTheReplySettles() {
        assertFalse(scope().canHandle(GenUiIntentKind.OPEN_FILE))
        registry.register(GoatRouteName.ThreadFile) {}
        for (unavailable in listOf(scope(online = false), scope(operate = false), scope().forReply(true))) {
            assertFalse(unavailable.canOperateHost)
            assertFalse(unavailable.canHandle(GenUiIntentKind.OPEN_FILE))
            assertNull(unavailable.onGenUiOpenFile)
        }
        val reply = scope().forReply(false)
        assertTrue(reply.canHandle(GenUiIntentKind.OPEN_FILE))
        assertFalse(reply.canHandle(GenUiIntentKind.SEND_PROMPT))
        assertFalse(reply.canHandle(GenUiIntentKind.SUBMIT_FORM))
        assertFalse(reply.canHandle(GenUiIntentKind.RUN_COMMAND_PROPOSAL))
    }

    @Test fun fileActionStaysOnTheReplyMachineAndCarriesTheLine() {
        registry.register(GoatRouteName.ThreadFile) {}
        val open = requireNotNull(scope().onGenUiOpenFile)
        open("../outside", 3)
        assertNull(navigator.topRoute)
        open("src/main.kt", 17)
        val route = navigator.topRoute as GoatRoute.ThreadFile
        assertEquals(ref, route.scope.threadRef)
        assertEquals(listOf("src", "main.kt"), route.path)
        assertEquals(17, route.line)
    }
}
