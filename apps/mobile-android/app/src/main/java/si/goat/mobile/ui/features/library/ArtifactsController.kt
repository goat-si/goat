package si.goat.mobile.ui.features.library

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.ArtifactAccessDeniedException
import si.goat.mobile.core.ArtifactPinLimitException
import si.goat.mobile.core.ArtifactDetail
import si.goat.mobile.core.ArtifactRecord
import si.goat.mobile.core.GoatArtifactsClient
import si.goat.mobile.core.ArtifactCache

data class ArtifactsListState(val records: List<ArtifactRecord>? = null, val failed: Boolean = false, val denied: Boolean = false, val failureMessage: String = "", val cached: Boolean = false, val savedAtMs: Long? = null)

/** RN features/artifacts/ArtifactsBrowser.tsx:313-350. */
internal class ArtifactsListController(private val client: GoatArtifactsClient?, private val environment: String?, private val scope: CoroutineScope,
                                       private val cache: ArtifactCache? = null) {
    private val mutable = MutableStateFlow(ArtifactsListState())
    val state = mutable.asStateFlow()
    private var job: Job? = null
    private var generation = 0L
    fun load(connected: Boolean) {
        val current = ++generation
        job?.cancel(); mutable.value = ArtifactsListState()
        if (environment == null) return
        val cached = cache?.readList()
        if (cached != null) mutable.value = ArtifactsListState(records = cached, cached = true, savedAtMs = cache?.listSavedAtMs())
        if (!connected || client == null) { if (cached == null) mutable.update { it.copy(failed = true) }; return }
        job = scope.launch {
            try { val records = client.listArtifacts(environment); if (current == generation) { cache?.writeList(records); mutable.update { it.copy(records = records, cached = false) } } }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (error: Exception) {
                if (current == generation) {
                    if (error is ArtifactAccessDeniedException) cache?.clear()
                    if (error is ArtifactAccessDeniedException || cached == null) mutable.update { it.copy(records = null, failed = true, denied = error is ArtifactAccessDeniedException, failureMessage = if (error is ArtifactAccessDeniedException) "" else error.message?.trim().orEmpty()) }
                }
            }
        }
    }
    fun invalidate() { generation++; job?.cancel(); mutable.value = ArtifactsListState(failed = true, denied = true) }
    fun cancel() { generation++; job?.cancel() }
}

data class ArtifactViewerState(val detail: ArtifactDetail? = null, val selected: Int, val text: String? = null,
                               val error: String? = null, val busy: Boolean = false, val denied: Boolean = false)

