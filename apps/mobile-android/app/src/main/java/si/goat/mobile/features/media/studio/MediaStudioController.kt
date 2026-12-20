package si.goat.mobile.features.media.studio

import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.max
import kotlin.math.min
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.media.MediaCapabilitiesResponse
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.MediaKind
import si.goat.mobile.core.media.MediaLibraryFilter
import si.goat.mobile.core.media.MediaLibraryItem
import si.goat.mobile.core.media.MediaLibraryQuery
import si.goat.mobile.core.media.MediaLibraryUpdateArgs
import si.goat.mobile.core.media.MediaStudioGenerateRequest
import si.goat.mobile.core.media.MediaStudioMode

/**
 * State and controller for Media (`useMobileMediaStudio.ts`, `mediaStudioStore.ts`,
 * `capabilitiesStore.ts`, `events.ts`).
 */
enum class MediaLibraryStatus {
    IDLE,
    LOADING,
    READY,
    ERROR,
}

enum class MediaPendingStatus {
    RUNNING,
    FAILED,
}

enum class MediaCapabilitiesStatus {
    IDLE,
    LOADING,
    READY,
    ERROR,
}

data class MediaPendingJob(
    val id: String,
    val kind: MediaKind,
    val request: MediaStudioGenerateRequest,
    val prompt: String,
    val aspectRatio: String?,
    val startedAtMs: Long,
    val status: MediaPendingStatus,
    val error: MediaText? = null,
)

data class MediaStudioState(
    val filter: MediaLibraryFilter = MediaLibraryFilter.ALL,
    val items: List<MediaLibraryItem> = emptyList(),
    val status: MediaLibraryStatus = MediaLibraryStatus.IDLE,
    val error: MediaText? = null,
    val nextCursor: String? = null,
    val total: Int = 0,
    val loadingMore: Boolean = false,
    val pending: List<MediaPendingJob> = emptyList(),
    val lastCreatedId: String? = null,
)

data class MediaCapabilitiesState(
    val status: MediaCapabilitiesStatus = MediaCapabilitiesStatus.IDLE,
    val data: MediaCapabilitiesResponse? = null,
    val error: MediaText? = null,
)

sealed interface MediaGenerateOutcome {
    data class Ok(val jobIds: List<String>) : MediaGenerateOutcome
    data class Rejected(val code: String) : MediaGenerateOutcome
}

/** Per-environment draft persistence matching `apps/mobile/src/features/media-gen/events.ts`. */
object MediaStudioDraftRegistry {
    private val drafts = ConcurrentHashMap<String, MutableStateFlow<MediaStudioDraft>>()

    fun flowFor(environmentId: String): MutableStateFlow<MediaStudioDraft> =
        drafts.computeIfAbsent(environmentId) { MutableStateFlow(EMPTY_MEDIA_STUDIO_DRAFT) }

    fun getDraft(environmentId: String): MediaStudioDraft = flowFor(environmentId).value

    fun updateDraft(environmentId: String, update: (MediaStudioDraft) -> MediaStudioDraft) {
        flowFor(environmentId).update(update)
    }

    fun prepareOpenDraft(
        environmentId: String,
        item: MediaLibraryItem? = null,
        intent: MediaStudioItemIntent = MediaStudioItemIntent.REUSE,
        prompt: String? = null,
        model: String? = null,
        aspectRatio: String? = null,
        mode: MediaStudioMode? = null,
    ) {
        updateDraft(environmentId) { current ->
            val next = if (item != null) mediaStudioDraftFromItem(current, item, intent) else current
            next.copy(
                prompt = prompt ?: next.prompt,
                modelId = model ?: next.modelId,
                aspectRatio = aspectRatio ?: next.aspectRatio,
                mode = mode ?: next.mode,
            )
        }
    }

    internal fun resetForTest(environmentId: String) {
        drafts.remove(environmentId)
    }
}

private val ALLOWED_REFERENCE_MIMES = setOf("image/png", "image/jpeg", "image/webp", "image/gif")
private const val MAX_PARALLEL_JOBS = 4
private val fallbackRequestSeq = AtomicLong(1L)

