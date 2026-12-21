package si.goat.mobile.features.media.studio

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

/**
 * Rewrites fleet-relayed Media Studio calls for [peerEnvironmentId] to the hub-encoded wire target
 * understood by [si.goat.mobile.core.media.LiveMediaHostCalls], keeping draft/cache keys scoped to the peer.
 */
internal class FleetRoutedMediaHostCalls(
    internal val delegate: MediaHostCalls,
    internal val peerEnvironmentId: String,
    internal val wireTarget: String,
) : MediaHostCalls {
    private fun route(envId: String): String = if (envId == peerEnvironmentId) wireTarget else envId

    override suspend fun fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery): CoreValueResult<MediaLibraryPage> =
        delegate.fetchMediaLibrary(route(environmentId), query)

    override suspend fun updateMediaItem(environmentId: String, itemId: String, args: MediaLibraryUpdateArgs): CoreValueResult<MediaLibraryItem> =
        delegate.updateMediaItem(route(environmentId), itemId, args)

    override suspend fun deleteMediaItem(environmentId: String, itemId: String): CoreValueResult<Unit> =
        delegate.deleteMediaItem(route(environmentId), itemId)

    override suspend fun uploadMediaInput(environmentId: String, bytes: ByteArray, mimeType: String): CoreValueResult<MediaInputUploadResult> =
        delegate.uploadMediaInput(route(environmentId), bytes, mimeType)

    override suspend fun fetchMediaCapabilities(environmentId: String): CoreValueResult<MediaCapabilitiesResponse> =
        delegate.fetchMediaCapabilities(route(environmentId))

    override suspend fun setMediaProviderEnabled(environmentId: String, provider: String, enabled: Boolean): CoreValueResult<MediaCapabilitiesResponse> =
        delegate.setMediaProviderEnabled(route(environmentId), provider, enabled)

    override suspend fun saveMediaProviderKey(environmentId: String, provider: String, apiKey: String): CoreValueResult<MediaCapabilitiesResponse> =
        delegate.saveMediaProviderKey(route(environmentId), provider, apiKey)

    override suspend fun deleteMediaProviderKey(environmentId: String, provider: String): CoreValueResult<MediaCapabilitiesResponse> =
        delegate.deleteMediaProviderKey(route(environmentId), provider)

    override suspend fun generateMediaImage(environmentId: String, args: MediaGenerateImageArgs): CoreValueResult<MediaGenerationResult> =
        delegate.generateMediaImage(route(environmentId), args)

    override suspend fun editMediaImage(environmentId: String, args: MediaEditImageArgs): CoreValueResult<MediaGenerationResult> =
        delegate.editMediaImage(route(environmentId), args)

    override suspend fun generateMediaVideo(environmentId: String, args: MediaGenerateVideoArgs): CoreValueResult<MediaGenerationResult> =
        delegate.generateMediaVideo(route(environmentId), args)

    override suspend fun fetchMediaBytes(environmentId: String, urlPath: String): CoreValueResult<MediaBinaryPayload> =
        delegate.fetchMediaBytes(route(environmentId), urlPath)

    override suspend fun openMediaStream(environmentId: String, urlPath: String): CoreValueResult<MediaByteStream> =
        delegate.openMediaStream(route(environmentId), urlPath)
}
