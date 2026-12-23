package si.goat.mobile.features.artifacts

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.ArtifactVersionRecord
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult

/**
 * State holder reproducing RN `ScopedArtifacts` (ArtifactsBrowser.tsx:222-534): list/viewer phases,
 * stale-response sequence guards (`openSeq`, `readSeq`, `listSeq`), denial & missing handling, and
 * all mutations (pin, rename, star, delete, restore).
 */
private fun defaultArtifactIoDispatcher(dispatcher: CoroutineDispatcher): CoroutineDispatcher =
    if (dispatcher == Dispatchers.Main || dispatcher == Dispatchers.Main.immediate) {
        Dispatchers.IO
    } else {
        dispatcher
    }

class ArtifactsController(
    internal val host: GoatRichContentHost,
    internal val environmentId: String,
    internal val cache: ArtifactCache,
    private val scope: CoroutineScope,
    internal val strings: ArtifactStrings,
    private val dispatcher: CoroutineDispatcher = Dispatchers.Main.immediate,
    private val hasInitialArtifact: Boolean = false,
    initialActions: Boolean = false,
    private val onArtifactChange: ((ArtifactRecord) -> Unit)? = null,
    private val clock: () -> Long = System::currentTimeMillis,
    internal val ioDispatcher: CoroutineDispatcher = defaultArtifactIoDispatcher(dispatcher),
) {
    private var listSeq: Int = 0
    private var readSeq: Int = 0
    private var openSeq: Int = 0
    private var selectedVersion: Pair<String, Int>? = null
    private val cacheMutex = Mutex()

    internal suspend fun <T> withCacheIo(block: () -> T): T =
        withContext(ioDispatcher) { cacheMutex.withLock { block() } }

    internal val mutableState = MutableStateFlow(
        ArtifactsUiState(
            list = ArtifactListState.Loading,
            pinnedIds = emptySet(),
            sheet = if (initialActions) ArtifactSheet.MORE else null,
        ),
    )
    val uiState: StateFlow<ArtifactsUiState> = mutableState.asStateFlow()

    init {
        if (!hasInitialArtifact) {
            val initialSeq = listSeq
            scope.launch(dispatcher) {
                val hydrated = withCacheIo {
                    val saved = cache.readList() ?: return@withCacheIo null
                    saved to cache.pinnedIds(saved.value)
                }
                if (hydrated != null && listSeq == initialSeq && cache.current()) {
                    val (saved, pinned) = hydrated
                    mutableState.update { prev ->
                        if (prev.list !is ArtifactListState.Loading) prev
                        else prev.copy(
                            list = ArtifactListState.Ready(
                                records = saved.value,
                                source = artifactSource(connected = false, liveLoaded = false, cachedSavedAtMs = saved.savedAtMs),
                            ),
                            pinnedIds = pinned,
                        )
                    }
                }
            }
        }
    }

    internal fun nowMs(): Long = clock()
    internal fun currentOpenSeq(): Int = openSeq
    internal fun bumpReadSeq(): Int = ++readSeq

    internal fun launch(block: suspend () -> Unit) {
        scope.launch(dispatcher) { block() }
    }

    fun dispose() {
        openSeq += 1
        readSeq += 1
        listSeq += 1
    }

    fun setKindFilter(kind: String) {
        mutableState.update { it.copy(kindFilter = kind) }
    }

    fun toggleShowSource() {
        mutableState.update { it.copy(showSource = !it.showSource) }
    }

    fun setShowSource(showSource: Boolean) {
        mutableState.update { it.copy(showSource = showSource) }
    }

    fun openSheet(sheet: ArtifactSheet) {
        mutableState.update { it.copy(actionError = null, sheet = sheet) }
    }

    fun closeSheet() {
        mutableState.update { it.copy(sheet = null, renameOpen = false, confirmDelete = false) }
    }

    fun openRename() {
        val currentTitle = mutableState.value.viewer?.artifact?.title ?: return
        mutableState.update {
            it.copy(
                renameValue = currentTitle,
                renameError = false,
                renameOpen = true,
                confirmDelete = false,
            )
        }
    }

    fun closeRename() {
        mutableState.update { it.copy(renameOpen = false, renameError = false) }
    }

    fun setRenameValue(value: String) {
        mutableState.update { it.copy(renameValue = value, renameError = false) }
    }

    fun openConfirmDelete() {
        mutableState.update { it.copy(confirmDelete = true, renameOpen = false) }
    }

    fun closeConfirmDelete() {
        mutableState.update { it.copy(confirmDelete = false) }
    }

    fun setActionError(message: String?) {
        mutableState.update { it.copy(actionError = message) }
    }

    fun clearActionError() {
        mutableState.update { it.copy(actionError = null) }
    }

    fun closeViewer(onBack: (() -> Unit)? = null) {
        openSeq += 1
        readSeq += 1
        selectedVersion = null
        // An action still in flight belongs to the closed artifact; its late answer no longer touches this state.
        mutableState.update {
            it.copy(viewer = null, draft = null, sheet = null, renameOpen = false, confirmDelete = false, actionBusy = false, actionError = null)
        }
        onBack?.invoke()
    }

    /** RN `loadList` (ArtifactsBrowser.tsx:287-320). */
    fun loadList(connected: Boolean) {
        scope.launch(dispatcher) { loadListInternal(connected) }
    }

    /** Called when `refreshKey` or connection changes in list mode (ArtifactsBrowser.tsx:322-326). */
    fun refreshList(connected: Boolean) {
        openSeq += 1
        readSeq += 1
        mutableState.update { prev ->
            prev.copy(
                actionBusy = false,
                viewer = prev.viewer?.let { v -> if (v.pinBusy) v.copy(pinBusy = false) else v },
            )
        }
        if (!hasInitialArtifact) loadList(connected)
    }

    /** RN `openArtifact` (ArtifactsBrowser.tsx:365-404). */
    fun openArtifact(
        artifact: ArtifactRecord,
        connected: Boolean,
        initialVersion: Int? = null,
        forceInitialVersion: Boolean = false,
    ) {
        scope.launch(dispatcher) { openArtifactInternal(artifact, connected, initialVersion, forceInitialVersion) }
    }

    /** RN `showVersion` (ArtifactsBrowser.tsx:328-363). */
    fun selectVersion(version: Int, connected: Boolean) {
        val currentViewer = mutableState.value.viewer ?: return
        scope.launch(dispatcher) {
            showVersionInternal(currentViewer.artifact, currentViewer.detail, version, connected)
        }
    }

    /** RN `togglePin` (ArtifactsBrowser.tsx:406-447). */
    fun togglePin(version: Int, pinned: Boolean) {
        val currentViewer = mutableState.value.viewer ?: return
        scope.launch(dispatcher) { runTogglePin(currentViewer, version, pinned) }
    }

    /** RN `performRename` (ArtifactsBrowser.tsx:457-472). */
    fun performRename() {
        val currentViewer = mutableState.value.viewer ?: return
        val validTitle = validateArtifactTitle(mutableState.value.renameValue)
        if (validTitle == null) {
            mutableState.update { it.copy(renameError = true) }
            return
        }
        scope.launch(dispatcher) { runRename(currentViewer, validTitle) }
    }

    /** RN `performStar` (ArtifactsBrowser.tsx:474-483). */
    fun performStar() {
        val currentViewer = mutableState.value.viewer ?: return
        scope.launch(dispatcher) { runStar(currentViewer) }
    }

    /** RN `performDelete` (ArtifactsBrowser.tsx:485-503). */
    fun performDelete(onDeleted: () -> Unit = {}) {
        val currentViewer = mutableState.value.viewer ?: return
        scope.launch(dispatcher) { runDelete(currentViewer, onDeleted) }
    }

    /** RN `performRestore` (ArtifactsBrowser.tsx:505-524). */
    fun performRestore(version: Int, connected: Boolean) {
        val currentViewer = mutableState.value.viewer ?: return
        scope.launch(dispatcher) { runRestore(currentViewer, version, connected) }
    }

    /** PAR-10: creates a new artifact via `artifact_create` and updates list + cache. */
    fun createArtifact(
        title: String,
        kind: String,
        text: String,
        threadId: String? = null,
        projectId: String? = null,
        connected: Boolean = true,
        onCreated: ((ArtifactRecord) -> Unit)? = null,
    ) {
        val validTitle = validateArtifactTitle(title)
        if (validTitle == null) {
            mutableState.update { it.copy(actionError = strings.renameFailed()) }
            return
        }
        scope.launch(dispatcher) {
            runCreate(validTitle, kind, text, threadId, projectId, connected, onCreated)
        }
    }

    /** PAR-10: updates the currently viewed artifact via `artifact_update` with `expectedVersion`. */
    fun updateArtifact(text: String, connected: Boolean = true) {
        val currentViewer = mutableState.value.viewer ?: return
        scope.launch(dispatcher) { runUpdate(currentViewer, text, connected) }
    }

    /** PAR-10: promotes a workspace file into a versioned artifact via `artifact_promote`. */
    fun promoteArtifact(
        threadId: String,
        path: String,
        title: String? = null,
        kind: String? = null,
        onPromoted: ((ArtifactRecord) -> Unit)? = null,
    ) {
        scope.launch(dispatcher) { runPromote(threadId, path, title, kind, onPromoted) }
    }

    /**
     * PAR-10: applies a live `artifact_updated` / `artifact_changed` invalidation event to cache,
     * list state, and open viewer without marking the cache denied.
     */
    fun applyLiveInvalidation(event: ArtifactInvalidationEvent) {
        if (event.environmentId != environmentId || !cache.current()) return
        scope.launch(dispatcher) {
            if (!cache.current()) return@launch
            val id = event.artifact.artifactId
            if (event.deleted) {
                ArtifactDrafts.markGone(environmentId, id)
                withCacheIo { cache.remove(id) }
                if (!cache.current()) return@launch
                val viewerDeleted = mutableState.value.viewer?.artifact?.artifactId == id
                if (viewerDeleted) {
                    openSeq += 1
                    readSeq += 1
                    selectedVersion = null
                }
                mutableState.update { prev ->
                    val nextList = when (val currentList = prev.list) {
                        is ArtifactListState.Ready -> currentList.copy(
                            records = currentList.records.filterNot { it.artifactId == id },
                        )
                        else -> currentList
                    }
                    val isCurrentlyViewed = prev.viewer?.artifact?.artifactId == id
                    prev.copy(
                        list = nextList,
                        viewer = if (isCurrentlyViewed) null else prev.viewer,
                        draft = if (isCurrentlyViewed) null else prev.draft,
                        sheet = if (isCurrentlyViewed) null else prev.sheet,
                        renameOpen = if (isCurrentlyViewed) false else prev.renameOpen,
                        confirmDelete = if (isCurrentlyViewed) false else prev.confirmDelete,
                        actionBusy = if (isCurrentlyViewed) false else prev.actionBusy,
                        actionError = if (isCurrentlyViewed) null else prev.actionError,
                    )
                }
                return@launch
            }

            // Evict stale cached detail when metadata or latestVersion changed so reloading never reverts backwards.
            withCacheIo {
                val cachedDetail = cache.readDetail(id)?.value
                if (
                    cachedDetail != null &&
                    (
                        cachedDetail.artifact.latestVersion != event.artifact.latestVersion ||
                            cachedDetail.artifact.latestVersionId != event.artifact.latestVersionId ||
                            cachedDetail.artifact.title != event.artifact.title ||
                            cachedDetail.artifact.starred != event.artifact.starred
                    )
                ) {
                    cache.removeDetail(id)
                }
                val cachedList = cache.readList()
                if (cachedList != null) {
                    val exists = cachedList.value.any { it.artifactId == id }
                    val updatedRecords = if (exists) {
                        cachedList.value.map { if (it.artifactId == id) event.artifact else it }
                    } else {
                        listOf(event.artifact) + cachedList.value
                    }
                    cache.writeList(updatedRecords, now = clock())
                }
            }
            if (!cache.current()) return@launch
            mutableState.update { prev ->
                val nextList = when (val currentList = prev.list) {
                    is ArtifactListState.Ready -> {
                        val exists = currentList.records.any { it.artifactId == id }
                        val records = if (exists) {
                            currentList.records.map { if (it.artifactId == id) event.artifact else it }
                        } else {
                            listOf(event.artifact) + currentList.records
                        }
                        currentList.copy(records = records)
                    }
                    else -> currentList
                }
                val nextViewer = prev.viewer?.let { v ->
                    if (v.artifact.artifactId == id) v.copy(artifact = event.artifact) else v
                }
                prev.copy(list = nextList, viewer = nextViewer)
            }
            onArtifactChange?.invoke(event.artifact)
        }
    }

    /**
     * Guard for viewer write mutations (`pin`, `rename`, `star`, `delete`, `restore`, `update`):
     * write-only `LocalUiOnly` / permission refusals must NOT wipe the offline cache or brick
     * mounted screens into `denied = true` (S1-P0-16); only true environment auth revocation does.
     */
    internal suspend fun stopOnWriteDenial(result: HostCallResult<*>): Boolean {
        if (!cache.current()) return true
        if (result !is HostCallResult.Failure || !result.error.isDenied) return false
        if (isWriteOnlyPermissionDenial(result.error)) return false
        return stopOnDenial(result)
    }

    internal suspend fun stopOnDenial(result: HostCallResult<*>): Boolean {
        if (!cache.current()) return true
        if (result !is HostCallResult.Failure || !result.error.isDenied) return false
        mutableState.value.draft?.let { ArtifactDrafts.markGone(environmentId, it.artifactId) }
        openSeq += 1
        readSeq += 1
        listSeq += 1
        mutableState.update {
            it.copy(
                viewer = null,
                draft = null,
                sheet = null,
                renameOpen = false,
                confirmDelete = false,
                actionBusy = false,
                list = ArtifactListState.Error(""),
                denied = true,
            )
        }
        withCacheIo { cache.clear() }
        return true
    }

    companion object {
        private val WRITE_ONLY_DENIAL_CODES: Set<String> = setOf(
            "permission_denied",
            "permission",
            "access_denied",
            "forbidden",
            "not_authorized",
        )

        internal fun isWriteOnlyPermissionDenial(error: HostCallError): Boolean {
            if (error.code in WRITE_ONLY_DENIAL_CODES) return true
            return listOfNotNull(error.code, error.message).any { raw ->
                raw.contains("local_ui_only", ignoreCase = true) ||
                    raw.contains("localuionly", ignoreCase = true)
            }
        }
    }

    private suspend fun stopOnMissing(result: HostCallResult<*>, artifactId: String): Boolean {
        if (result !is HostCallResult.Failure || !result.error.isNotFound) return false
        ArtifactDrafts.markGone(environmentId, artifactId)
        openSeq += 1
        readSeq += 1
        listSeq += 1
        mutableState.update { prev ->
            val nextList = when (val currentList = prev.list) {
                is ArtifactListState.Ready -> currentList.copy(
                    records = currentList.records.filter { it.artifactId != artifactId },
                )
                else -> ArtifactListState.Error("")
            }
            val matchesViewer = prev.viewer?.artifact?.artifactId == artifactId
            prev.copy(
                viewer = if (matchesViewer) null else prev.viewer,
                draft = if (matchesViewer) null else prev.draft,
                sheet = if (matchesViewer) null else prev.sheet,
                renameOpen = if (matchesViewer) false else prev.renameOpen,
                confirmDelete = if (matchesViewer) false else prev.confirmDelete,
                actionBusy = if (matchesViewer) false else prev.actionBusy,
                list = nextList,
            )
        }
        withCacheIo { cache.remove(artifactId) }
        return true
    }

    internal fun notePinned(detail: ArtifactDetail) {
        mutableState.update { prev ->
            val next = prev.pinnedIds.toMutableSet()
            if (hasPinnedVersion(detail)) next.add(detail.artifact.artifactId)
            else next.remove(detail.artifact.artifactId)
            prev.copy(pinnedIds = next)
        }
    }

    internal suspend fun updateRecord(record: ArtifactRecord) {
        withCacheIo {
            val cached = cache.readList()
            if (cached != null) {
                cache.writeList(
                    cached.value.map { if (it.artifactId == record.artifactId) record else it },
                    now = clock(),
                )
            }
        }
        mutableState.update { prev ->
            val nextList = when (val currentList = prev.list) {
                is ArtifactListState.Ready -> currentList.copy(
                    records = currentList.records.map { if (it.artifactId == record.artifactId) record else it },
                )
                else -> currentList
            }
            val nextViewer = prev.viewer?.let { v ->
                if (v.artifact.artifactId == record.artifactId) v.copy(artifact = record) else v
            }
            prev.copy(list = nextList, viewer = nextViewer)
        }
        onArtifactChange?.invoke(record)
    }

    private suspend fun loadListInternal(connected: Boolean) {
        val seq = ++listSeq
        val cachedPair = withCacheIo {
            val cached = cache.readList() ?: return@withCacheIo null
            cached to cache.pinnedIds(cached.value)
        }
        if (listSeq != seq || !cache.current()) return
        val cached = cachedPair?.first
        val cachedPinned = cachedPair?.second.orEmpty()
        if (!connected) {
            mutableState.update { prev ->
                if (cached == null) {
                    prev.copy(list = ArtifactListState.Error(""))
                } else {
                    prev.copy(
                        list = ArtifactListState.Ready(
                            records = cached.value,
                            source = artifactSource(false, false, cached.savedAtMs),
                        ),
                        pinnedIds = cachedPinned,
                    )
                }
            }
            return
        }
        if (cached != null) {
            mutableState.update { prev ->
                prev.copy(
                    list = ArtifactListState.Ready(
                        records = cached.value,
                        source = artifactSource(false, false, cached.savedAtMs),
                    ),
                    pinnedIds = cachedPinned,
                )
            }
        } else {
            mutableState.update { it.copy(list = ArtifactListState.Loading) }
        }
        val result = try {
            host.listArtifacts(environmentId)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            HostCallResult.Failure(si.goat.mobile.core.media.HostCallError(code = "internal", message = e.message))
        }
        if (listSeq != seq || !cache.current()) return
        if (stopOnDenial(result)) return
        when (result) {
            is HostCallResult.Success -> {
                val (records, complete) = result.value
                val pinned = withCacheIo {
                    cache.writeList(records, now = clock(), complete = complete)
                    cache.pinnedIds(records)
                }
                if (listSeq != seq || !cache.current()) return
                mutableState.update { prev ->
                    prev.copy(
                        pinnedIds = pinned,
                        list = ArtifactListState.Ready(records = records, source = ArtifactSource.Live),
                    )
                }
            }
            is HostCallResult.Failure -> {
                mutableState.update { prev ->
                    if (cached == null) {
                        prev.copy(list = ArtifactListState.Error(result.error.displayMessage.orEmpty()))
                    } else {
                        prev.copy(
                            list = ArtifactListState.Ready(
                                records = cached.value,
                                source = artifactSource(false, false, cached.savedAtMs),
                            ),
                            pinnedIds = cachedPinned,
                        )
                    }
                }
            }
        }
    }

    /**
     * The text on screen when it is of exactly [version]. The cache refuses long texts, so this can be the only copy the
     * phone has, and a lost connection must not take it away.
     */
    private fun textOnScreen(artifactId: String, version: ArtifactVersionRecord?): CachedEntry<String>? {
        val viewer = mutableState.value.viewer?.takeIf { it.artifact.artifactId == artifactId } ?: return null
        val ready = viewer.text as? ArtifactTextState.Ready ?: return null
        val shown = viewer.detail?.versions?.firstOrNull { it.version == viewer.version } ?: return null
        if (shown.versionId != version?.versionId || shown.contentSha256 != version.contentSha256) return null
        return CachedEntry(ready.text, (ready.source as? ArtifactSource.Cached)?.savedAtMs ?: clock())
    }

    private suspend fun openArtifactInternal(
        artifact: ArtifactRecord,
        connected: Boolean,
        initialVersion: Int?,
        forceInitialVersion: Boolean = false,
    ) {
        val seq = ++openSeq
        // Actions on the artifact shown before belong to it: the newly opened one starts idle.
        mutableState.update { it.copy(actionBusy = false, actionError = null) }
        val wanted = if (!forceInitialVersion && selectedVersion?.first == artifact.artifactId) {
            selectedVersion?.second
        } else {
            initialVersion
        }
        // A change made elsewhere drops the stored versions. The ones on screen are then the newest this phone has.
        val shown = mutableState.value.viewer?.takeIf { it.artifact.artifactId == artifact.artifactId && !forceInitialVersion }
        val (cached, version, storedText) = withCacheIo {
            val c = cache.readDetail(artifact.artifactId) ?: shown?.detail?.let { CachedEntry(it.copy(artifact = shown.artifact), clock()) }
            val v = c?.let { selectVersion(it.value.versions, wanted) }
            val t = v?.let { cache.readText(artifact.artifactId, it.versionId, it.contentSha256) }
            Triple(c, v, t)
        }
        if (openSeq != seq || !cache.current()) return
        val cachedText = storedText ?: textOnScreen(artifact.artifactId, version)
        val reading = ++readSeq
        mutableState.update { prev ->
            prev.copy(
                viewer = ArtifactViewerState(
                    artifact = cached?.value?.artifact ?: artifact,
                    detail = cached?.value,
                    detailSource = artifactSource(false, false, cached?.savedAtMs),
                    version = version?.version,
                    text = if (cachedText != null) {
                        ArtifactTextState.Ready(
                            text = cachedText.value,
                            source = artifactSource(false, false, cachedText.savedAtMs),
                        )
                    } else {
                        ArtifactTextState.Loading
                    },
                    pinMessage = null,
                    pinBusy = false,
                ),
            )
        }
        var detail = cached?.value
        if (connected) {
            val result = try {
                host.getArtifact(environmentId, artifact.artifactId)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                HostCallResult.Failure(si.goat.mobile.core.media.HostCallError(code = "internal", message = e.message))
            }
            if (openSeq != seq || !cache.current()) return
            if (stopOnDenial(result) || stopOnMissing(result, artifact.artifactId)) return
            if (result is HostCallResult.Success) {
                detail = result.value
                withCacheIo { cache.writeDetail(result.value, now = clock()) }
                if (openSeq != seq || !cache.current()) return
                notePinned(result.value)
                onArtifactChange?.invoke(result.value.artifact)
                mutableState.update { prev ->
                    val currentViewer = prev.viewer ?: return@update prev
                    prev.copy(
                        viewer = currentViewer.copy(
                            artifact = result.value.artifact,
                            detail = result.value,
                            detailSource = ArtifactSource.Live,
                        ),
                    )
                }
            }
        }
        if (reading == readSeq) {
            showVersionInternal(artifact, detail, wanted, connected)
        }
    }

    internal suspend fun showVersionInternal(
        artifact: ArtifactRecord,
        detail: ArtifactDetail?,
        wanted: Int?,
        connected: Boolean,
    ) {
        val seq = ++readSeq
        if (wanted != null) selectedVersion = artifact.artifactId to wanted
        val version = detail?.let { selectVersion(it.versions, wanted) }
        val onScreen = textOnScreen(artifact.artifactId, version)
        mutableState.update { prev ->
            val currentViewer = prev.viewer
            if (currentViewer == null || currentViewer.artifact.artifactId != artifact.artifactId) return@update prev
            val keepText = currentViewer.version == version?.version && currentViewer.text is ArtifactTextState.Ready
            prev.copy(
                viewer = currentViewer.copy(
                    detail = detail,
                    version = version?.version,
                    text = if (keepText) currentViewer.text else ArtifactTextState.Loading,
                ),
            )
        }
        if (seq != readSeq || !cache.current()) return
        val cached = version?.let { withCacheIo { cache.readText(artifact.artifactId, it.versionId, it.contentSha256) } } ?: onScreen
        if (seq != readSeq || !cache.current()) return
        if (cached != null) {
            mutableState.update { prev ->
                val currentViewer = prev.viewer
                if (currentViewer == null || currentViewer.artifact.artifactId != artifact.artifactId) return@update prev
                prev.copy(
                    viewer = currentViewer.copy(
                        text = ArtifactTextState.Ready(
                            text = cached.value,
                            source = artifactSource(false, false, cached.savedAtMs),
                        ),
                    ),
                )
            }
        }
        var next: ArtifactTextState = ArtifactTextState.Unavailable(null)
        if (connected && version != null) {
            val result = try {
                host.readArtifactText(environmentId, artifact.artifactId, version.version)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                HostCallResult.Failure(si.goat.mobile.core.media.HostCallError(code = "internal", message = e.message))
            }
            if (seq != readSeq || !cache.current()) return
            if (stopOnDenial(result) || stopOnMissing(result, artifact.artifactId)) return
            next = when (result) {
                is HostCallResult.Success -> {
                    withCacheIo {
                        cache.writeText(
                            artifact.artifactId,
                            version.versionId,
                            version.contentSha256,
                            result.value.text,
                            now = clock(),
                        )
                    }
                    ArtifactTextState.Ready(text = result.value.text, source = ArtifactSource.Live)
                }
                is HostCallResult.Failure -> {
                    if (cached == null) {
                        ArtifactTextState.Unavailable(result.error.displayMessage)
                    } else {
                        ArtifactTextState.Ready(
                            text = cached.value,
                            source = artifactSource(false, false, cached.savedAtMs),
                        )
                    }
                }
            }
        } else if (cached != null) {
            next = ArtifactTextState.Ready(
                text = cached.value,
                source = artifactSource(false, false, cached.savedAtMs),
            )
        }
        if (readSeq != seq || !cache.current()) return
        mutableState.update { prev ->
            val currentViewer = prev.viewer
            if (currentViewer == null || currentViewer.artifact.artifactId != artifact.artifactId) return@update prev
            prev.copy(viewer = currentViewer.copy(text = next))
        }
    }
}