/** RN features/artifacts/ArtifactsBrowser.tsx:351-550. */
internal class ArtifactViewerController(private val client: GoatArtifactsClient, private val environment: String,
                                        private val id: String, initialVersion: Int, private val scope: CoroutineScope,
                                        private val cache: ArtifactCache? = null) {
    private val mutable = MutableStateFlow(ArtifactViewerState(selected = initialVersion))
    val state = mutable.asStateFlow()
    private var loadJob: Job? = null
    private var readJob: Job? = null
    private var actionJob: Job? = null
    private val loadedText = java.util.LinkedHashMap<Int, String>(16, 0.75f, true)
    private var loadGeneration = 0L
    private var readGeneration = 0L
    private var denied = false
    private var connected = false
    fun load(connected: Boolean = true) {
        if (denied) return
        this.connected = connected
        val current = ++loadGeneration
        loadJob?.cancel()
        val cached = cache?.readDetail(id)
        if (cached != null) {
            mutable.update { state -> state.copy(detail = cached,
                selected = if (cached.versions.any { it.version == state.selected }) state.selected else cached.artifact.latestVersion) }
            selectOffline(mutable.value.selected)
        }
        if (!connected) return
        mutable.update { it.copy(error = null) }
        loadJob = scope.launch {
            try {
                val loaded = client.getArtifact(environment, id)
                if (current != loadGeneration) return@launch
                cache?.writeDetail(loaded)
                mutable.update { current -> current.copy(detail = loaded, error = null,
                    selected = if (loaded.versions.any { it.version == current.selected }) current.selected else loaded.versions.maxOfOrNull { it.version } ?: current.selected) }
                read()
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (failure: Exception) { if (current == loadGeneration) fail(failure, "Could not load artifacts") }
        }
    }
    fun select(version: Int) { if (denied) return; mutable.update { it.copy(selected = version) }; read() }
    fun selectOffline(version: Int) { if (denied) return; readGeneration++; readJob?.cancel(); mutable.update { it.copy(selected = version, text = cache?.readText(id, version) ?: loadedText[version], error = null) } }
    private fun read() {
        val current = ++readGeneration
        readJob?.cancel(); mutable.update { it.copy(text = null, error = null) }
        val version = mutable.value.selected
        readJob = scope.launch {
            try { val text = client.readArtifactText(environment, id, version); if (current == readGeneration) { cacheText(version, text); cache?.writeText(id, version, text); mutable.update { it.copy(text = text) } } }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (failure: Exception) { if (current == readGeneration) fail(failure, "Could not load artifacts") }
        }
    }
    /** RN features/artifacts/artifactsCache.ts:11-22. Session copies are bounded. */
    private fun cacheText(version: Int, text: String) {
        val bytes = text.toByteArray(Charsets.UTF_8).size
        if (bytes > 512 * 1024) return
        loadedText[version] = text
        var total = loadedText.values.sumOf { it.toByteArray(Charsets.UTF_8).size }
        val iterator = loadedText.entries.iterator()
        while ((loadedText.size > 16 || total > 1024 * 1024) && iterator.hasNext()) {
            total -= iterator.next().value.toByteArray(Charsets.UTF_8).size
            iterator.remove()
        }
    }
    private fun action(message: String, call: suspend () -> Unit) {
        if (mutable.value.busy || denied || !connected) return
        mutable.update { it.copy(busy = true, error = null) }
        actionJob = scope.launch {
            try { call() } catch (cancelled: CancellationException) { throw cancelled }
            catch (failure: Exception) { fail(failure, message) }
            finally { mutable.update { it.copy(busy = false) } }
        }
    }
    fun pin(version: Int, pinned: Boolean) = action("Could not change the pin.") { val d = client.setArtifactPinned(environment, id, version, pinned); if (!denied && connected) { cache?.writeDetail(d); mutable.update { it.copy(detail = d) } } }
    fun rename(title: String, onSuccess: () -> Unit) = action("Could not rename artifact.") { val d = client.renameArtifact(environment, id, title); if (!denied && connected) { cache?.writeDetail(d); mutable.update { it.copy(detail = d) }; onSuccess() } }
    fun star(starred: Boolean) = action("Could not change the star.") { val d = client.setArtifactStarred(environment, id, starred); if (!denied && connected) { cache?.writeDetail(d); mutable.update { it.copy(detail = d) } } }
    fun delete(expected: Int, onSuccess: () -> Unit) = action("Could not delete artifact.") { client.deleteArtifact(environment, id, expected); if (!denied && connected) { cache?.remove(id); onSuccess() } }
    fun restore(version: Int, expected: Int, onSuccess: () -> Unit) = action("Could not restore this version.") {
        val result = client.restoreArtifact(environment, id, version, expected)
        if (!denied && connected) { cache?.writeDetail(result); mutable.update { it.copy(detail = result, selected = result.artifact.latestVersion) }; read(); onSuccess() }
    }
    private fun fail(failure: Exception, fallback: String) {
        if (failure is ArtifactAccessDeniedException) {
            denied = true; loadedText.clear(); cache?.clear(); loadGeneration++; readGeneration++
            loadJob?.cancel(); readJob?.cancel(); actionJob?.cancel()
            mutable.update { it.copy(detail = null, text = null, error = "Could not load artifacts", denied = true) }
        } else mutable.update { it.copy(error = if (failure is ArtifactPinLimitException) "This artifact already has {max} pinned versions. Unpin one first." else failure.message?.trim()?.takeIf(String::isNotEmpty) ?: fallback) }
    }
    fun report(message: String) { mutable.update { it.copy(error = message) } }
    fun invalidate() {
        denied = true
        loadedText.clear()
        cancel()
        mutable.update { it.copy(detail = null, text = null, error = "Could not load artifacts", denied = true) }
    }
    fun cancel() { connected = false; loadGeneration++; readGeneration++; loadJob?.cancel(); readJob?.cancel(); actionJob?.cancel() }
}
