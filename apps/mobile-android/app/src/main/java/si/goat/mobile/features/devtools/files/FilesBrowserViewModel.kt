package si.goat.mobile.features.devtools.files

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.FileEntryKind
import si.goat.mobile.features.devtools.FilePreviewResult
import si.goat.mobile.features.devtools.FileSearchMatchItem
import si.goat.mobile.features.devtools.FileTreeEntryItem
import si.goat.mobile.features.devtools.FilesSnapshot
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.library.GoatLibraryClient
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.liveview.LiveViewHostRpc
import java.util.UUID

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
) : ViewModel() {

    private data class LiveFilesTarget(
        val transportEnvId: String?,
        val machineRef: JSONObject?,
        val cwd: String,
        val rawThreadId: String?,
    )

    @Volatile
    private var activeClient: GoatCoreClient = coreClient

    private val activeScope: CoroutineScope
        get() = scope ?: viewModelScope

    private val _uiState = MutableStateFlow(FilesBrowserUiState())
    val uiState: StateFlow<FilesBrowserUiState> = _uiState.asStateFlow()

    private var treeGeneration = 0L
    private var previewGeneration = 0L
    private var searchGeneration = 0L
    private var requestedPreviewStartLine = 1
    private var requestedPreviewEndLine = DEFAULT_PAGE_LINES
    private var didConsumeInitialFile = false

    private val expandedDirs = mutableSetOf<String>()
    private val entriesByDir = mutableMapOf<String, List<FileTreeEntryItem>>()
    private var liveTreeRevision = 1L

    internal fun attachClient(client: GoatCoreClient) {
        if (client !== activeClient) {
            activeClient = client
            expandedDirs.clear()
            entriesByDir.clear()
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
        return LiveFilesTarget(
            transportEnvId = transportEnv,
            machineRef = machineRef,
            cwd = cwd,
            rawThreadId = rawTid,
        )
    }

    private fun resolveAbsoluteCwd(targetEnv: String?, rawTid: String?): String {
        val explicit = explicitCwd?.trim().orEmpty()
        if (explicit.isNotEmpty() && explicit != ".") return explicit

        if (!rawTid.isNullOrBlank()) {
            val scoped = if (!targetEnv.isNullOrBlank()) HostScopedThreadId.format(targetEnv, rawTid) else rawTid
            val thread = activeClient.workspace.value.threads.firstOrNull { row ->
                row.id == scoped ||
                    row.id == threadId ||
                    ((targetEnv.isNullOrBlank() || row.environmentId == targetEnv) &&
                        HostScopedThreadId.parse(row.id, row.environmentId).threadId == rawTid)
            }
            thread?.threadCwd?.trim()?.takeIf { it.isNotEmpty() && it != "." }?.let { return it }
            thread?.workspaceRoot?.trim()?.takeIf { it.isNotEmpty() && it != "." }?.let { return it }
        }

        val libProjects = (activeClient as? GoatLibraryClient)?.libraryProjects?.value.orEmpty()
        if (!projectId.isNullOrBlank()) {
            libProjects.firstOrNull { proj ->
                proj.projectId == projectId && (targetEnv.isNullOrBlank() || proj.environmentId == targetEnv)
            }?.workspaceRoot?.trim()?.takeIf { it.isNotEmpty() && it != "." }?.let { return it }

            activeClient.newTaskCatalog.value.projects.firstOrNull { proj ->
                proj.id == projectId && (targetEnv.isNullOrBlank() || proj.environmentId == targetEnv)
            }?.workspaceRoot?.trim()?.takeIf { it.isNotEmpty() && it != "." }?.let { return it }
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

    private fun resolveTransportAndMachine(
        targetEnv: String?,
        explicitMachineId: String?,
    ): Pair<String?, JSONObject?> {
        val target = explicitMachineId?.trim()?.takeIf { it.isNotEmpty() }
            ?: targetEnv?.trim()?.takeIf { it.isNotEmpty() }
            ?: return null to null

        val catalogEnv = activeClient.newTaskCatalog.value.environments.firstOrNull { it.environmentId == target }
        val fleet = catalogEnv?.fleet
        if (fleet != null && fleet.transportEnvironmentId.isNotBlank() && fleet.transportEnvironmentId != target) {
            val machine = JSONObject()
                .put("nodeId", target)
                .put("name", catalogEnv.label.ifBlank { target })
            return fleet.transportEnvironmentId to machine
        }
        val remoteMachinesMap = (activeClient as? GoatRemoteMachinesSource)?.remoteMachines?.value.orEmpty()
        val peerDisplayName = remoteMachinesMap[target]
        if (!peerDisplayName.isNullOrBlank()) {
            val transportHub = (activeClient as? FleetHubClient)?.fleetHubId?.value
                ?.takeIf { it.isNotBlank() && it != target && it !in remoteMachinesMap }
                ?: activeClient.workspace.value.hosts
                    .firstOrNull { it.isActive && it.id != target && it.id !in remoteMachinesMap }?.id
                ?: activeClient.workspace.value.hosts
                    .firstOrNull { it.isOnline && it.id != target && it.id !in remoteMachinesMap }?.id
            val machine = JSONObject()
                .put("nodeId", target)
                .put("name", peerDisplayName)
            return transportHub to machine
        }
        if (!explicitMachineId.isNullOrBlank() && !targetEnv.isNullOrBlank() && explicitMachineId != targetEnv) {
            val label = activeClient.workspace.value.hosts.firstOrNull { it.id == explicitMachineId }?.name
                ?: explicitMachineId
            return targetEnv to JSONObject().put("nodeId", explicitMachineId).put("name", label)
        }
        return (targetEnv?.takeIf { it.isNotBlank() } ?: target) to null
    }

    private fun buildMergedLiveSnapshot(baseDir: String): FilesSnapshot {
        val visible = mutableListOf<FileTreeEntryItem>()
        fun appendChildren(dir: String) {
            for (entry in entriesByDir[dir].orEmpty()) {
                val isExpanded = entry.kind == FileEntryKind.DIRECTORY && entry.path in expandedDirs
                visible.add(entry.copy(expanded = isExpanded))
                if (isExpanded) appendChildren(entry.path)
            }
        }
        appendChildren(baseDir)
        liveTreeRevision += 1L
        return FilesSnapshot(
            revision = liveTreeRevision,
            cachedDirectoryCount = entriesByDir.size,
            cachedPreviewCount = 0,
            visibleEntries = visible,
        )
    }

    private suspend fun listEntriesLive(
        liveRpc: LiveViewHostRpc,
        dirPath: String,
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
                entriesByDir[normalizedDir] = snap.visibleEntries
                val rootBase = LiveGoatCoreClientDevSurfaces.normalizeWorkspaceDirectoryPath(_uiState.value.currentDirectoryPath)
                if (normalizedDir == rootBase) {
                    CoreValueResult.Success(buildMergedLiveSnapshot(normalizedDir))
                } else {
                    CoreValueResult.Success(buildMergedLiveSnapshot(rootBase))
                }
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

    private suspend fun searchFilesLive(
        liveRpc: LiveViewHostRpc,
        query: String,
        limit: Int,
    ): CoreValueResult<List<FileSearchMatchItem>> {
        val target = resolveLiveFilesTarget()
        val params = JSONObject().apply {
            put(
                "input",
                JSONObject().apply {
                    put("cwd", target.cwd)
                    put("query", query.trim().take(256))
                    put("limit", limit.coerceIn(1, 200))
                },
            )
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
        val dirPath = _uiState.value.currentDirectoryPath
        _uiState.update { it.copy(treeState = FilesBrowserLoadState.Loading, actionErrorMessage = null) }
        activeScope.launch {
            val liveRpc = activeClient as? LiveViewHostRpc
            val res = if (liveRpc != null) {
                listEntriesLive(liveRpc, dirPath)
            } else {
                activeClient.loadFilesSnapshot(threadId, dirPath)
            }
            when (res) {
                is CoreValueResult.Failure -> {
                    if (gen != treeGeneration) return@launch
                    _uiState.update { it.copy(treeState = FilesBrowserLoadState.Failed(res.message)) }
                }
                is CoreValueResult.Success -> {
                    if (gen != treeGeneration) return@launch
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
        val targetLine = initialLine?.takeIf { it >= 1 }
        val startLine = pageStartForLine(targetLine)
        val endLine = startLine + MAX_PREVIEW_WINDOW_LINES - 1
        openFilePreview(
            path = targetPath,
            startLine = startLine,
            endLine = endLine,
            scrollToPreview = true,
            highlightLine = targetLine,
        )
    }

    fun refresh() {
        val gen = ++treeGeneration
        val observedPreviewGen = previewGeneration
        val capturedPreviewPath = _uiState.value.selectedFilePath
        val capturedStartLine = requestedPreviewStartLine
        val capturedEndLine = requestedPreviewEndLine
        val dirPath = _uiState.value.currentDirectoryPath
        _uiState.update { it.copy(actionErrorMessage = null) }
        activeScope.launch {
            val liveRpc = activeClient as? LiveViewHostRpc
            val res = if (liveRpc != null) {
                val baseRes = listEntriesLive(liveRpc, dirPath)
                if (baseRes is CoreValueResult.Success) {
                    val normalizedBase = LiveGoatCoreClientDevSurfaces.normalizeWorkspaceDirectoryPath(dirPath)
                    val expandedChildren = expandedDirs.filter { dir ->
                        dir != normalizedBase && (normalizedBase.isEmpty() || dir.startsWith("$normalizedBase/"))
                    }
                    var latest = baseRes
                    for (childDir in expandedChildren) {
                        val childRes = listEntriesLive(liveRpc, childDir)
                        if (childRes is CoreValueResult.Success) latest = childRes
                    }
                    latest
                } else {
                    baseRes
                }
            } else {
                activeClient.invalidateFilePath(threadId, dirPath)
            }
            when (res) {
                is CoreValueResult.Failure -> {
                    if (gen != treeGeneration) return@launch
                    applyTreeFailureIfLoading(res.message)
                }
                is CoreValueResult.Success -> {
                    if (gen != treeGeneration) return@launch
                    _uiState.update { it.copy(treeState = FilesBrowserLoadState.Loaded(res.value)) }
                    // Refresh preview ONLY if the user did not paginate, switch, or close preview while refreshing.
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
        }
    }

    fun navigateToDirectory(dirPath: String) {
        WorkspacePathValidator.validateRelativePath(dirPath, allowEmpty = true)?.let { error ->
            _uiState.update { it.copy(actionErrorMessage = error) }
            return
        }
        // Atomically invalidate and clear any in-flight or open preview so failed nav never strands Loading.
        val navPreviewGen = ++previewGeneration
        requestedPreviewStartLine = 1
        requestedPreviewEndLine = DEFAULT_PAGE_LINES
        _uiState.update {
            it.copy(
                selectedFilePath = null,
                highlightedLine = null,
                previewState = FilePreviewLoadState.Idle,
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
            val liveRpc = activeClient as? LiveViewHostRpc
            val res = if (liveRpc != null) {
                val target = resolveLiveFilesTarget()
                val normalizedDir = LiveGoatCoreClientDevSurfaces.normalizeWorkspaceDirectoryPath(dirPath)
                val params = JSONObject().apply {
                    put("cwd", target.cwd)
                    put("directoryPath", normalizedDir)
                    target.rawThreadId?.let { put("threadId", it) }
                    target.machineRef?.let { put("machine", it) }
                }
                when (val rpcRes = liveRpc.performLiveViewRpc(
                    target.transportEnvId,
                    LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_LIST_ENTRIES,
                    params,
                    freshCid(),
                )) {
                    is CoreValueResult.Failure -> rpcRes
                    is CoreValueResult.Success -> {
                        val parsed = LiveGoatCoreClientDevParsers.parseFilesSnapshot(rpcRes.value)
                        entriesByDir[normalizedDir] = parsed.visibleEntries
                        expandedDirs.add(normalizedDir)
                        CoreValueResult.Success(buildMergedLiveSnapshot(normalizedDir))
                    }
                }
            } else {
                activeClient.setDirectoryExpanded(threadId, dirPath, expanded = true)
            }
            when (res) {
                is CoreValueResult.Failure -> {
                    if (gen != treeGeneration) return@launch
                    applyTreeFailureIfLoading(res.message)
                }
                is CoreValueResult.Success -> {
                    if (gen != treeGeneration) return@launch
                    _uiState.update { current ->
                        // Preserve any newer preview opened by the user while directory navigation was in flight.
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
    }

    fun toggleDirectory(entry: FileTreeEntryItem) {
        if (entry.kind != FileEntryKind.DIRECTORY) return
        WorkspacePathValidator.validateRelativePath(entry.path, allowEmpty = false)?.let { error ->
            _uiState.update { it.copy(actionErrorMessage = error) }
            return
        }
        val gen = ++treeGeneration
        _uiState.update { it.copy(actionErrorMessage = null) }
        val nextExpanded = !entry.expanded
        activeScope.launch {
            val liveRpc = activeClient as? LiveViewHostRpc
            val res = if (liveRpc != null) {
                if (!nextExpanded) {
                    expandedDirs.remove(entry.path)
                    val base = LiveGoatCoreClientDevSurfaces.normalizeWorkspaceDirectoryPath(_uiState.value.currentDirectoryPath)
                    CoreValueResult.Success(buildMergedLiveSnapshot(base))
                } else {
                    expandedDirs.add(entry.path)
                    listEntriesLive(liveRpc, entry.path)
                }
            } else {
                activeClient.setDirectoryExpanded(threadId, entry.path, expanded = nextExpanded)
            }
            when (res) {
                is CoreValueResult.Failure -> {
                    if (gen != treeGeneration) return@launch
                    if (liveRpc != null && nextExpanded) expandedDirs.remove(entry.path)
                    applyTreeFailureIfLoading(res.message)
                }
                is CoreValueResult.Success -> {
                    if (gen != treeGeneration) return@launch
                    _uiState.update { it.copy(treeState = FilesBrowserLoadState.Loaded(res.value)) }
                }
            }
        }
    }

    /**
     * Creates a folder inside the active workspace (`workspace_create_directory` when a thread is
     * attached, or `create_directory` for project-only browse) and refreshes the listing (S6-07).
     */
    fun createFolder(relativePath: String) {
        val cleaned = LiveGoatCoreClientDevSurfaces.normalizeWorkspaceDirectoryPath(relativePath)
        WorkspacePathValidator.validateRelativePath(cleaned, allowEmpty = false)?.let { error ->
            _uiState.update { it.copy(actionErrorMessage = error) }
            return
        }
        val liveRpc = activeClient as? LiveViewHostRpc
        if (liveRpc == null) {
            _uiState.update { it.copy(actionErrorMessage = "Creating folders requires a connected GOAT host.") }
            return
        }
        _uiState.update { it.copy(isCreatingFolder = true, actionErrorMessage = null) }
        activeScope.launch {
            val target = resolveLiveFilesTarget()
            val createResult = if (target.rawThreadId != null) {
                val params = JSONObject().apply {
                    put("cwd", target.cwd)
                    put("threadId", target.rawThreadId)
                    put("relativePath", cleaned)
                    target.machineRef?.let { put("machine", it) }
                }
                liveRpc.performLiveViewRpc(
                    target.transportEnvId,
                    LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_CREATE_DIRECTORY,
                    params,
                    freshCid(),
                )
            } else {
                val lastSlash = cleaned.lastIndexOf('/')
                val parentPath = if (lastSlash >= 0) {
                    "${target.cwd.trimEnd('/')}/${cleaned.substring(0, lastSlash)}"
                } else {
                    target.cwd
                }
                val leafName = if (lastSlash >= 0) cleaned.substring(lastSlash + 1) else cleaned
                val params = JSONObject().apply {
                    put("parentPath", parentPath)
                    put("name", leafName)
                    target.machineRef?.let { put("machine", it) }
                }
                liveRpc.performLiveViewRpc(
                    target.transportEnvId,
                    LiveGoatCoreClientDevSurfaces.METHOD_CREATE_DIRECTORY,
                    params,
                    freshCid(),
                )
            }
            when (createResult) {
                is CoreValueResult.Failure -> {
                    _uiState.update { it.copy(isCreatingFolder = false, actionErrorMessage = createResult.message) }
                }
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
            _uiState.update {
                it.copy(
                    previewState = FilePreviewLoadState.Failed(error),
                    actionErrorMessage = error,
                )
            }
            return
        }
        val gen = ++previewGeneration
        val clampedStart = maxOf(1, startLine)
        val clampedEnd = minOf(maxOf(clampedStart, endLine), clampedStart + MAX_PREVIEW_WINDOW_LINES - 1)
        requestedPreviewStartLine = clampedStart
        requestedPreviewEndLine = clampedEnd
        _uiState.update {
            it.copy(
                selectedFilePath = path,
                highlightedLine = highlightLine,
                previewState = FilePreviewLoadState.Loading,
                pendingScrollToPreview = scrollToPreview,
                actionErrorMessage = null,
            )
        }
        activeScope.launch {
            val liveRpc = activeClient as? LiveViewHostRpc
            val res = if (liveRpc != null) {
                readFileLive(liveRpc, path, startLine = clampedStart, endLine = clampedEnd)
            } else {
                activeClient.loadFilePreview(threadId, path, startLine = clampedStart, endLine = clampedEnd)
            }
            when (res) {
                is CoreValueResult.Failure -> {
                    if (gen != previewGeneration) return@launch
                    _uiState.update {
                        it.copy(
                            selectedFilePath = path,
                            previewState = FilePreviewLoadState.Failed(res.message),
                        )
                    }
                }
                is CoreValueResult.Success -> {
                    if (gen != previewGeneration) return@launch
                    _uiState.update {
                        it.copy(
                            selectedFilePath = path,
                            previewState = FilePreviewLoadState.Loaded(res.value),
                        )
                    }
                }
            }
        }
    }

    /** Retries the active preview using its previously requested line window rather than resetting to page 1. */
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

    fun consumeScrollToPreview() {
        _uiState.update { it.copy(pendingScrollToPreview = false) }
    }

    private fun applyTreeFailureIfLoading(message: String) {
        _uiState.update { current ->
            val nextTreeState = if (current.treeState is FilesBrowserLoadState.Loading ||
                current.treeState is FilesBrowserLoadState.Idle
            ) {
                FilesBrowserLoadState.Failed(message)
            } else {
                current.treeState
            }
            current.copy(
                treeState = nextTreeState,
                actionErrorMessage = message,
            )
        }
    }

    fun loadPreviousPreviewPage() {
        val loaded = (_uiState.value.previewState as? FilePreviewLoadState.Loaded)?.result ?: return
        val slice = loaded.slice ?: return
        if (slice.startLine <= 1) return
        val prevStart = maxOf(1, slice.startLine - MAX_PREVIEW_WINDOW_LINES)
        val prevEnd = prevStart + MAX_PREVIEW_WINDOW_LINES - 1
        openFilePreview(loaded.meta.path, startLine = prevStart, endLine = prevEnd)
    }

    fun loadNextPreviewPage() {
        val loaded = (_uiState.value.previewState as? FilePreviewLoadState.Loaded)?.result ?: return
        val slice = loaded.slice ?: return
        if (!slice.hasMore) return
        val nextStart = slice.endLine + 1
        val nextEnd = nextStart + MAX_PREVIEW_WINDOW_LINES - 1
        openFilePreview(loaded.meta.path, startLine = nextStart, endLine = nextEnd)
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
            )
        }
    }

    fun dismissError() {
        _uiState.update { it.copy(actionErrorMessage = null) }
    }

    fun updateSearchQuery(query: String) {
        val trimmed = query.trim()
        val gen = ++searchGeneration
        if (trimmed.isEmpty()) {
            _uiState.update { it.copy(searchQuery = query, searchResults = emptyList(), isSearching = false) }
            return
        }
        _uiState.update {
            it.copy(
                searchQuery = query,
                searchResults = emptyList(),
                isSearching = true,
                actionErrorMessage = null,
            )
        }
        activeScope.launch {
            val liveRpc = activeClient as? LiveViewHostRpc
            val res = if (liveRpc != null) {
                searchFilesLive(liveRpc, trimmed, limit = 40)
            } else {
                activeClient.searchFiles(threadId, trimmed, limit = 40)
            }
            when (res) {
                is CoreValueResult.Failure -> {
                    if (gen != searchGeneration) return@launch
                    _uiState.update {
                        it.copy(
                            searchResults = emptyList(),
                            isSearching = false,
                            actionErrorMessage = res.message,
                        )
                    }
                }
                is CoreValueResult.Success -> {
                    if (gen != searchGeneration) return@launch
                    _uiState.update { it.copy(searchResults = res.value, isSearching = false) }
                }
            }
        }
    }

    companion object {
        const val DEFAULT_PAGE_LINES = 200
        const val MAX_PREVIEW_WINDOW_LINES = 200

        fun pageStartForLine(line: Int?): Int {
            if (line == null || line <= 1) return 1
            return ((line - 1) / MAX_PREVIEW_WINDOW_LINES) * MAX_PREVIEW_WINDOW_LINES + 1
        }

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
                    threadId = threadId,
                    coreClient = coreClient,
                    environmentId = environmentId,
                    projectId = projectId,
                    explicitCwd = explicitCwd,
                    machineId = machineId,
                    initialFilePath = initialFilePath,
                    initialLine = initialLine,
                ) as T
            }
        }
    }
}
