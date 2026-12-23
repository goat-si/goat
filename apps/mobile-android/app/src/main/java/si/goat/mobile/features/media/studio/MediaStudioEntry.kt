package si.goat.mobile.features.media.studio

import si.goat.mobile.features.git.LiveHostRuntimeRegistry
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.media.LiveMediaHostCalls
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.media.MediaBinaryPayload
import si.goat.mobile.core.media.MediaByteStream
import si.goat.mobile.core.media.MediaCapabilitiesResponse
import si.goat.mobile.core.media.MediaEditImageArgs
import si.goat.mobile.core.media.MediaGenerateImageArgs
import si.goat.mobile.core.media.MediaGenerateVideoArgs
import si.goat.mobile.core.media.MediaGenerationResult
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.MediaInputUploadResult
import si.goat.mobile.core.media.MediaLibraryItem
import si.goat.mobile.core.media.MediaLibraryPage
import si.goat.mobile.core.media.MediaLibraryQuery
import si.goat.mobile.core.media.MediaLibraryUpdateArgs
import si.goat.mobile.core.media.MediaStudioMode

/**
 * Media Studio opens for an environment the phone knows: paired, or the one it is connected to. Otherwise RN shows
 * "Connect a host" (MobileMediaStudioScreen.tsx:107-129, pass-7 N8-303).
 */
fun mediaStudioHostKnown(
    environmentId: String,
    hostIds: List<String>,
    connectedEnvironmentId: String?,
): Boolean = environmentId.isNotBlank() &&
    (environmentId in hostIds || connectedEnvironmentId == environmentId)

/**
 * A reference photo picked on the phone keeps its local URI, which is read on the phone; host media paths come from
 * the host (RN MobileMediaPromptCapsule.tsx:44-57,76-87, pass-7 N8-302).
 */
fun isDeviceMediaUri(path: String): Boolean {
    val scheme = path.substringBefore(':', missingDelimiterValue = "").lowercase()
    return scheme == "content" || scheme == "file"
}

/** What a computer reached through another one can make in Media Studio: new images from text. */
internal fun relayedMediaDraft(draft: MediaStudioDraft): MediaStudioDraft =
    withMediaStudioMode(draft, MediaStudioMode.IMAGE).let {
        if (it.references.isEmpty() && it.maskPath == null) it else it.copy(references = emptyList(), maskPath = null)
    }

/** The calls of a studio for [environmentId]: through the computer [relayedBy] when the phone does not reach it directly. */
internal fun mediaCallsFor(client: GoatCoreClient, environmentId: String, relayedBy: String?, refusal: String): MediaHostCalls =
    if (relayedBy != null && LiveHostRuntimeRegistry.reachesLiveHosts(client)) {
        FleetRoutedMediaHostCalls(client, environmentId, LiveMediaHostCalls.encodeFleetTarget(relayedBy, environmentId), refusal)
    } else {
        client
    }

/**
 * Rewrites fleet-relayed Media Studio calls for [peerEnvironmentId] to the hub-encoded wire target
 * understood by [si.goat.mobile.core.media.LiveMediaHostCalls], keeping draft/cache keys scoped to the peer.
 *
 * The relaying computer passes on only reads and new images (media_gen_http.rs handle_capabilities, handle_generate_image).
 * It runs every other route itself, so a key, a switch, a deletion, an edit or a video for the peer would land on the
 * relaying computer. Those are refused here with [refusal], as iOS does (LiveGoatCoreClient+MediaStudio.swift).
 */
internal class FleetRoutedMediaHostCalls(
    internal val delegate: MediaHostCalls,
    internal val peerEnvironmentId: String,
    internal val wireTarget: String,
    private val refusal: String = "Pair directly with this computer to use this Media Studio action.",
) : MediaHostCalls {
    private fun route(envId: String): String = if (envId == peerEnvironmentId) wireTarget else envId

    /** Runs [call] for a computer this phone is paired with; refuses it for the peer before anything is sent. */
    private suspend fun <T> directOnly(envId: String, call: suspend () -> CoreValueResult<T>): CoreValueResult<T> =
        if (envId == peerEnvironmentId || envId == wireTarget) {
            CoreValueResult.Failure(refusal, isUnavailable = true, errorCode = "direct_pairing_required")
        } else {
            call()
        }

    override suspend fun fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery): CoreValueResult<MediaLibraryPage> =
        delegate.fetchMediaLibrary(route(environmentId), query)

    override suspend fun updateMediaItem(environmentId: String, itemId: String, args: MediaLibraryUpdateArgs): CoreValueResult<MediaLibraryItem> =
        directOnly(environmentId) { delegate.updateMediaItem(environmentId, itemId, args) }

    override suspend fun deleteMediaItem(environmentId: String, itemId: String): CoreValueResult<Unit> =
        directOnly(environmentId) { delegate.deleteMediaItem(environmentId, itemId) }

    override suspend fun uploadMediaInput(environmentId: String, bytes: ByteArray, mimeType: String): CoreValueResult<MediaInputUploadResult> =
        directOnly(environmentId) { delegate.uploadMediaInput(environmentId, bytes, mimeType) }

    override suspend fun fetchMediaCapabilities(environmentId: String): CoreValueResult<MediaCapabilitiesResponse> =
        delegate.fetchMediaCapabilities(route(environmentId))

    override suspend fun setMediaProviderEnabled(environmentId: String, provider: String, enabled: Boolean): CoreValueResult<MediaCapabilitiesResponse> =
        directOnly(environmentId) { delegate.setMediaProviderEnabled(environmentId, provider, enabled) }

    override suspend fun saveMediaProviderKey(environmentId: String, provider: String, apiKey: String): CoreValueResult<MediaCapabilitiesResponse> =
        directOnly(environmentId) { delegate.saveMediaProviderKey(environmentId, provider, apiKey) }

    override suspend fun deleteMediaProviderKey(environmentId: String, provider: String): CoreValueResult<MediaCapabilitiesResponse> =
        directOnly(environmentId) { delegate.deleteMediaProviderKey(environmentId, provider) }

    override suspend fun generateMediaImage(environmentId: String, args: MediaGenerateImageArgs): CoreValueResult<MediaGenerationResult> =
        delegate.generateMediaImage(route(environmentId), args)

    override suspend fun editMediaImage(environmentId: String, args: MediaEditImageArgs): CoreValueResult<MediaGenerationResult> =
        directOnly(environmentId) { delegate.editMediaImage(environmentId, args) }

    override suspend fun generateMediaVideo(environmentId: String, args: MediaGenerateVideoArgs): CoreValueResult<MediaGenerationResult> =
        directOnly(environmentId) { delegate.generateMediaVideo(environmentId, args) }

    override suspend fun fetchMediaBytes(environmentId: String, urlPath: String): CoreValueResult<MediaBinaryPayload> =
        delegate.fetchMediaBytes(route(environmentId), urlPath)

    override suspend fun openMediaStream(environmentId: String, urlPath: String): CoreValueResult<MediaByteStream> =
        delegate.openMediaStream(route(environmentId), urlPath)
}
