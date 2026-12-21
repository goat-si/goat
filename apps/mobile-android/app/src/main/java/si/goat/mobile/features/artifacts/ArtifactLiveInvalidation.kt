package si.goat.mobile.features.artifacts

import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONObject
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.ArtifactWrite
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.navigation.CompactJson

/** Canonical result of `artifact_save_to_workspace`. */
data class ArtifactSavedToWorkspace(
    val artifactId: String,
    val version: Int,
    val path: String,
    val bytesWritten: Long = 0L,
)

/**
 * Extended live Artifacts host capability implemented by `LiveGoatRichContentHost` for PAR-10:
 * `subscribe_artifacts`, `artifact_create`, `artifact_update` (`expectedVersion`),
 * `artifact_promote`, and `artifact_save_to_workspace`.
 */
interface ArtifactParityHost {
    fun subscribeArtifacts(environmentId: String): String? = null

    fun unsubscribeArtifacts(environmentId: String, subId: String) = Unit

    suspend fun createArtifact(
        environmentId: String,
        title: String,
        kind: String,
        text: String,
        threadId: String? = null,
        projectId: String? = null,
    ): HostCallResult<ArtifactWrite>

    suspend fun updateArtifact(
        environmentId: String,
        artifactId: String,
        expectedVersion: Int,
        text: String,
    ): HostCallResult<ArtifactWrite>

    suspend fun promoteArtifact(
        environmentId: String,
        threadId: String,
        path: String,
        title: String? = null,
        kind: String? = null,
    ): HostCallResult<ArtifactWrite>

    suspend fun saveArtifactToWorkspace(
        environmentId: String,
        artifactId: String,
        version: Int,
        threadId: String,
        path: String,
        overwrite: Boolean = true,
    ): HostCallResult<ArtifactSavedToWorkspace>
}

/** Live invalidation event emitted from `artifact_updated` / `artifact_changed` host frames or local mutations. */
data class ArtifactInvalidationEvent(
    val environmentId: String,
    val artifact: ArtifactRecord,
    val deleted: Boolean,
    val epoch: Long,
    val localWrite: Boolean = false,
)

/**
 * Per-environment live invalidation epoch store for `artifact_updated` / `artifact_changed` events.
 *
 * Kept strictly separate from [ArtifactCacheEpochStore] (which transitions mounted screens to
 * [ArtifactCacheState.Denied] on authorization denial) so live updates invalidate and refresh cached
 * artifacts without falsely denying access.
 */
object ArtifactInvalidationEpochStore {
    private val lock = Any()
    private val _epochs = MutableStateFlow<Map<String, Long>>(emptyMap())
    val epochs: StateFlow<Map<String, Long>> = _epochs.asStateFlow()

    private val _lastEvents = MutableStateFlow<Map<String, ArtifactInvalidationEvent>>(emptyMap())
    val lastEvents: StateFlow<Map<String, ArtifactInvalidationEvent>> = _lastEvents.asStateFlow()

    private val _events = MutableSharedFlow<ArtifactInvalidationEvent>(
        extraBufferCapacity = 64,
        onBufferOverflow = BufferOverflow.DROP_OLDEST,
    )
    val events: SharedFlow<ArtifactInvalidationEvent> = _events.asSharedFlow()

    fun currentEpoch(environmentId: String): Long = _epochs.value[environmentId.trim()] ?: 0L

    fun recordChange(
        environmentId: String,
        artifact: ArtifactRecord,
        deleted: Boolean,
        localWrite: Boolean = false,
    ): ArtifactInvalidationEvent {
        val env = environmentId.trim()
        val event = synchronized(lock) {
            val nextEpoch = (_epochs.value[env] ?: 0L) + 1L
            runCatching {
                val eventJson = """{"type":"artifact_updated","subId":"live","artifact":{"artifactId":${CompactJson.quote(artifact.artifactId)},"title":${CompactJson.quote(artifact.title)},"kind":${CompactJson.quote(artifact.kind)},"latestVersion":${artifact.latestVersion},"latestVersionId":${CompactJson.quote(artifact.latestVersionId)},"updatedAtMs":${artifact.updatedAtMs},"createdAtMs":${artifact.createdAtMs},"starred":${artifact.starred}},"deleted":$deleted}"""
                RustWave2ArtifactsAdapter.sharedStore.applyArtifactChangedEvent(env, eventJson, artifact.updatedAtMs)
            }
            val ev = ArtifactInvalidationEvent(env, artifact, deleted, nextEpoch, localWrite)
            _epochs.value = _epochs.value + (env to nextEpoch)
            _lastEvents.value = _lastEvents.value + (env to ev)
            ev
        }
        _events.tryEmit(event)
        return event
    }

    /**
     * Decodes a canonical `artifact_updated` (or `artifact_changed`) host frame matching
     * `crates/goat2-contracts/tests/fixtures/host_frame/artb_artifact_updated.json`.
     */
    fun handleArtifactUpdatedFrame(
        environmentId: String,
        frame: JSONObject,
    ): ArtifactInvalidationEvent? {
        val type = frame.optString("type", "").trim()
        if (type != "artifact_updated" && type != "artifact_changed") return null
        val obj = frame.optJSONObject("artifact") ?: return null
        val id = obj.optString("artifactId", "").trim()
        if (id.isEmpty()) return null
        val created = obj.optLong("createdAtMs", 0L)
        val updated = obj.optLong("updatedAtMs", created)
        val record = ArtifactRecord(
            artifactId = id,
            title = if (obj.isNull("title")) id else obj.optString("title", id).ifBlank { id },
            kind = if (obj.isNull("kind")) "markdown" else obj.optString("kind", "markdown").ifBlank { "markdown" },
            latestVersion = obj.optInt("latestVersion", 1).coerceAtLeast(1),
            latestVersionId = if (obj.isNull("latestVersionId")) "v1" else obj.optString("latestVersionId", "v1").ifBlank { "v1" },
            updatedAtMs = updated,
            createdAtMs = created,
            starred = obj.optBoolean("starred", false),
            versionCount = if (obj.has("versionCount") && !obj.isNull("versionCount")) obj.optInt("versionCount") else null,
            pinnedCount = if (obj.has("pinnedCount") && !obj.isNull("pinnedCount")) obj.optInt("pinnedCount") else null,
        )
        val deleted = frame.optBoolean("deleted", false)
        return recordChange(environmentId, record, deleted)
    }

    internal fun resetForTesting() {
        synchronized(lock) {
            _epochs.value = emptyMap()
            _lastEvents.value = emptyMap()
        }
    }
}