class MediaStudioController(
    val environmentId: String,
    private val hostCalls: MediaHostCalls,
    private val scope: CoroutineScope,
    private val now: () -> Long = { System.currentTimeMillis() },
    private val pageSize: Int = 60,
    private val newRequestId: () -> String = { "mg-${System.currentTimeMillis().toString(36)}-${fallbackRequestSeq.getAndIncrement()}" },
) {
    private val _state = MutableStateFlow(MediaStudioState())
    val state: StateFlow<MediaStudioState> = _state.asStateFlow()

    private val _capabilities = MutableStateFlow(MediaCapabilitiesState())
    val capabilities: StateFlow<MediaCapabilitiesState> = _capabilities.asStateFlow()

    private val draftFlow = MediaStudioDraftRegistry.flowFor(environmentId)
    val draft: StateFlow<MediaStudioDraft> = draftFlow.asStateFlow()

    private var listJob: Job? = null
    private var capabilitiesJob: Job? = null
    private var listEpoch: Long = 0L
    private var disposed: Boolean = false
    private val pendingJobs = ConcurrentHashMap<String, Job>()

    fun setDraft(update: (MediaStudioDraft) -> MediaStudioDraft) {
        draftFlow.update(update)
    }

    fun setFilter(filter: MediaLibraryFilter) {
        val cur = _state.value
        if (filter == cur.filter && cur.status != MediaLibraryStatus.IDLE) return
        _state.update {
            it.copy(
                filter = filter,
                items = it.items.filter { item -> mediaItemMatchesFilter(item, filter) },
                nextCursor = null,
                status = MediaLibraryStatus.LOADING,
                error = null,
            )
        }
        refresh()
    }

    fun refresh(limit: Int = pageSize): Job {
        listJob?.cancel()
        val epoch = ++listEpoch
        val cur = _state.value
        val filter = cur.filter
        _state.update {
            it.copy(
                status = if (cur.items.isNotEmpty() && cur.status == MediaLibraryStatus.READY) {
                    MediaLibraryStatus.READY
                } else {
                    MediaLibraryStatus.LOADING
                },
                error = null,
            )
        }
        val job = scope.launch {
            val query = queryForFilter(filter, cursor = null, limit = limit)
            when (val res = hostCalls.fetchMediaLibrary(environmentId, query)) {
                is CoreValueResult.Success -> {
                    if (epoch != listEpoch || disposed) return@launch
                    _state.update {
                        it.copy(
                            items = res.value.items,
                            nextCursor = res.value.nextCursor,
                            total = res.value.total,
                            status = MediaLibraryStatus.READY,
                            error = null,
                            loadingMore = false,
                        )
                    }
                }
                is CoreValueResult.Failure -> {
                    if (epoch != listEpoch || disposed) return@launch
                    _state.update {
                        it.copy(
                            status = MediaLibraryStatus.ERROR,
                            error = res.message.takeIf { it.isNotBlank() }?.let(MediaText::Raw)
                                ?: MediaText.Res(R.string.a8_media_err_load_library),
                            loadingMore = false,
                        )
                    }
                }
            }
        }
        listJob = job
        return job
    }

    fun loadMore() {
        val cur = _state.value
        val cursor = cur.nextCursor ?: return
        if (cur.loadingMore || cur.status != MediaLibraryStatus.READY) return
        val epoch = listEpoch
        val filter = cur.filter
        _state.update { it.copy(loadingMore = true) }
        scope.launch {
            when (val res = hostCalls.fetchMediaLibrary(environmentId, queryForFilter(filter, cursor, pageSize))) {
                is CoreValueResult.Success -> {
                    if (epoch != listEpoch || disposed) return@launch
                    _state.update {
                        it.copy(
                            items = mergeMediaLibraryItems(it.items, res.value.items),
                            nextCursor = res.value.nextCursor,
                            total = res.value.total,
                            loadingMore = false,
                        )
                    }
                }
                is CoreValueResult.Failure -> {
                    if (epoch != listEpoch || disposed) return@launch
                    _state.update {
                        it.copy(
                            loadingMore = false,
                            error = res.message.takeIf { it.isNotBlank() }?.let(MediaText::Raw)
                                ?: MediaText.Res(R.string.a8_media_err_load_more),
                        )
                    }
                }
            }
        }
    }

    fun refreshIfStale(nowMs: Long = now()) {
        val cur = _state.value
        if (cur.status == MediaLibraryStatus.READY && mediaLibraryUrlsStale(cur.items, nowMs)) {
            refresh(limit = min(100, max(pageSize, cur.items.size)))
        }
    }

    fun loadCapabilities(force: Boolean = false) {
        val current = _capabilities.value
        if (!force && (current.status == MediaCapabilitiesStatus.READY || capabilitiesJob?.isActive == true)) return
        capabilitiesJob?.cancel()
        setCapabilitiesState(
            MediaCapabilitiesState(
                status = MediaCapabilitiesStatus.LOADING,
                data = current.data,
                error = null,
            ),
        )
        capabilitiesJob = scope.launch {
            when (val res = hostCalls.fetchMediaCapabilities(environmentId)) {
                is CoreValueResult.Success -> {
                    if (disposed) return@launch
                    setCapabilitiesState(
                        MediaCapabilitiesState(
                            status = MediaCapabilitiesStatus.READY,
                            data = res.value,
                            error = null,
                        ),
                    )
                }
                is CoreValueResult.Failure -> {
                    if (disposed) return@launch
                    setCapabilitiesState(
                        MediaCapabilitiesState(
                            status = MediaCapabilitiesStatus.ERROR,
                            data = null,
                            error = res.message.takeIf { it.isNotBlank() }?.let(MediaText::Raw)
                                ?: MediaText.Res(R.string.a8_media_err_load_capabilities),
                        ),
                    )
                }
            }
        }
    }

    fun setSaved(id: String, saved: Boolean) {
        val cur = _state.value
        val before = cur.items.firstOrNull { it.id == id } ?: return
        if (cur.filter == MediaLibraryFilter.SAVED && !saved) {
            removeItemLocally(id)
        } else {
            updateItemLocally(id) { it.copy(saved = saved) }
        }
        scope.launch {
            when (val res = hostCalls.updateMediaItem(environmentId, id, MediaLibraryUpdateArgs(saved = saved))) {
                is CoreValueResult.Success -> {
                    if (disposed) return@launch
                    val after = _state.value
                    if (mediaItemMatchesFilter(res.value, after.filter) && after.items.any { it.id == id }) {
                        updateItemLocally(id) { res.value }
                    }
                }
                is CoreValueResult.Failure -> {
                    if (disposed) return@launch
                    _state.update { after ->
                        val wasRemoved = after.items.none { it.id == id }
                        after.copy(
                            items = mergeMediaLibraryItems(after.items.filterNot { it.id == id }, listOf(before)),
                            total = if (wasRemoved) after.total + 1 else after.total,
                            error = res.message.takeIf { it.isNotBlank() }?.let(MediaText::Raw)
                                ?: MediaText.Res(R.string.a8_media_err_update_item),
                        )
                    }
                }
            }
        }
    }

    fun remove(id: String) {
        val before = _state.value.items.firstOrNull { it.id == id }
        removeItemLocally(id)
        scope.launch {
            when (val res = hostCalls.deleteMediaItem(environmentId, id)) {
                is CoreValueResult.Success -> Unit
                is CoreValueResult.Failure -> {
                    if (disposed || before == null) return@launch
                    _state.update { after ->
                        after.copy(
                            items = mergeMediaLibraryItems(after.items, listOf(before)),
                            total = after.total + 1,
                            error = res.message.takeIf { it.isNotBlank() }?.let(MediaText::Raw)
                                ?: MediaText.Res(R.string.a8_media_err_delete_item),
                        )
                    }
                }
            }
        }
    }

    fun generate(): MediaGenerateOutcome {
        val currentDraft = draftFlow.value
        val model = resolveMediaStudioModel(_capabilities.value.data, currentDraft)
        return when (val built = buildMediaStudioRequest(currentDraft, model)) {
            is MediaStudioBuildResult.Error -> MediaGenerateOutcome.Rejected(built.code)
            is MediaStudioBuildResult.Ok -> {
                val n = if (built.request is MediaStudioGenerateRequest.GenerateVideo) {
                    1
                } else {
                    built.count.coerceIn(1, MAX_PARALLEL_JOBS)
                }
                val ids = List(n) { startPendingJob(built.request, reuseId = null) }
                MediaGenerateOutcome.Ok(ids)
            }
        }
    }

    fun cancel(jobId: String) {
        pendingJobs.remove(jobId)?.cancel()
        _state.update { it.copy(pending = it.pending.filterNot { p -> p.id == jobId }) }
    }

    fun dismiss(jobId: String) {
        _state.update { it.copy(pending = it.pending.filterNot { p -> p.id == jobId }) }
    }

    fun retry(jobId: String): String? {
        val job = _state.value.pending.firstOrNull { it.id == jobId && it.status == MediaPendingStatus.FAILED }
            ?: return null
        _state.update { it.copy(pending = it.pending.filterNot { p -> p.id == jobId }) }
        return startPendingJob(job.request, reuseId = job.id)
    }

    suspend fun addReferenceBytes(bytes: ByteArray, mimeType: String, localPreviewUri: String): Boolean {
        if (mimeType !in ALLOWED_REFERENCE_MIMES) return false
        if (bytes.isEmpty() || bytes.size > MEDIA_MAX_IMAGE_BYTES) return false
        return when (val res = hostCalls.uploadMediaInput(environmentId, bytes, mimeType)) {
            is CoreValueResult.Success -> {
                setDraft { cur ->
                    cur.copy(references = cur.references + MediaStudioReference(path = res.value.path, previewUrl = localPreviewUri))
                }
                true
            }
            is CoreValueResult.Failure -> false
        }
    }

    suspend fun toggleProvider(provider: String, enabled: Boolean): String? {
        val activeBefore = resolveMediaStudioModel(_capabilities.value.data, draftFlow.value)
        return when (val res = hostCalls.setMediaProviderEnabled(environmentId, provider, enabled)) {
            is CoreValueResult.Success -> {
                applyCapabilities(res.value)
                if (!enabled && activeBefore?.provider == provider) {
                    pinModelIfImplicit(activeBefore.provider, activeBefore.modelId)
                }
                null
            }
            is CoreValueResult.Failure -> res.message
        }
    }

    suspend fun saveProviderKey(provider: String, apiKey: String): String? {
        return when (val res = hostCalls.saveMediaProviderKey(environmentId, provider, apiKey)) {
            is CoreValueResult.Success -> {
                applyCapabilities(res.value)
                null
            }
            is CoreValueResult.Failure -> res.message
        }
    }

    suspend fun deleteProviderKey(provider: String): String? {
        val activeBefore = resolveMediaStudioModel(_capabilities.value.data, draftFlow.value)
        return when (val res = hostCalls.deleteMediaProviderKey(environmentId, provider)) {
            is CoreValueResult.Success -> {
                applyCapabilities(res.value)
                if (activeBefore?.provider == provider) {
                    pinModelIfImplicit(activeBefore.provider, activeBefore.modelId)
                }
                null
            }
            is CoreValueResult.Failure -> res.message
        }
    }

    fun applyCapabilities(data: MediaCapabilitiesResponse) {
        setCapabilitiesState(MediaCapabilitiesState(status = MediaCapabilitiesStatus.READY, data = data, error = null))
    }

    fun dispose() {
        disposed = true
        listJob?.cancel()
        capabilitiesJob?.cancel()
        pendingJobs.values.forEach { it.cancel() }
        pendingJobs.clear()
    }

    private fun startPendingJob(request: MediaStudioGenerateRequest, reuseId: String?): String {
        val id = reuseId ?: newRequestId()
        val pendingJob = MediaPendingJob(
            id = id,
            kind = request.kind,
            request = request,
            prompt = request.prompt,
            aspectRatio = request.aspectRatio,
            startedAtMs = now(),
            status = MediaPendingStatus.RUNNING,
            error = null,
        )
        _state.update { it.copy(pending = listOf(pendingJob) + it.pending) }
        val coroutine = scope.launch {
            try {
                val res = when (request) {
                    is MediaStudioGenerateRequest.GenerateImage ->
                        hostCalls.generateMediaImage(environmentId, request.args.copy(clientRequestId = id))
                    is MediaStudioGenerateRequest.EditImage ->
                        hostCalls.editMediaImage(environmentId, request.args.copy(clientRequestId = id))
                    is MediaStudioGenerateRequest.GenerateVideo ->
                        hostCalls.generateMediaVideo(environmentId, request.args.copy(clientRequestId = id))
                }
                pendingJobs.remove(id)
                if (disposed) return@launch
                when (res) {
                    is CoreValueResult.Success -> {
                        _state.update { cur ->
                            cur.copy(
                                pending = cur.pending.filterNot { it.id == id },
                                lastCreatedId = res.value.libraryItemId ?: cur.lastCreatedId,
                            )
                        }
                        refresh()
                    }
                    is CoreValueResult.Failure -> {
                        _state.update { cur ->
                            cur.copy(
                                pending = cur.pending.map { p ->
                                    if (p.id == id) {
                                        p.copy(
                                            status = MediaPendingStatus.FAILED,
                                            error = res.message.takeIf { it.isNotBlank() }?.let(MediaText::Raw)
                                                ?: MediaText.Res(R.string.a8_media_err_generation_failed_period),
                                        )
                                    } else {
                                        p
                                    }
                                },
                            )
                        }
                    }
                }
            } catch (ce: CancellationException) {
                pendingJobs.remove(id)
                throw ce
            }
        }
        pendingJobs[id] = coroutine
        return id
    }

    /**
     * Port of `capabilitiesStore.ts:29-46`: pins an implicit default `(provider, modelId)` before
     * replacing or clearing capabilities so a subsequent refresh can never silently switch to
     * another (potentially paid) route.
     */
    private fun setCapabilitiesState(next: MediaCapabilitiesState) {
        val prev = _capabilities.value.data
        if (prev != null && (next.status == MediaCapabilitiesStatus.READY || next.status == MediaCapabilitiesStatus.ERROR)) {
            val currentDraft = draftFlow.value
            if (currentDraft.modelId == null) {
                val active = resolveMediaStudioModel(prev, currentDraft)
                if (active != null) {
                    pinModelIfImplicit(active.provider, active.modelId)
                }
            }
        }
        _capabilities.value = next
    }

    private fun pinModelIfImplicit(provider: String, modelId: String) {
        draftFlow.update { current ->
            if (current.modelId == null) current.copy(provider = provider, modelId = modelId) else current
        }
    }

    private fun removeItemLocally(id: String) {
        _state.update { cur ->
            val beforeCount = cur.items.size
            val remaining = cur.items.filterNot { it.id == id }
            cur.copy(items = remaining, total = max(0, cur.total - (beforeCount - remaining.size)))
        }
    }

    private fun updateItemLocally(id: String, transform: (MediaLibraryItem) -> MediaLibraryItem) {
        _state.update { cur ->
            cur.copy(items = cur.items.map { if (it.id == id) transform(it) else it })
        }
    }

    private fun queryForFilter(filter: MediaLibraryFilter, cursor: String?, limit: Int): MediaLibraryQuery =
        MediaLibraryQuery(
            kind = when (filter) {
                MediaLibraryFilter.IMAGES -> MediaKind.IMAGE
                MediaLibraryFilter.VIDEOS -> MediaKind.VIDEO
                else -> null
            },
            saved = if (filter == MediaLibraryFilter.SAVED) true else null,
            cursor = cursor,
            limit = limit,
        )
}
