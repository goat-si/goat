package si.goat.mobile.core.media

/**
 * Models behind the rich renderers and artifacts (lane A12). Field names follow the RN client:
 * `features/artifacts/artifactsModel.ts` for artifacts, `features/threads/turnArtifactCards.logic.ts`
 * for feed artifact chips, and the asset resources the feed renders (`MessageAttachments.tsx`).
 */

/** RN `ArtifactRecord` (artifactsModel.ts:7-18). `kind` is html, markdown, svg, mermaid, chart_json, code or another host kind. */
data class ArtifactRecord(
    val artifactId: String,
    val title: String,
    val kind: String,
    val latestVersion: Int,
    val latestVersionId: String,
    val updatedAtMs: Long,
    val createdAtMs: Long,
    val starred: Boolean = false,
    val versionCount: Int? = null,
    val pinnedCount: Int? = null,
)

/** RN `ArtifactVersionRecord` (artifactsModel.ts:20-29). */
data class ArtifactVersionRecord(
    val artifactId: String,
    val version: Int,
    val versionId: String,
    val contentSha256: String,
    val rawBytes: Long,
    val pinned: Boolean,
    val change: String,
    val createdAtMs: Long,
)

/** RN `ArtifactDetail`: the record and its versions, newest first (artifactsModel.ts:31-35). */
data class ArtifactDetail(
    val artifact: ArtifactRecord,
    val versions: List<ArtifactVersionRecord>,
)

/** RN `ArtifactText` (artifactsModel.ts:37-41). */
data class ArtifactText(
    val artifact: ArtifactRecord,
    val version: ArtifactVersionRecord,
    val text: String,
)

/** RN `ArtifactWrite` (artifactsModel.ts:43-47), the answer of a restore. */
data class ArtifactWrite(
    val artifact: ArtifactRecord,
    val version: ArtifactVersionRecord,
    val replayed: Boolean,
)

/** RN `ArtifactDeleted` (artifactsModel.ts:49-52). */
data class ArtifactDeleted(
    val artifact: ArtifactRecord,
    val replayed: Boolean,
)

/** RN `ArtifactListRead`: every listed artifact, and whether the read reached the host's last page. */
data class ArtifactListRead(
    val records: List<ArtifactRecord>,
    val complete: Boolean,
)

/**
 * A host failure as the RN screens read it: the `_tag`, `code` or `reason` string (`queryFailureMatches`,
 * persistence/queryDenied.ts) and the host's message, which RN shows when it is not blank
 * (`artifactsErrorMessage`, artifactsClient.ts:34-41). A local failure (not connected, not attached) has
 * no message, so the screen shows its own words.
 */
data class HostCallError(
    val code: String? = null,
    val message: String? = null,
) {
    /** RN `queryDenied` (persistence/queryDenied.ts). */
    val isDenied: Boolean get() = code in DENIED_CODES

    /** RN `stopOnMissing` codes (ArtifactsBrowser.tsx:267-268). */
    val isNotFound: Boolean get() = code in NOT_FOUND_CODES

    /** RN `isPinLimitError` (artifactsClient.ts:44-50). */
    val isPinLimit: Boolean get() = listOfNotNull(code, message).any { it.contains("pinned_version_limit_exceeded") }

    /** RN restore conflict check (ArtifactsBrowser.tsx:452-453). */
    val isVersionConflict: Boolean get() = listOfNotNull(code, message).any { it.contains("version_conflict") }

    /** The host's own words, else null (`artifactsErrorMessage`). */
    val displayMessage: String? get() = message?.trim()?.takeIf { it.isNotEmpty() }

    companion object {
        const val NOT_ATTACHED = "not_attached"
        const val NOT_CONNECTED = "not_connected"
        const val BAD_ANSWER = "bad_answer"

        val notAttached = HostCallError(code = NOT_ATTACHED)

        val DENIED_CODES: Set<String> = setOf(
            "EnvironmentAuthorizationError", "permission", "authentication", "access_denied", "forbidden",
            "unauthorized", "unauthenticated", "authentication_required", "cli_unauthenticated",
            "cli-unauthenticated", "permission_denied", "not_authorized",
        )
        val NOT_FOUND_CODES: Set<String> = setOf("not_found", "artifact_not_found", "not-found", "version_not_found",
            "attachment_not_found", "asset_not_found")
    }
}

