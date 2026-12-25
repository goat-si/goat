package si.goat.mobile.features.threads.newtask

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.features.devtools.CoreValueResult

/** The folders of one computer, as `browse_directory` and `create_directory` show them. */
internal interface FolderHost {
    suspend fun browse(partialPath: String): CoreValueResult<HostDirectoryBrowseResult>
    suspend fun create(parent: String, name: String): CoreValueResult<HostDirectoryCreatedResult>
}

internal enum class FolderProblemKind { MISSING, UNREADABLE, NO_ANSWER, NEEDS_FULL_PATH, BAD_NAME, NAME_TAKEN, NOT_CREATED }

/** Why something did not work, and the path or name it is about. */
internal data class FolderProblem(val kind: FolderProblemKind, val subject: String)

internal data class FolderCrumb(val label: String, val path: String)

internal data class FolderBrowserState(
    /** False for a computer whose folders this phone may not list. Then only a full path can be entered. */
    val canBrowse: Boolean = true,
    /** The text of the search field: a part of a folder name, or a path. */
    val query: String = "",
    /** The open folder by its full path, blank until the computer first answered. */
    val folder: String = "",
    val home: String = "",
    val folders: List<HostDirectoryEntry> = emptyList(),
    val isTruncated: Boolean = false,
    /** What the computer found for [foundFor]. */
    val found: List<HostDirectoryEntry> = emptyList(),
    val foundFor: String? = null,
    /** A folder is being opened, made or checked, so there is nothing to start in yet. */
    val isBusy: Boolean = false,
    val isSearching: Boolean = false,
    val problem: FolderProblem? = null,
) {
    val isPathQuery: Boolean get() = isFolderPathQuery(query)

    /** The rows below the search field: the open folder's, those with the typed name in them, or those the typed path leads to. */
    val rows: List<HostDirectoryEntry>
        get() {
            val text = query.trim()
            if (text.isEmpty()) return folders
            if (isPathQuery) {
                val leaf = text.substringAfterLast('/').substringAfterLast('\\')
                return if (leaf in setOf("~", ".", "..")) found else found.filter { it.name.startsWith(leaf, ignoreCase = true) }
            }
            return (folders + found).distinctBy { it.fullPath }.filter { it.name.contains(text, ignoreCase = true) }
                .sortedBy { !it.name.startsWith(text, ignoreCase = true) }
        }

    /** The folder "Start here" is about: the typed path, else the open folder. Blank while there is none. */
    val target: String get() = if (isPathQuery) query.trim() else folder

    val canStart: Boolean get() = !isBusy && target.isNotEmpty() && (canBrowse || isPathQuery)

    val crumbs: List<FolderCrumb> get() = folderCrumbs(folder, home)

    val parent: String? get() = folderAbove(folder)
}

/** A plain name filters the open folder. Anything with a separator in it is looked up on the computer. */
internal fun isFolderPathQuery(query: String): Boolean = query.trim().let {
    it == NO_PROJECT_ROOT || '/' in it || '\\' in it || DRIVE.matches(it)
}

private val DRIVE = Regex("^[a-zA-Z]:$")
private val NETWORK_SHARE = Regex("""^\\\\[^\\/]+[\\/][^\\/]+[\\/]*$""")

/** The folder above [path], or null at a root. A network share is one. */
internal fun folderAbove(path: String): String? = if (NETWORK_SHARE.matches(path)) null else parentDirectory(path)

/** The last segment of [path], or all of it for a root and "~". */
internal fun folderName(path: String): String =
    if (folderAbove(path) == null) path else path.trimEnd('/', '\\').let { it.substring(it.lastIndexOfAny(charArrayOf('/', '\\')) + 1) }

/** [path] with the home folder written as "~". */
internal fun folderLabel(path: String, home: String): String = when {
    home.isEmpty() -> path
    path == home -> NO_PROJECT_ROOT
    path.startsWith(home) && path.getOrNull(home.length).let { it == '/' || it == '\\' } -> NO_PROJECT_ROOT + path.substring(home.length)
    else -> path
}

/** From the root, or from "~" for a folder below the home folder, to [path]. */
internal fun folderCrumbs(path: String, home: String): List<FolderCrumb> {
    if (path.isEmpty()) return emptyList()
    return generateSequence(path) { if (it == home) null else folderAbove(it) }
        .map { FolderCrumb(if (it == home) NO_PROJECT_ROOT else folderName(it), it) }
        .toList().asReversed()
}

