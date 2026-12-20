package si.goat.mobile.features.richcontent

import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.features.artifacts.ArtifactViewerScreen
import si.goat.mobile.features.devtools.mcpapp.McpAppFullscreenScreen
import si.goat.mobile.features.richcontent.media.AttachmentFileScreen
import si.goat.mobile.features.richcontent.media.NewTaskAttachmentSource
import si.goat.mobile.features.richcontent.media.ThreadAttachmentDraftTargets
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName

/**
 * Lane A12's screens behind RN routes: `ArtifactViewer` (Stack.tsx:667-674, a card with its own app bar on
 * Android), `ThreadAttachment` (Stack.tsx:972-976) and `ThreadMcpApp` (Stack.tsx:963-971, a full-screen
 * modal). Called with one line from `registerWorkspaceDestinations`.
 * [threadDraftTargets] gives a thread attachment's ZIP entries "Add to chat" into that thread's composer; the
 * composer lane supplies it, and without it the action stays hidden.
 */
internal fun GoatDestinationRegistry.registerRichContentDestinations(
    host: GoatRichContentHost,
    threadDraftTargets: ThreadAttachmentDraftTargets = ThreadAttachmentDraftTargets.None,
) {
    register(GoatRouteName.ArtifactViewer) { route -> ArtifactViewerScreen(route as GoatRoute.ArtifactViewer, host) }
    register(GoatRouteName.ThreadAttachment) { route ->
        val attachment = route as GoatRoute.ThreadAttachment
        AttachmentFileScreen(attachment, host, draftTarget = threadDraftTargets.forThread(attachment.ref))
    }
    register(GoatRouteName.ThreadMcpApp) { route -> McpAppFullscreenScreen(route as GoatRoute.ThreadMcpApp, host) }
}

/**
 * Registers `GoatRouteName.NewTaskAttachment` (`new/draft/attachments/:attachmentId`, Stack.tsx:879-883)
 * backed by lane A9's draft store ([NewTaskAttachmentSource]). Called by lane A9 alongside its new-task
 * destinations.
 */
fun GoatDestinationRegistry.registerNewTaskAttachmentDestination(source: NewTaskAttachmentSource) {
    register(GoatRouteName.NewTaskAttachment) { route ->
        AttachmentFileScreen(route as GoatRoute.NewTaskAttachment, source)
    }
}