/** The answer of a rich-content host call: a value, or the host failure. */
sealed interface HostCallResult<out T> {
    data class Success<T>(val value: T) : HostCallResult<T>
    data class Failure(val error: HostCallError) : HostCallResult<Nothing>
}

/**
 * The device key-value store RN keeps offline artifact copies in (`HotShellKvStore`,
 * artifactsCache.ts). Reads are synchronous, as in RN. The live client backs it with its encrypted
 * paired-display store; the screens never persist anything themselves.
 */
interface ArtifactKeyValueStore {
    fun read(key: String): String?
    fun write(key: String, value: String)
    fun remove(key: String)
    fun keys(prefix: String): List<String>
}

/** A machine's link as RN reads it from `workspace.environments[].connectionState` (ArtifactViewerScreen.tsx:67-70). */
enum class EnvironmentLinkPhase {
    CONNECTED,
    CONNECTING,
    RECONNECTING,
    DISCONNECTED,
    ;

    val isConnected: Boolean get() = this == CONNECTED

    /** The link is coming up: wait for it instead of reporting an error. */
    val isConnecting: Boolean get() = this == CONNECTING || this == RECONNECTING
}

/**
 * One artifact chip under a finished turn (RN `Target`, turnArtifactCards.logic.ts:6-12, after
 * `ArtifactChip` resolved a pending result, TurnArtifactChip.tsx:14-18). The host returns only targets
 * with an artifact id; RN hides the rest.
 */
data class TurnArtifactTarget(
    val key: String,
    val artifactId: String,
    val title: String?,
    val version: Int?,
)

/** A thread the phone holds (RN `ScopedThreadRef`): its environment and the id it is held under. */
data class HeldThreadRef(val environmentId: String, val threadId: String)

/**
 * Bytes of an image, attachment or file the feed opens, read through the host asset URL.
 *
 * @property sourceUrl The host asset URL the bytes came from, RN's preview `uri`, null when the
 * host does not give one.
 */
class HostMediaPayload(
    val name: String,
    val mimeType: String,
    val bytes: ByteArray,
    val sourceUrl: String? = null,
)

/** A message attachment as the feed shows it (RN `ChatAttachment`, MessageAttachments.tsx:216-262). */
data class MessageAttachmentRef(
    val attachmentId: String,
    val name: String,
    val mimeType: String,
    val sizeBytes: Long,
    /** The file on this phone, while its message has not left. The computer does not know [attachmentId] yet. */
    val localUri: String? = null,
)

/**
 * An MCP app the host resolved from the stored tool call (RN `mcpAppFromToolItem`, McpAppFullscreenScreen.tsx):
 * the server name the header shows, the frame URL of its HTML resource, the iframe `allow` list and the
 * https frame domains its CSP declares (RN `app.csp?.frameDomains`, McpAppWebView.tsx:752).
 */
data class McpAppDocument(
    val server: String,
    val frameUrl: String,
    val allow: String,
    val frameDomains: List<String> = emptyList(),
)

/** How an MCP app is shown (RN `displayMode`). */
enum class McpAppHostDisplayMode(val wire: String) { INLINE("inline"), FULLSCREEN("fullscreen") }

/**
 * RN `McpAppHostContext` (McpAppWebView.tsx:452-470): display mode and the modes on offer, the container size
 * (full screen: width and height; inline: width and the inline max height), theme and style variables, and the
 * mobile platform facts RN reports.
 */
data class McpAppHostContext(
    val displayMode: McpAppHostDisplayMode,
    val availableDisplayModes: List<McpAppHostDisplayMode> = listOf(McpAppHostDisplayMode.INLINE, McpAppHostDisplayMode.FULLSCREEN),
    val containerWidth: Int,
    val containerHeight: Int?,
    val containerMaxHeight: Int?,
    val theme: String,
    val styleVariables: Map<String, String>,
    val locale: String,
    val timeZone: String,
    val userAgent: String,
    val platform: String = "mobile",
    val touch: Boolean = true,
    val hover: Boolean = false,
)
