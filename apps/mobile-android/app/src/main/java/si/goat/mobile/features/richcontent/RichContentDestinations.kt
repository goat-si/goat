package si.goat.mobile.features.richcontent

import android.content.Context
import android.content.ContextWrapper
import android.net.Uri
import androidx.activity.ComponentActivity
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.ViewModelProvider
import java.io.File
import java.util.UUID
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.artifacts.ArtifactViewerScreen
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.mcpapp.McpAppFullscreenScreen
import si.goat.mobile.features.richcontent.media.AttachmentDraftTarget
import si.goat.mobile.features.richcontent.media.AttachmentFileScreen
import si.goat.mobile.features.richcontent.media.NewTaskAttachmentSource
import si.goat.mobile.features.richcontent.media.ThreadAttachmentDraftTargets
import si.goat.mobile.features.threads.attach.CandidateAttachmentInput
import si.goat.mobile.features.threads.attach.resolve
import si.goat.mobile.features.threads.attach.validatePickedFileCandidates
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.appendDraftFiles
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.WorkspaceTabViewModelsHolder

/**
 * Lane A12's screens behind RN routes: `ArtifactViewer` (Stack.tsx:667-674, a card with its own app bar on
 * Android), `ThreadAttachment` (Stack.tsx:972-976) and `ThreadMcpApp` (Stack.tsx:963-971, a full-screen
 * modal). Called with one line from `registerWorkspaceDestinations`.
 * [threadDraftTargets] gives a thread attachment's ZIP entries "Add to chat". Without it they go to the composer
 * draft of that thread.
 */
internal fun GoatDestinationRegistry.registerRichContentDestinations(
    host: GoatRichContentHost,
    threadDraftTargets: ThreadAttachmentDraftTargets? = null,
    workspace: StateFlow<WorkspaceSnapshot>? = null,
) {
    // The workspace names the paired machines, so a viewer opened from a link without a name shows the machine's own.
    register(GoatRouteName.ArtifactViewer) { route -> ArtifactViewerScreen(route as GoatRoute.ArtifactViewer, host, workspace) }
    register(GoatRouteName.ThreadAttachment) { route ->
        val attachment = route as GoatRoute.ThreadAttachment
        val targets = threadDraftTargets ?: rememberComposerDraftTargets(host)
        AttachmentFileScreen(attachment, host, draftTarget = remember(targets, attachment.ref) { targets.forThread(attachment.ref) })
    }
    register(GoatRouteName.ThreadMcpApp) { route -> McpAppFullscreenScreen(route as GoatRoute.ThreadMcpApp, host) }
}

/** The drafts the thread screens type in, which the shell keeps above activity recreation. */
@Composable
private fun rememberComposerDraftTargets(host: GoatRichContentHost): ThreadAttachmentDraftTargets {
    val context = LocalContext.current
    return remember(context, host) {
        val client = host as? GoatCoreClient ?: return@remember ThreadAttachmentDraftTargets.None
        val activity = generateSequence(context) { (it as? ContextWrapper)?.baseContext }.filterIsInstance<ComponentActivity>().firstOrNull()
            ?: return@remember ThreadAttachmentDraftTargets.None
        val drafts = ViewModelProvider(activity)[WorkspaceTabViewModelsHolder::class.java].draftStore(client)
        ThreadAttachmentDraftTargets { ref ->
            ComposerDraftTarget(context.applicationContext, client, drafts, ref.environmentId, client.threadKey(ref.environmentId, ref.threadId))
        }
    }
}

/**
 * Adds a file to one thread's composer draft under the composer's own limits. The draft outlives this screen and the
 * app process, so the bytes are kept in the app's files until the message is sent.
 */
private class ComposerDraftTarget(
    private val context: Context,
    private val client: GoatCoreClient,
    private val drafts: ThreadDraftStore,
    private val environmentId: String,
    private val threadKey: String,
) : AttachmentDraftTarget {
    override suspend fun addFile(name: String, mimeType: String, bytes: ByteArray): String? {
        val capability = (client.getComposerFileAttachmentCapability(environmentId) as? CoreValueResult.Success)?.value
        val maxBytes = capability?.takeIf { it.supported && it.attachmentUploadsEnabled }?.maxUploadBytes
        val file = newAttachmentFile()
        val candidate = CandidateAttachmentInput(
            id = "att-zip-${UUID.randomUUID()}",
            name = attachmentName(name),
            uriString = Uri.fromFile(file).toString(),
            mimeType = mimeType,
            sizeBytes = bytes.size.toLong(),
        )
        fun outcome() = validatePickedFileCandidates(drafts.get(threadKey).attachments.size, maxBytes, listOf(candidate))
        outcome().error?.let { return it.resolve(context.resources) }
        requireNotNull(file.parentFile).mkdirs()
        var error: String? = null
        var added = false
        try {
            file.writeBytes(bytes)
            // Checked again with the draft locked: another file can have taken the last place meanwhile.
            drafts.mutate(threadKey) { draft ->
                val checked = validatePickedFileCandidates(draft.attachments.size, maxBytes, listOf(candidate))
                error = checked.error?.resolve(context.resources)
                added = error == null
                if (added) draft.appendDraftFiles(checked.accepted) else draft
            }
        } finally {
            if (!added) file.delete()
        }
        return error
    }

    /** A host refuses names over 255 characters, so a longer one is cut before its extension. */
    private fun attachmentName(path: String): String {
        val name = File(path).name.ifBlank { "file" }
        if (name.length <= MAX_NAME_LENGTH) return name
        val extension = name.substringAfterLast('.', "").takeIf { it.length in 1..MAX_EXTENSION_LENGTH }?.let { ".$it" }.orEmpty()
        return name.take(MAX_NAME_LENGTH - extension.length) + extension
    }

    /** Named by id, since a name from an archive can be too long for a file. Device backups leave this folder out. */
    private fun newAttachmentFile(): File {
        val root = File(context.noBackupFilesDir, "composer-attachments")
        val oldest = System.currentTimeMillis() - KEEP_ATTACHMENTS_MS
        root.listFiles()?.filter { it.lastModified() < oldest }?.forEach { it.delete() }
        return File(root, UUID.randomUUID().toString())
    }

    private companion object {
        const val MAX_NAME_LENGTH = 255
        const val MAX_EXTENSION_LENGTH = 16

        /** Sent files are not needed again; a draft older than this loses its ZIP files. */
        const val KEEP_ATTACHMENTS_MS = 30L * 24 * 60 * 60 * 1000
    }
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