/**
 * Finds a folder on a computer: one folder is open and its folders are listed, a name in the search field filters
 * them, and a path there is completed by the computer. Only the newest answer counts. What it returns was read by
 * the computer and has the full path the computer gave it.
 */
internal class NewTaskFolderBrowser(
    private val host: FolderHost?,
    private val scope: CoroutineScope,
    private val start: String = NO_PROJECT_ROOT,
    home: String = "",
    query: String = "",
    private val debounceMs: Long = 250L,
) {
    private val _state = MutableStateFlow(FolderBrowserState(canBrowse = host != null, home = home, query = query))
    val state: StateFlow<FolderBrowserState> = _state
    private var opening: Job? = null
    private var lookup: Job? = null

    /** The computer while it lists its folders. It may turn out not to. */
    private val lister: FolderHost? get() = host.takeIf { _state.value.canBrowse }

    fun load() {
        if (lister == null || _state.value.folder.isNotEmpty() || opening?.isActive == true) return
        // A text that came back with the screen was not typed for another folder, so it stays.
        open(start, typed = "")
    }

    fun retry() = open(_state.value.folder.ifEmpty { NO_PROJECT_ROOT })

    fun open(path: String) = open(path, typed = _state.value.query)

    /** [typed] is the text this answers. Any other one the person typed is kept. */
    private fun open(path: String, typed: String) {
        val host = lister ?: return
        lookup?.cancel()
        busy {
            when (val result = host.browse(browsePath(path))) {
                is CoreValueResult.Failure -> fail(result, path)
                is CoreValueResult.Success -> show(result.value, path, typed)
            }
        }
    }

    private fun show(answer: HostDirectoryBrowseResult, asked: String, typed: String) {
        val folder = canonicalFolder(answer.currentDir)
            ?: return _state.update { it.copy(problem = FolderProblem(FolderProblemKind.UNREADABLE, asked)) }
        _state.update {
            it.copy(
                folder = folder,
                home = if (asked == NO_PROJECT_ROOT) folder else it.home,
                folders = answer.folders().sortedBy { entry -> entry.name.startsWith('.') },
                isTruncated = answer.truncated,
                query = if (it.query == typed) "" else it.query,
                found = emptyList(),
                foundFor = null,
                isSearching = false,
                problem = null,
            )
        }
        // The person typed on while the computer answered. That text is about the folder that is open now.
        _state.value.query.takeIf { it.isNotEmpty() }?.let(::search)
    }

    /** Names that are no Unicode can read the same, and the list shows each path once. */
    private fun HostDirectoryBrowseResult.folders() = entries.distinctBy { it.fullPath }

    fun search(text: String) {
        lookup?.cancel()
        _state.update {
            // What a path led to says nothing about the names in the open folder, and the other way round.
            val isSameKind = it.foundFor != null && isFolderPathQuery(it.foundFor) == isFolderPathQuery(text)
            it.copy(
                query = text, problem = null, isSearching = false,
                found = if (isSameKind) it.found else emptyList(), foundFor = it.foundFor.takeIf { isSameKind },
            )
        }
        val current = _state.value
        val host = lister ?: return
        // The names of a folder with very many are not all here.
        if (text.isBlank() || !(current.isPathQuery || current.isTruncated)) return
        lookup = scope.launch {
            delay(debounceMs)
            val path = typedPath(text) ?: return@launch
            _state.update { it.copy(isSearching = true) }
            val result = host.browse(path)
            if (result is CoreValueResult.Failure && result.errorCode in LISTS_NO_FOLDERS) return@launch fail(result, text)
            _state.update {
                when (result) {
                    is CoreValueResult.Success -> it.copy(isSearching = false, found = result.value.folders(), foundFor = text)
                    is CoreValueResult.Failure -> it.copy(
                        isSearching = false, found = emptyList(), foundFor = null,
                        problem = if (it.isPathQuery) problemOf(result, text.trim()) else null,
                    )
                }
            }
        }
    }

    /** The keyboard's search key: opens the typed path, or the one folder the typed name leaves. */
    fun submit() {
        val current = _state.value
        val text = current.query.trim()
        if (current.isPathQuery) return openTyped(text)
        val named = current.rows.filter { it.name.equals(text, ignoreCase = true) }
        (named.singleOrNull() ?: current.rows.singleOrNull())?.takeIf { text.isNotEmpty() }?.let { open(it.fullPath) }
    }

    private fun openTyped(text: String) {
        if (lister == null) return
        val path = typedPath(text) ?: return needsFullPath(text)
        open(path)
    }

    /** Hands [onChosen] the full path of the folder to start in, or says beside the field why there is none. */
    fun choose(onChosen: (String) -> Unit) {
        val current = _state.value
        if (!current.canStart) return
        if (!current.isPathQuery) return onChosen(current.folder)
        val text = current.query.trim()
        val host = lister
        if (host == null) {
            // Nobody can look "~" up here, and the host does not either.
            return canonicalFolder(withDriveRoot(text))?.let(onChosen) ?: needsFullPath(text)
        }
        val path = typedPath(text) ?: return needsFullPath(text)
        lookup?.cancel()
        _state.update { it.copy(isSearching = false) }
        busy {
            when (val result = host.browse(browsePath(path))) {
                is CoreValueResult.Failure -> fail(result, text)
                is CoreValueResult.Success -> {
                    val folder = canonicalFolder(result.value.currentDir)
                    // A text changed meanwhile names another folder than the one that was checked.
                    if (_state.value.query.trim() != text) return@busy
                    if (folder != null) onChosen(folder)
                    else _state.update { it.copy(problem = FolderProblem(FolderProblemKind.UNREADABLE, text)) }
                }
            }
        }
    }

    fun createFolder(name: String) {
        val host = lister ?: return
        val parent = _state.value.folder.ifEmpty { return }
        val clean = name.trim()
        if (clean.isEmpty() || clean == "." || clean == ".." || '/' in clean || '\\' in clean) {
            return _state.update { it.copy(problem = FolderProblem(FolderProblemKind.BAD_NAME, clean)) }
        }
        lookup?.cancel()
        val typed = _state.value.query
        busy {
            when (val made = host.create(parent, clean)) {
                is CoreValueResult.Failure -> _state.update {
                    it.copy(
                        problem = FolderProblem(
                            when {
                                made.errorCode == "conflict" -> FolderProblemKind.NAME_TAKEN
                                made.errorCode == "invalid_request" -> FolderProblemKind.BAD_NAME
                                made.isUnavailable -> FolderProblemKind.NO_ANSWER
                                else -> FolderProblemKind.NOT_CREATED
                            },
                            clean,
                        ),
                    )
                }
                is CoreValueResult.Success -> when (val opened = host.browse(browsePath(made.value.fullPath))) {
                    is CoreValueResult.Failure -> fail(opened, made.value.fullPath)
                    is CoreValueResult.Success -> show(opened.value, made.value.fullPath, typed)
                }
            }
        }
    }

    /** The typed text as a path the computer can look up: as it is, or below the open folder. */
    private fun typedPath(text: String): String? {
        val clean = withDriveRoot(text.trim())
        if (normalizeStartFolderPath(clean) is FolderPathResult.Valid) return clean
        val folder = _state.value.folder.ifEmpty { return null }
        return browsePath(folder) + clean
    }

    private fun withDriveRoot(text: String) = if (DRIVE.matches(text)) text + '\\' else text

    private fun needsFullPath(text: String) = _state.update { it.copy(problem = FolderProblem(FolderProblemKind.NEEDS_FULL_PATH, text)) }

    private fun busy(work: suspend () -> Unit) {
        opening?.cancel()
        _state.update { it.copy(isBusy = true, problem = null) }
        opening = scope.launch {
            work()
            // A cancelled one leaves this to the one that replaced it.
            _state.update { it.copy(isBusy = false) }
        }
    }

    private fun fail(result: CoreValueResult.Failure, subject: String) = _state.update {
        if (result.errorCode in LISTS_NO_FOLDERS) it.copy(canBrowse = false, isSearching = false) else it.copy(problem = problemOf(result, subject))
    }

    private fun problemOf(result: CoreValueResult.Failure, subject: String) = FolderProblem(
        when {
            result.errorCode == "not_found" -> FolderProblemKind.MISSING
            result.isUnavailable || result.errorCode in setOf("timeout", "unavailable") -> FolderProblemKind.NO_ANSWER
            else -> FolderProblemKind.UNREADABLE
        },
        subject,
    )

    private companion object {
        /** phone_policy.rs refuses the frame: the computer is behind another one, or this phone has no `filesystem:read`. */
        val LISTS_NO_FOLDERS = setOf("local_ui_only", "permission_denied")
    }
}
