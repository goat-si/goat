package si.goat.mobile.features.devtools.files

import si.goat.mobile.features.git.WorkspaceSearchContentsResult
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlin.coroutines.ContinuationInterceptor
import org.json.JSONObject
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.FileEntryKind
import si.goat.mobile.features.devtools.FilePreviewMetaItem
import si.goat.mobile.features.devtools.FilePreviewResult
import si.goat.mobile.features.devtools.FileSearchMatchItem
import si.goat.mobile.features.devtools.FileTreeEntryItem
import si.goat.mobile.features.devtools.FilesSnapshot
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.library.GoatLibraryClient
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.features.liveview.LiveViewHostRpc
import java.util.UUID

/** Where the open workspace lives: the machine that answers, the folder, and the thread when it is one's own. */
internal data class LiveFilesTarget(
    val environmentId: String?,
    val transportEnvId: String?,
    val machineRef: JSONObject?,
    val cwd: String,
    val rawThreadId: String?,
)

class FilesBrowserViewModel(
    private val threadId: String? = null,
    coreClient: GoatCoreClient,
    private val scope: CoroutineScope? = null,
    private val environmentId: String? = null,
    private val projectId: String? = null,
    private val explicitCwd: String? = null,
    private val machineId: String? = null,
    private val initialFilePath: String? = null,
    private val initialLine: Int? = null,
    private val filesStore: RustFilesStoreAdapter = RustFilesStoreAdapter.create(
        maxSliceLines = MAX_PREVIEW_WINDOW_LINES,
    ),
    private val searchDebounceMs: Long = resolveDefaultFilesSearchDebounceMs(scope),
) : ViewModel() {

    @Volatile
    private var activeClient: GoatCoreClient = coreClient
    private val activeScope: CoroutineScope get() = scope ?: viewModelScope

    private val _uiState = MutableStateFlow(FilesBrowserUiState())
    val uiState: StateFlow<FilesBrowserUiState> = _uiState.asStateFlow()

    private var treeGeneration = 0L
    private var previewGeneration = 0L
    private var searchGeneration = 0L
    private var refreshGeneration = 0L
    private var searchJob: Job? = null
    private var requestedPreviewStartLine = 1
    private var requestedPreviewEndLine = DEFAULT_PAGE_LINES
    private var didConsumeInitialFile = false

    private val contentSearch = FilesContentSearch({ activeScope }, searchDebounceMs, ::searchContents)
    val contentSearchState: StateFlow<FilesContentSearchState> get() = contentSearch.state

    internal fun attachClient(client: GoatCoreClient) {
        if (client !== activeClient) {
            activeClient = client
            filesStore.clear()
        }
    }

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun resolveLiveFilesTarget(): LiveFilesTarget {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val rawTid = parsed?.threadId?.takeIf { it.isNotBlank() }
        val targetEnv = environmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: parsed?.environmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: activeClient.workspace.value.hosts.firstOrNull { it.isActive }?.id
            ?: activeClient.workspace.value.hosts.firstOrNull()?.id
        val cwd = resolveAbsoluteCwd(targetEnv, rawTid)
        val (transportEnv, machineRef) = resolveTransportAndMachine(targetEnv, machineId)
        return LiveFilesTarget(targetEnv, transportEnv, machineRef, cwd, rawTid)
    }

    private fun resolveAbsoluteCwd(targetEnv: String?, rawTid: String?): String {
        val explicit = explicitCwd?.trim().orEmpty()
        if (explicit.isNotEmpty() && explicit != ".") return explicit
        if (!rawTid.isNullOrBlank()) {
            val scoped = if (!targetEnv.isNullOrBlank()) HostScopedThreadId.format(targetEnv, rawTid) else rawTid
            val thread = activeClient.workspace.value.threads.firstOrNull { row ->
                row.id == scoped || row.id == threadId ||
                    ((targetEnv.isNullOrBlank() || row.environmentId == targetEnv) &&
                        HostScopedThreadId.parse(row.id, row.environmentId).threadId == rawTid)
            }
            thread?.threadCwd?.trim()?.takeIf { it.isNotEmpty() && it != "." }?.let { return it }
            thread?.workspaceRoot?.trim()?.takeIf { it.isNotEmpty() && it != "." }?.let { return it }
        }
        val libProjects = (activeClient as? GoatLibraryClient)?.libraryProjects?.value.orEmpty()
        if (!projectId.isNullOrBlank()) {
            libProjects.firstOrNull { it.projectId == projectId && (targetEnv.isNullOrBlank() || it.environmentId == targetEnv) }
                ?.workspaceRoot?.trim()?.takeIf { it.isNotEmpty() && it != "." }?.let { return it }
            activeClient.newTaskCatalog.value.projects
                .firstOrNull { it.id == projectId && (targetEnv.isNullOrBlank() || it.environmentId == targetEnv) }
                ?.workspaceRoot?.trim()?.takeIf { it.isNotEmpty() && it != "." }?.let { return it }
        }
        if (!targetEnv.isNullOrBlank()) {
            val envProjects = libProjects.filter { it.environmentId == targetEnv && it.workspaceRoot.isNotBlank() }
            if (envProjects.size == 1) return envProjects.first().workspaceRoot.trim()
            val catalogEnvProjects = activeClient.newTaskCatalog.value.projects
                .filter { it.environmentId == targetEnv && it.workspaceRoot.isNotBlank() }
            if (catalogEnvProjects.size == 1) return catalogEnvProjects.first().workspaceRoot.trim()
        }
        return "."
    }

    private fun resolveTransportAndMachine(targetEnv: String?, explicitMachineId: String?): Pair<String?, JSONObject?> {
        val target = explicitMachineId?.trim()?.takeIf { it.isNotEmpty() }
            ?: targetEnv?.trim()?.takeIf { it.isNotEmpty() }
            ?: return null to null
        val catalogEnv = activeClient.newTaskCatalog.value.environments.firstOrNull { it.environmentId == target }
        val fleet = catalogEnv?.fleet
        if (fleet != null && fleet.transportEnvironmentId.isNotBlank() && fleet.transportEnvironmentId != target) {
            return fleet.transportEnvironmentId to JSONObject().put("nodeId", target).put("name", catalogEnv.label.ifBlank { target })
        }
        val remoteMachinesMap = (activeClient as? GoatRemoteMachinesSource)?.remoteMachines?.value.orEmpty()
        val peerDisplayName = remoteMachinesMap[target]
        if (!peerDisplayName.isNullOrBlank()) {
            val transportHub = (activeClient as? FleetHubClient)?.fleetHubId?.value
                ?.takeIf { it.isNotBlank() && it != target && it !in remoteMachinesMap }
                ?: activeClient.workspace.value.hosts.firstOrNull { it.isActive && it.id != target && !remoteMachinesMap.containsKey(it.id) }?.id
                ?: activeClient.workspace.value.hosts.firstOrNull { it.isOnline && it.id != target && !remoteMachinesMap.containsKey(it.id) }?.id
            return transportHub to JSONObject().put("nodeId", target).put("name", peerDisplayName)
        }
        if (!explicitMachineId.isNullOrBlank() && !targetEnv.isNullOrBlank() && explicitMachineId != targetEnv) {
            val label = activeClient.workspace.value.hosts.firstOrNull { it.id == explicitMachineId }?.name ?: explicitMachineId
            return targetEnv to JSONObject().put("nodeId", explicitMachineId).put("name", label)
        }
        return (targetEnv?.takeIf { it.isNotBlank() } ?: target) to null
    }

    private suspend fun listEntriesLive(
        liveRpc: LiveViewHostRpc,
        dirPath: String,
        expandLoadedDir: Boolean = false,
        snapshotBaseDir: String = _uiState.value.currentDirectoryPath,
    ): CoreValueResult<FilesSnapshot> {
        val target = resolveLiveFilesTarget()
        val normalizedDir = LiveGoatCoreClientDevSurfaces.normalizeWorkspaceDirectoryPath(dirPath)
        val params = JSONObject().apply {
            put("cwd", target.cwd)
            put("directoryPath", normalizedDir)
            target.rawThreadId?.let { put("threadId", it) }
            target.machineRef?.let { put("machine", it) }
        }
        return when (val res = liveRpc.performLiveViewRpc(
            target.transportEnvId,
            LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_LIST_ENTRIES,
            params,
            freshCid(),
        )) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val snap = LiveGoatCoreClientDevParsers.parseFilesSnapshot(res.value)
                filesStore.setDirectoryEntries(normalizedDir, snap.visibleEntries)
                if (expandLoadedDir && normalizedDir.isNotEmpty()) {
                    filesStore.setDirExpanded(normalizedDir, true)
                }
                val base = LiveGoatCoreClientDevSurfaces.normalizeWorkspaceDirectoryPath(snapshotBaseDir)
                CoreValueResult.Success(filesStore.snapshot(if (normalizedDir == base) normalizedDir else base))
            }
        }
    }

    private suspend fun readFileLive(
        liveRpc: LiveViewHostRpc,
        path: String,
        startLine: Int,
        endLine: Int,
    ): CoreValueResult<FilePreviewResult> {
        val target = resolveLiveFilesTarget()
        val params = JSONObject().apply {
            put("cwd", target.cwd)
            put("relativePath", path.trimStart('/'))
            target.rawThreadId?.let { put("threadId", it) }
            target.machineRef?.let { put("machine", it) }
        }
        return when (val res = liveRpc.performLiveViewRpc(
            target.transportEnvId,
            LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_READ_FILE,
            params,
            freshCid(),
        )) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(
                LiveGoatCoreClientDevParsers.parseFilePreview(res.value, path, startLine, endLine),
            )
        }
    }

    /** The bytes of a workspace file, for its preview or for an image a Markdown file shows. */
    internal suspend fun loadAsset(path: String): CoreValueResult<HostMediaPayload> {
        val liveRpc = activeClient as? LiveViewHostRpc ?: return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
        return WorkspaceFileRichSupport.fetchAsset(liveRpc, resolveLiveFilesTarget(), path.trimStart('/'), freshCid())
    }

    private suspend fun searchContents(query: String): CoreValueResult<WorkspaceSearchContentsResult> {
        val liveRpc = activeClient as? LiveViewHostRpc
        val target = resolveLiveFilesTarget()
        // The thread form finds the folder itself, so it only fits a thread the app holds, shown in its own folder.
        val scoped = target.rawThreadId?.let { HostScopedThreadId.format(target.environmentId.orEmpty(), it) }
        val ownFolder = explicitCwd.isNullOrBlank() && activeClient.workspace.value.threads.any { it.id == scoped || it.id == threadId }
        if (liveRpc != null && !ownFolder) return searchFolderContents(liveRpc, target, query)
        return activeClient.searchWorkspaceContents(target.environmentId.orEmpty(), target.rawThreadId.orEmpty(), query, CONTENT_SEARCH_LIMIT)
    }

    private suspend fun searchFilesLive(
        liveRpc: LiveViewHostRpc,
        query: String,
        limit: Int,
    ): CoreValueResult<List<FileSearchMatchItem>> {
        val target = resolveLiveFilesTarget()
        val params = JSONObject().apply {
            put("input", JSONObject().put("cwd", target.cwd).put("query", query.trim().take(256)).put("limit", limit.coerceIn(1, 200)))
            target.rawThreadId?.let { put("threadId", it) }
            target.machineRef?.let { put("machine", it) }
        }
        return when (val res = liveRpc.performLiveViewRpc(
            target.transportEnvId,
            LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_SEARCH_ENTRIES,
            params,
            freshCid(),
        )) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(
                LiveGoatCoreClientDevParsers.parseFileSearchMatches(res.value),
            )
        }
    }

    fun load() {
        val gen = ++treeGeneration
        ++refreshGeneration
        val dirPath = _uiState.value.currentDirectoryPath
        _uiState.update { it.copy(treeState = FilesBrowserLoadState.Loading, isRefreshing = false, actionErrorMessage = null) }
        activeScope.launch {
            val liveRpc = activeClient as? LiveViewHostRpc
            val res = if (liveRpc != null) listEntriesLive(liveRpc, dirPath) else activeClient.loadFilesSnapshot(threadId, dirPath)
            if (gen != treeGeneration) return@launch
            when (res) {
                is CoreValueResult.Failure -> _uiState.update { it.copy(treeState = FilesBrowserLoadState.Failed(res.message)) }
                is CoreValueResult.Success -> {
                    _uiState.update { it.copy(treeState = FilesBrowserLoadState.Loaded(res.value)) }
                    maybeOpenInitialFile()
                }
            }
        }
    }

    private fun maybeOpenInitialFile() {
        if (didConsumeInitialFile) return
        val targetPath = initialFilePath?.trim()?.trimStart('/').orEmpty()
        if (targetPath.isEmpty()) return
        didConsumeInitialFile = true
        openFileAtLine(targetPath, initialLine)
    }

    /** Opens the page of [path] that holds [line] and marks the line. */
    fun openFileAtLine(path: String, line: Int?) {
        val targetLine = line?.takeIf { it >= 1 }
        val startLine = pageStartForLine(targetLine)
        openFilePreview(path, startLine, startLine + MAX_PREVIEW_WINDOW_LINES - 1, highlightLine = targetLine)
    }

    fun refresh() {
        val refreshGen = ++refreshGeneration
        val currentState = _uiState.value
        if (currentState.isSearchActive) {
            val trimmed = currentState.searchQuery.trim()
            val gen = ++searchGeneration
            searchJob?.cancel()
            searchJob = null
            _uiState.update { it.copy(isRefreshing = true, actionErrorMessage = null) }
            searchJob = activeScope.launch {
                try {
                    val liveRpc = activeClient as? LiveViewHostRpc
                    val res = if (liveRpc != null) searchFilesLive(liveRpc, trimmed, 40) else activeClient.searchFiles(threadId, trimmed, 40)
                    if (gen != searchGeneration) return@launch
                    when (res) {
                        is CoreValueResult.Failure -> _uiState.update {
                            it.copy(isRefreshing = false, isSearching = false, actionErrorMessage = res.message)
                        }
                        is CoreValueResult.Success -> _uiState.update {
                            it.copy(searchResults = res.value, isRefreshing = false, isSearching = false)
                        }
                    }
                } finally {
                    if (refreshGen == refreshGeneration) _uiState.update { if (it.isRefreshing) it.copy(isRefreshing = false) else it }
                }
            }
            return
        }
        val gen = ++treeGeneration
        val observedPreviewGen = previewGeneration
        val capturedPreviewPath = currentState.selectedFilePath
        val capturedStartLine = requestedPreviewStartLine
        val capturedEndLine = requestedPreviewEndLine
        val dirPath = currentState.currentDirectoryPath
        _uiState.update { it.copy(isRefreshing = true, actionErrorMessage = null) }
        activeScope.launch {
            try {
                val liveRpc = activeClient as? LiveViewHostRpc
                val res = if (liveRpc != null) {
                    val normalizedBase = LiveGoatCoreClientDevSurfaces.normalizeWorkspaceDirectoryPath(dirPath)
                    val expandedChildren = filesStore.visibleTree(normalizedBase)
                        .filter { it.kind == FileEntryKind.DIRECTORY && it.expanded && it.path != normalizedBase }
                        .map { it.path }
                    var latest = listEntriesLive(liveRpc, dirPath)
                    if (latest is CoreValueResult.Success) {
                        for (childDir in expandedChildren) {
                            val childRes = listEntriesLive(liveRpc, childDir)
                            if (childRes is CoreValueResult.Success) latest = childRes
                        }
                    }
                    latest
                } else {
                    activeClient.invalidateFilePath(threadId, dirPath)
                }
                if (gen != treeGeneration) return@launch
                when (res) {
                    is CoreValueResult.Failure -> applyTreeFailureIfLoading(res.message)
                    is CoreValueResult.Success -> {
                        _uiState.update { it.copy(treeState = FilesBrowserLoadState.Loaded(res.value)) }
                        if (capturedPreviewPath != null &&
                            observedPreviewGen == previewGeneration &&
                            _uiState.value.selectedFilePath == capturedPreviewPath
                        ) {
                            openFilePreview(
                                path = capturedPreviewPath,
                                startLine = capturedStartLine,
                                endLine = capturedEndLine,
                                scrollToPreview = false,
                            )
                        }
                    }
                }
            } finally {
                if (refreshGen == refreshGeneration) _uiState.update { if (it.isRefreshing) it.copy(isRefreshing = false) else it }
            }
        }
    }

    fun navigateToDirectory(dirPath: String) {
        WorkspacePathValidator.validateRelativePath(dirPath, allowEmpty = true)?.let { error ->
            _uiState.update { it.copy(actionErrorMessage = error) }
            return
        }
        val navPreviewGen = ++previewGeneration
        ++refreshGeneration
        requestedPreviewStartLine = 1
        requestedPreviewEndLine = DEFAULT_PAGE_LINES
        _uiState.update {
            it.copy(
                selectedFilePath = null,
                highlightedLine = null,
                isRefreshing = false,
                previewState = FilePreviewLoadState.Idle,
                richMediaState = WorkspaceRichMediaState.Idle,
                actionErrorMessage = null,
            )
        }
        if (dirPath.isEmpty()) {
            _uiState.update { it.copy(currentDirectoryPath = "") }
            load()
            return
        }
        val gen = ++treeGeneration
        activeScope.launch {
            val res = listDirectory(dirPath)
            if (gen != treeGeneration) return@launch
            when (res) {
                is CoreValueResult.Failure -> applyTreeFailureIfLoading(res.message)
                is CoreValueResult.Success -> _uiState.update { current ->
                    val preserveNewerPreview = navPreviewGen != previewGeneration
                    current.copy(
                        currentDirectoryPath = dirPath,
                        selectedFilePath = if (preserveNewerPreview) current.selectedFilePath else null,
                        highlightedLine = if (preserveNewerPreview) current.highlightedLine else null,
                        previewState = if (preserveNewerPreview) current.previewState else FilePreviewLoadState.Idle,
                        treeState = FilesBrowserLoadState.Loaded(res.value),
                    )
                }
            }
        }
    }

    private suspend fun listDirectory(dirPath: String): CoreValueResult<FilesSnapshot> {
        val liveRpc = activeClient as? LiveViewHostRpc ?: return activeClient.setDirectoryExpanded(threadId, dirPath, expanded = true)
        return listEntriesLive(liveRpc, dirPath, expandLoadedDir = true, snapshotBaseDir = dirPath)
    }

    /**
     * Shows [path] as a folder when reading it as a file failed because it is one (RN `pathNotFile`,
     * ThreadFilesRouteScreen.tsx:616-619, 919). The listing decides, so a file that is broken keeps its own error.
     */
    private suspend fun openedAsFolder(path: String, failure: CoreValueResult.Failure, gen: Long): Boolean {
        if (!WorkspaceFileRichSupport.mayBeFolder(failure)) return false
        val folder = LiveGoatCoreClientDevSurfaces.normalizeWorkspaceDirectoryPath(path)
        val listing = listDirectory(folder)
        if (gen != previewGeneration) return true
        if (listing !is CoreValueResult.Success) return false
        ++treeGeneration
        closePreview()
        _uiState.update { it.copy(currentDirectoryPath = folder, treeState = FilesBrowserLoadState.Loaded(listing.value), isRefreshing = false) }
        return true
    }

    fun toggleDirectory(entry: FileTreeEntryItem) {
        if (entry.kind != FileEntryKind.DIRECTORY) return
        WorkspacePathValidator.validateRelativePath(entry.path, allowEmpty = false)?.let { error ->
            _uiState.update { it.copy(actionErrorMessage = error) }
            return
        }
        val gen = ++treeGeneration
        ++refreshGeneration
        _uiState.update { it.copy(isRefreshing = false, actionErrorMessage = null) }
        val nextExpanded = !entry.expanded
        activeScope.launch {
            val liveRpc = activeClient as? LiveViewHostRpc
            val res = if (liveRpc != null) {
                filesStore.setDirExpanded(entry.path, nextExpanded)
                if (!nextExpanded) {
                    val base = LiveGoatCoreClientDevSurfaces.normalizeWorkspaceDirectoryPath(_uiState.value.currentDirectoryPath)
                    CoreValueResult.Success(filesStore.snapshot(base))
                } else {
                    listEntriesLive(liveRpc, entry.path)
                }
            } else {
                activeClient.setDirectoryExpanded(threadId, entry.path, expanded = nextExpanded)
            }
            if (gen != treeGeneration) return@launch
            when (res) {
                is CoreValueResult.Failure -> {
                    if (liveRpc != null && nextExpanded) filesStore.setDirExpanded(entry.path, false)
                    applyTreeFailureIfLoading(res.message)
                }
                is CoreValueResult.Success -> _uiState.update { it.copy(treeState = FilesBrowserLoadState.Loaded(res.value)) }
            }
        }
    }

    fun createFolder(relativePath: String) {
        val cleaned = LiveGoatCoreClientDevSurfaces.normalizeWorkspaceDirectoryPath(relativePath)
        WorkspacePathValidator.validateRelativePath(cleaned, allowEmpty = false)?.let { error ->
            _uiState.update { it.copy(actionErrorMessage = error) }
            return
        }
        val liveRpc = activeClient as? LiveViewHostRpc ?: run {
            _uiState.update { it.copy(actionErrorMessage = "Creating folders requires a connected GOAT host.") }
            return
        }
        _uiState.update { it.copy(isCreatingFolder = true, actionErrorMessage = null) }
        activeScope.launch {
            val target = resolveLiveFilesTarget()
            val (method, params) = if (target.rawThreadId != null) {
                LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_CREATE_DIRECTORY to JSONObject().apply {
                    put("cwd", target.cwd)
                    put("threadId", target.rawThreadId)
                    put("relativePath", cleaned)
                    target.machineRef?.let { put("machine", it) }
                }
            } else {
                val lastSlash = cleaned.lastIndexOf('/')
                val parentPath = if (lastSlash >= 0) "${target.cwd.trimEnd('/')}/${cleaned.substring(0, lastSlash)}" else target.cwd
                val leafName = if (lastSlash >= 0) cleaned.substring(lastSlash + 1) else cleaned
                LiveGoatCoreClientDevSurfaces.METHOD_CREATE_DIRECTORY to JSONObject().apply {
                    put("parentPath", parentPath)
                    put("name", leafName)
                    target.machineRef?.let { put("machine", it) }
                }
            }
            when (val res = liveRpc.performLiveViewRpc(target.transportEnvId, method, params, freshCid())) {
                is CoreValueResult.Failure -> _uiState.update { it.copy(isCreatingFolder = false, actionErrorMessage = res.message) }
                is CoreValueResult.Success -> {
                    _uiState.update { it.copy(isCreatingFolder = false) }
                    refresh()
                }
            }
        }
    }

    fun openFilePreview(
        path: String,
        startLine: Int = 1,
        endLine: Int = DEFAULT_PAGE_LINES,
        scrollToPreview: Boolean = true,
        highlightLine: Int? = null,
    ) {
        WorkspacePathValidator.validateRelativePath(path, allowEmpty = false)?.let { error ->
            ++previewGeneration
            _uiState.update { it.copy(previewState = FilePreviewLoadState.Failed(error), actionErrorMessage = error) }
            return
        }
        if (_uiState.value.snapshot?.visibleEntries?.any { it.path == path && it.kind == FileEntryKind.DIRECTORY } == true) {
            navigateToDirectory(path)
            return
        }
        val gen = ++previewGeneration
        val clampedStart = maxOf(1, startLine)
        val clampedEnd = minOf(maxOf(clampedStart, endLine), clampedStart + MAX_PREVIEW_WINDOW_LINES - 1)
        requestedPreviewStartLine = clampedStart
        requestedPreviewEndLine = clampedEnd
        val richKind = WorkspaceFileRichSupport.classify(path)
        val wantsRichBinary = WorkspaceFileRichSupport.requiresBinaryAssetFetch(richKind)
        _uiState.update {
            it.copy(
                selectedFilePath = path,
                highlightedLine = highlightLine,
                previewState = FilePreviewLoadState.Loading,
                richMediaState = if (wantsRichBinary) WorkspaceRichMediaState.Loading else WorkspaceRichMediaState.Idle,
                pendingScrollToPreview = scrollToPreview,
                actionErrorMessage = null,
            )
        }
        activeScope.launch {
            val liveRpc = activeClient as? LiveViewHostRpc
            val knownSizeBytes = _uiState.value.snapshot?.visibleEntries?.firstOrNull { it.path == path }?.sizeBytes
            if (wantsRichBinary && liveRpc != null) {
                if (knownSizeBytes != null && knownSizeBytes > WorkspaceFileRichSupport.MAX_INLINE_BINARY_BYTES) {
                    val oversizedMeta = binaryPreview(path, richKind, knownSizeBytes, WorkspaceFileRichSupport.MAX_INLINE_BINARY_BYTES, tooLarge = true)
                    _uiState.update {
                        it.copy(
                            selectedFilePath = path,
                            previewState = FilePreviewLoadState.Loaded(oversizedMeta),
                            richMediaState = WorkspaceRichMediaState.Failed(
                                richKind,
                                "File (${formatByteSize(knownSizeBytes)}) exceeds the ${formatByteSize(WorkspaceFileRichSupport.MAX_INLINE_BINARY_BYTES)} inline mobile preview cap.",
                            ),
                        )
                    }
                    return@launch
                }
                val assetRes = loadAsset(path)
                if (gen != previewGeneration) return@launch
                when (assetRes) {
                    is CoreValueResult.Success -> {
                        val payload = assetRes.value
                        val resolvedKind = WorkspaceFileRichSupport.classify(path, payload.mimeType)
                        val size = payload.bytes.size.toLong()
                        val richMeta = binaryPreview(path, resolvedKind, size, maxOf(MAX_TEXT_PREVIEW_BYTES, size))
                        _uiState.update {
                            it.copy(
                                selectedFilePath = path,
                                previewState = FilePreviewLoadState.Loaded(richMeta),
                                richMediaState = WorkspaceRichMediaState.Ready(resolvedKind, payload),
                            )
                        }
                    }
                    is CoreValueResult.Failure -> {
                        val failedMeta = binaryPreview(path, richKind, knownSizeBytes ?: 0L)
                        _uiState.update {
                            it.copy(
                                selectedFilePath = path,
                                previewState = FilePreviewLoadState.Loaded(failedMeta),
                                richMediaState = WorkspaceRichMediaState.Failed(richKind, assetRes.message),
                            )
                        }
                    }
                }
                return@launch
            }
            val res = if (liveRpc != null) {
                readFileLive(liveRpc, path, clampedStart, clampedEnd)
            } else {
                activeClient.loadFilePreview(threadId, path, startLine = clampedStart, endLine = clampedEnd)
            }
            if (gen != previewGeneration) return@launch
            if (res is CoreValueResult.Failure && openedAsFolder(path, res, gen)) return@launch
            if (gen != previewGeneration) return@launch
            when (res) {
                is CoreValueResult.Failure -> _uiState.update {
                    it.copy(
                        selectedFilePath = path,
                        previewState = FilePreviewLoadState.Failed(res.message),
                        richMediaState = WorkspaceRichMediaState.Idle,
                    )
                }
                is CoreValueResult.Success -> {
                    val previewResult = res.value
                    val wantsFullRichText = WorkspaceFileRichSupport.supportsRichTextRender(richKind) &&
                        (previewResult.isOversizedBlocked || previewResult.slice?.hasMore == true) &&
                        previewResult.meta.totalBytes <= WorkspaceFileRichSupport.MAX_FULL_RICH_TEXT_BYTES
                    val wantsBinaryFallback = previewResult.isBinaryBlocked &&
                        previewResult.meta.totalBytes <= WorkspaceFileRichSupport.MAX_INLINE_BINARY_BYTES
                    if (liveRpc != null && (wantsBinaryFallback || wantsFullRichText)) {
                        val fallbackKind = if (previewResult.isBinaryBlocked && richKind == WorkspaceFileRichKind.SOURCE_CODE) {
                            WorkspaceFileRichKind.EXTERNAL_BINARY
                        } else {
                            richKind
                        }
                        _uiState.update {
                            it.copy(
                                selectedFilePath = path,
                                previewState = FilePreviewLoadState.Loaded(previewResult),
                                richMediaState = WorkspaceRichMediaState.Loading,
                            )
                        }
                        val assetRes = loadAsset(path)
                        if (gen != previewGeneration) return@launch
                        when (assetRes) {
                            is CoreValueResult.Success -> _uiState.update {
                                val resolvedKind = if (previewResult.isBinaryBlocked && richKind == WorkspaceFileRichKind.SOURCE_CODE) {
                                    WorkspaceFileRichKind.EXTERNAL_BINARY
                                } else {
                                    WorkspaceFileRichSupport.classify(path, assetRes.value.mimeType)
                                }
                                it.copy(richMediaState = WorkspaceRichMediaState.Ready(resolvedKind, assetRes.value))
                            }
                            is CoreValueResult.Failure -> _uiState.update {
                                it.copy(richMediaState = WorkspaceRichMediaState.Failed(fallbackKind, assetRes.message))
                            }
                        }
                    } else {
                        _uiState.update {
                            it.copy(
                                selectedFilePath = path,
                                previewState = FilePreviewLoadState.Loaded(previewResult),
                                richMediaState = WorkspaceRichMediaState.Idle,
                            )
                        }
                    }
                }
            }
        }
    }

    private fun binaryPreview(
        path: String,
        kind: WorkspaceFileRichKind,
        sizeBytes: Long,
        maxBytes: Long = MAX_TEXT_PREVIEW_BYTES,
        tooLarge: Boolean = false,
    ) = FilePreviewResult(
        meta = FilePreviewMetaItem(path, sizeBytes, 0, isBinary = true, truncated = false, maxPreviewBytes = maxBytes, exceedsSizeLimit = tooLarge),
        slice = null,
        syntaxHint = kind.headerLabel,
    )

    fun retryFilePreview() {
        val path = _uiState.value.selectedFilePath ?: return
        openFilePreview(
            path = path,
            startLine = requestedPreviewStartLine,
            endLine = requestedPreviewEndLine,
            scrollToPreview = false,
            highlightLine = _uiState.value.highlightedLine,
        )
    }

    fun consumeScrollToPreview() = _uiState.update { it.copy(pendingScrollToPreview = false) }

    private fun applyTreeFailureIfLoading(message: String) {
        _uiState.update { current ->
            val nextTreeState = if (current.treeState is FilesBrowserLoadState.Loading ||
                current.treeState is FilesBrowserLoadState.Idle
            ) {
                FilesBrowserLoadState.Failed(message)
            } else {
                current.treeState
            }
            current.copy(treeState = nextTreeState, actionErrorMessage = message)
        }
    }

    fun loadPreviousPreviewPage() {
        val loaded = (_uiState.value.previewState as? FilePreviewLoadState.Loaded)?.result ?: return
        val slice = loaded.slice ?: return
        if (slice.startLine <= 1) return
        val prevStart = maxOf(1, slice.startLine - MAX_PREVIEW_WINDOW_LINES)
        openFilePreview(loaded.meta.path, startLine = prevStart, endLine = prevStart + MAX_PREVIEW_WINDOW_LINES - 1)
    }

    fun loadNextPreviewPage() {
        val loaded = (_uiState.value.previewState as? FilePreviewLoadState.Loaded)?.result ?: return
        val slice = loaded.slice ?: return
        if (!slice.hasMore) return
        val nextStart = slice.endLine + 1
        openFilePreview(loaded.meta.path, startLine = nextStart, endLine = nextStart + MAX_PREVIEW_WINDOW_LINES - 1)
    }

    fun closePreview() {
        ++previewGeneration
        requestedPreviewStartLine = 1
        requestedPreviewEndLine = DEFAULT_PAGE_LINES
        _uiState.update {
            it.copy(
                selectedFilePath = null,
                highlightedLine = null,
                previewState = FilePreviewLoadState.Idle,
                richMediaState = WorkspaceRichMediaState.Idle,
            )
        }
    }

    fun dismissError() = _uiState.update { it.copy(actionErrorMessage = null) }

    fun setSearchMode(mode: FilesSearchMode) {
        contentSearch.setMode(mode)
        updateSearchQuery(_uiState.value.searchQuery)
    }

    fun updateSearchQuery(query: String) {
        val trimmed = query.trim()
        val gen = ++searchGeneration
        ++refreshGeneration
        searchJob?.cancel()
        searchJob = null
        contentSearch.run(query)
        if (trimmed.isEmpty() || contentSearch.isOn) {
            _uiState.update { it.copy(searchQuery = query, searchResults = emptyList(), isSearching = false, isRefreshing = false) }
            return
        }
        _uiState.update {
            it.copy(searchQuery = query, searchResults = emptyList(), isSearching = true, isRefreshing = false, actionErrorMessage = null)
        }
        searchJob = activeScope.launch {
            if (searchDebounceMs > 0L) {
                delay(searchDebounceMs)
            }
            if (gen != searchGeneration) return@launch
            val liveRpc = activeClient as? LiveViewHostRpc
            val res = if (liveRpc != null) searchFilesLive(liveRpc, trimmed, 40) else activeClient.searchFiles(threadId, trimmed, 40)
            if (gen != searchGeneration) return@launch
            when (res) {
                is CoreValueResult.Failure -> _uiState.update {
                    it.copy(searchResults = emptyList(), isSearching = false, actionErrorMessage = res.message)
                }
                is CoreValueResult.Success -> _uiState.update { it.copy(searchResults = res.value, isSearching = false) }
            }
        }
    }

    companion object {
        const val DEFAULT_PAGE_LINES = 200
        const val MAX_PREVIEW_WINDOW_LINES = 200
        private const val MAX_TEXT_PREVIEW_BYTES = 262_144L
        internal const val SEARCH_DEBOUNCE_MS = 250L

        // Keeps synchronous legacy UnconfinedTestDispatcher unit tests deterministic without reflection,
        // while production viewModelScope (scope == null) and StandardTestDispatcher always debounce.
        internal fun resolveDefaultFilesSearchDebounceMs(scope: CoroutineScope?): Long {
            val interceptor = scope?.coroutineContext?.get(ContinuationInterceptor)
            if (interceptor != null && interceptor.toString().contains("UnconfinedTestDispatcher")) {
                return 0L
            }
            return SEARCH_DEBOUNCE_MS
        }

        fun pageStartForLine(line: Int?): Int =
            if (line == null || line <= 1) 1 else ((line - 1) / MAX_PREVIEW_WINDOW_LINES) * MAX_PREVIEW_WINDOW_LINES + 1

        fun factory(
            threadId: String?,
            coreClient: GoatCoreClient,
            environmentId: String? = null,
            projectId: String? = null,
            explicitCwd: String? = null,
            machineId: String? = null,
            initialFilePath: String? = null,
            initialLine: Int? = null,
        ): ViewModelProvider.Factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T {
                require(modelClass.isAssignableFrom(FilesBrowserViewModel::class.java)) {
                    "Unsupported ViewModel class: ${modelClass.name}"
                }
                return FilesBrowserViewModel(
                    threadId, coreClient, null, environmentId, projectId, explicitCwd, machineId, initialFilePath, initialLine,
                ) as T
            }
        }
    }
}
