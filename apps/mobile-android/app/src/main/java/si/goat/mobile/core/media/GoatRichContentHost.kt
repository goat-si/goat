package si.goat.mobile.core.media

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.emptyFlow

/**
 * Host calls the rich renderers, artifact screens and MCP app screen need (lane A12). Every call has a
 * default that fails as not attached, so [UnboundGoatCoreClient] stays honest; [PreviewRichContentHost]
 * answers with demo data; the live client (M3-INT) overrides each call with the RN call site named on it.
 */
interface GoatRichContentHost {
    /** A machine's link phase. RN: `useWorkspaceState().environments[].connectionState` (ArtifactViewerScreen.tsx:67-70). */
    fun observeEnvironmentLink(environmentId: String): StateFlow<EnvironmentLinkPhase> = DISCONNECTED_LINK

    /**
     * A number for the connection that reaches [environmentId] now, and 0 while there is none. A new number means that whatever was
     * asked before gets no answer any more.
     */
    fun observeConnection(environmentId: String): Flow<Long> = emptyFlow()

    /** The machine's offline artifact store. RN: `openArtifactCache` (useArtifactCache.ts) over the paired display store. */
    suspend fun openArtifactCache(environmentId: String): HostCallResult<ArtifactKeyValueStore> = notAttached()

    /** RN `listArtifactsCommand` -> `goat2.artifactList`, every page (artifactsClient.ts:67-75). */
    suspend fun listArtifacts(environmentId: String): HostCallResult<ArtifactListRead> = notAttached()

    /** RN `getArtifactCommand` -> `goat2.artifactGet` (artifactsClient.ts:77-86). */
    suspend fun getArtifact(environmentId: String, artifactId: String): HostCallResult<ArtifactDetail> = notAttached()

    /** RN `readArtifactTextCommand` -> `goat2.artifactReadText` (artifactsClient.ts:88-103). */
    suspend fun readArtifactText(
        environmentId: String,
        artifactId: String,
        version: Int,
    ): HostCallResult<ArtifactText> = notAttached()

    /** RN `setArtifactPinnedCommand` -> `goat2.artifactSetPinned` (artifactsClient.ts:105-118). */
    suspend fun setArtifactPinned(
        environmentId: String,
        artifactId: String,
        version: Int,
        pinned: Boolean,
    ): HostCallResult<ArtifactDetail> = notAttached()

    /** RN `renameArtifactCommand` -> `goat2.artifactRename` (artifactsClient.ts:129-136). */
    suspend fun renameArtifact(
        environmentId: String,
        artifactId: String,
        title: String,
    ): HostCallResult<ArtifactDetail> = notAttached()

    /** RN `setArtifactStarredCommand` -> `goat2.artifactSetStarred` (artifactsClient.ts:156-163). */
    suspend fun setArtifactStarred(
        environmentId: String,
        artifactId: String,
        starred: Boolean,
    ): HostCallResult<ArtifactDetail> = notAttached()

    /** RN `deleteArtifactCommand` -> `goat2.artifactDelete` (artifactsClient.ts:120-127). */
    suspend fun deleteArtifact(
        environmentId: String,
        artifactId: String,
        expectedVersion: Int,
    ): HostCallResult<ArtifactDeleted> = notAttached()

    /** RN `restoreArtifactCommand` -> `goat2.artifactRestore` (artifactsClient.ts:138-145). */
    suspend fun restoreArtifactVersion(
        environmentId: String,
        artifactId: String,
        version: Int,
        expectedVersion: Int,
    ): HostCallResult<ArtifactWrite> = notAttached()

    /**
     * Artifact chips per finished assistant message, keyed by the feed item id of that message. RN derives
     * them from the turn's `dynamic_tool` items (`collectFeedTurnArtifacts`, turnArtifactCards.logic.ts:67-86)
     * and resolves pending results with `useTurnItemDetail` (TurnArtifactChip.tsx:14).
     */
    suspend fun loadTurnArtifacts(
        environmentId: String,
        threadId: String,
    ): HostCallResult<Map<String, List<TurnArtifactTarget>>> = notAttached()

    /**
     * The bytes of an image a reply's Markdown names (`![alt](src)`). RN resolves the source to a workspace
     * file or asset URL (`renderMarkdownMediaImage`, useThreadFeedMarkdown.tsx:403-430). [threadId] is null for
     * Markdown outside a thread, such as an artifact (RN `useMarkdownImageSource` with `threadId: null`,
     * useMarkdownImageSource.ts:26-60): the host then resolves the source against the machine alone.
     */
    suspend fun loadThreadImage(
        environmentId: String,
        threadId: String?,
        source: String,
    ): HostCallResult<HostMediaPayload> = notAttached()

    /**
     * The bytes of a message attachment. RN: `assetEnvironment.createUrl` for the `attachment` resource,
     * then a download (MessageAttachments.tsx:81-112, MessageAttachmentImage.tsx).
     */
    suspend fun loadThreadAttachment(
        environmentId: String,
        threadId: String?,
        attachmentId: String,
    ): HostCallResult<HostMediaPayload> = notAttached()

    /**
     * The MCP app a stored tool call produced. RN: `orchestrationEnvironment.turnItem` plus
     * `mcpAppFromToolItem` and the asset URL of its HTML resource (McpAppFullscreenScreen.tsx, McpAppWebView.tsx:300-316).
     */
    suspend fun resolveMcpApp(
        environmentId: String,
        threadId: String,
        itemId: String,
        revision: String?,
    ): HostCallResult<McpAppDocument> = notAttached()

    /**
     * Opens the MCP Apps host protocol for one app document. RN builds it with `makeMcpAppHost`
     * (McpAppWebView.tsx:480-650): tool calls, links, messages and downloads go through [McpAppBridge].
     * [conversationThreadId] is the validated conversation the app's model-context updates go to (RN passes
     * `conversationThreadId` into `updateModelContext`, McpAppWebView.tsx:555-563); the bridge supplies the
     * current display through [McpAppBridge.hostContext].
     */
    suspend fun openMcpAppSession(
        environmentId: String,
        threadId: String,
        conversationThreadId: String,
        itemId: String,
        bridge: McpAppBridge,
    ): HostCallResult<McpAppSession> = notAttached()

    /**
     * The thread whose requests close a full-screen MCP app: [requested] when it is [threadId] or a fork
     * descending from it, else [threadId] (RN `useConversationThreadId`, McpAppFullscreenScreen.tsx:26-59).
     * Without thread lineage the host cannot confirm descent, so the default is [threadId].
     */
    fun conversationThreadFor(environmentId: String, threadId: String, requested: String?): String = threadId

    /**
     * Whether the conversation thread waits for the person (a pending approval or user input). RN closes a
     * full-screen MCP app and refuses fullscreen while it does (McpAppFullscreenScreen.tsx:156-162,
     * McpAppWebView.tsx:568-575). A host with no thread state reports false.
     */
    fun observeAwaitingUser(environmentId: String, threadId: String): StateFlow<Boolean> = NOT_AWAITING

    /**
     * Every thread whose shell the phone holds, on every environment and machine (RN
     * `environmentThreadShells.threadRefsAtom`). Thread links resolve against them, so a link to a thread another
     * machine relays opens it under its machine-scoped id (mobileThreadLinks.ts). A host without thread shells
     * holds none, and links then open the id in the link's environment.
     */
    fun heldThreadRefs(): List<HeldThreadRef> = emptyList()

    /** The threads the phone holds that run on this session of the Codex app. */
    fun threadsOnCodexSession(session: String): List<HeldThreadRef> = emptyList()

    companion object {
        private val DISCONNECTED_LINK: StateFlow<EnvironmentLinkPhase> =
            MutableStateFlow(EnvironmentLinkPhase.DISCONNECTED).asStateFlow()
        private val NOT_AWAITING: StateFlow<Boolean> = MutableStateFlow(false).asStateFlow()

        fun <T> notAttached(): HostCallResult<T> = HostCallResult.Failure(HostCallError.notAttached)
    }
}

/** What the app screen does for the MCP app host protocol: post into the frame and ask the person. */
interface McpAppBridge {
    /** Posts a JSON-RPC message into the app frame (RN `window.__t3McpAppReceive`, McpAppWebView.tsx:483-486). */
    fun postToApp(message: String)

    /** RN `confirm(title, message, action)` (McpAppWebView.tsx:176-190); true when the person chose [action]. */
    suspend fun confirm(title: String, message: String, action: String): Boolean

    /** Opens an https link the app asked for, after the host confirmed it. */
    fun openLink(url: String): Boolean

    /** Shares a file the app asked to save (RN `downloadFile`, McpAppWebView.tsx:604-643). */
    fun shareFile(name: String, mimeType: String, bytes: ByteArray): Boolean

    /** RN `onExitFullscreen` when the app asks for inline display. */
    fun exitFullscreen()

    /**
     * The app's host context as it is now (RN `hostContext()`, McpAppWebView.tsx:452-470): read on each request,
     * so a switch between inline and full screen reaches the app.
     */
    fun hostContext(): McpAppHostContext
}

/** One open MCP app host session. */
interface McpAppSession {
    /** A message the frame posted, relayed by the outer page with its secret checked. */
    fun receive(message: String, userActivated: Boolean)

    fun close()
}
