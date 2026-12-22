package si.goat.mobile.features.threads.list

import android.content.Context
import android.content.SharedPreferences
import java.util.Locale
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.PaletteProject
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.settings.SettingsLocalPrefsStore
import si.goat.mobile.features.settings.SettingsProjectGrouping
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadListItemMetadata

private const val WORKSPACE_KEY_PREFIX = "project-path:"
private const val REPOSITORY_PATH_KEY_PREFIX = "repository-path:"

/** True for a key that names a path. */
internal fun isPathProjectKey(key: String): Boolean =
    key.startsWith(WORKSPACE_KEY_PREFIX) || key.startsWith(REPOSITORY_PATH_KEY_PREFIX)

private fun SettingsProjectGrouping.fitsProjectKey(key: String): Boolean = when (this) {
    SettingsProjectGrouping.REPOSITORY -> !isPathProjectKey(key)
    SettingsProjectGrouping.REPOSITORY_PATH -> !key.startsWith(WORKSPACE_KEY_PREFIX)
    SettingsProjectGrouping.SEPARATE -> key.startsWith(WORKSPACE_KEY_PREFIX) || key == SCRATCH_PROJECT_KEY
}

/** The project to ask a host's thread index for, or null for all: the list ignores [key] too, or the index has no such key. */
internal fun indexProjectKey(key: String?): String? =
    key?.takeIf { !isPathProjectKey(it) && ThreadProjectGroupingSetting.mode.value.fitsProjectKey(it) }

/**
 * Groups projects the way Settings > Project grouping says (RN `deriveLogicalProjectKey`, projectGrouping.ts:129-189).
 *
 * The phone's project catalog has no repository identity, so a repository is recognised by its folder name, and a
 * monorepo path by another project on the same machine whose folder contains it.
 */
class ThreadProjectGrouping internal constructor(
    val mode: SettingsProjectGrouping = SettingsProjectGrouping.REPOSITORY,
    internal val projects: List<PaletteProject> = emptyList(),
) {
    private class Place(val project: PaletteProject, val path: String, val identity: String)

    private val byEnvironment: Map<String, List<Place>> =
        projects.map { Place(it, cleanPath(it.workspaceRoot), identityOf(it)) }.groupBy { it.project.environmentId }
    private val keys = HashMap<PaletteProject, String>().apply { projects.forEach { put(it, deriveKey(it)) } }

    /** Whether [key] could have been picked in this mode. A key kept from another mode shows all projects, as in RN. */
    internal fun fits(key: String): Boolean = mode.fitsProjectKey(key)

    internal fun projectKey(project: PaletteProject): String = keys[project] ?: deriveKey(project)

    internal fun threadKey(thread: ThreadSummary, metadata: ThreadListItemMetadata? = null): String {
        val root = thread.workspaceRoot ?: thread.threadCwd
        val identity = canonicalRepositoryIdentity(workspaceRoot = root, projectName = thread.projectName) ?: SCRATCH_PROJECT_KEY
        if (mode == SettingsProjectGrouping.REPOSITORY || identity == SCRATCH_PROJECT_KEY) return identity
        val project = projectOf(thread.environmentId, metadata?.projectId.orEmpty(), root, identity)
        return when {
            project != null -> projectKey(project)
            mode == SettingsProjectGrouping.SEPARATE && !root.isNullOrBlank() -> workspaceKey(thread.environmentId, root)
            else -> identity
        }
    }

    internal fun draftKey(draft: PendingThreadDraft): String {
        val name = draft.projectKey ?: draft.projectName
        val project = if (mode == SettingsProjectGrouping.REPOSITORY) null else byEnvironment[draft.environmentId].orEmpty()
            .map { it.project }.let { all -> all.firstOrNull { it.id == name } ?: all.singleOrNull { it.title.equals(name, ignoreCase = true) } }
        return project?.let(::projectKey) ?: normalizeProjectKey(name)
    }

    private fun projectOf(environmentId: String, projectId: String, root: String?, identity: String): PaletteProject? {
        val candidates = byEnvironment[environmentId].orEmpty()
        val rawId = HostScopedThreadId.parse(projectId).threadId
        candidates.firstOrNull { projectId.isNotBlank() && (it.project.id == projectId || it.project.id == rawId) }?.let { return it.project }
        val path = cleanPath(root)
        if (path.isNotEmpty()) {
            candidates.filter { it.path.isNotEmpty() && (it.path == path || path.startsWith(it.path + "/")) }
                .maxByOrNull { it.path.length }?.let { return it.project }
        }
        // A managed worktree is outside its project's folder, so its name decides when only one project has it.
        return candidates.singleOrNull { it.identity == identity }?.project
    }

    private fun identityOf(project: PaletteProject): String = if (project.id == SCRATCH_PROJECT_KEY) SCRATCH_PROJECT_KEY else
        canonicalRepositoryIdentity(workspaceRoot = project.workspaceRoot, projectName = project.title.trim()) ?: SCRATCH_PROJECT_KEY

    private fun deriveKey(project: PaletteProject): String {
        val identity = identityOf(project)
        if (identity == SCRATCH_PROJECT_KEY) return identity
        return when (mode) {
            SettingsProjectGrouping.REPOSITORY -> identity
            SettingsProjectGrouping.SEPARATE ->
                if (project.workspaceRoot.isBlank()) "$WORKSPACE_KEY_PREFIX${project.environmentId}:#${project.id}"
                else workspaceKey(project.environmentId, project.workspaceRoot)
            SettingsProjectGrouping.REPOSITORY_PATH -> {
                val path = cleanPath(project.workspaceRoot)
                val parent = byEnvironment[project.environmentId].orEmpty()
                    .filter { it.identity != SCRATCH_PROJECT_KEY && it.path.isNotEmpty() && path.startsWith(it.path + "/") }
                    .maxByOrNull { it.path.length }
                if (parent == null) identity
                else "$REPOSITORY_PATH_KEY_PREFIX${parent.identity}::${path.removePrefix(parent.path + "/")}"
            }
        }
    }

    private fun workspaceKey(environmentId: String, root: String): String = "$WORKSPACE_KEY_PREFIX$environmentId:${cleanPath(root)}"

    /** Windows paths compare without case (RN `normalizeProjectPathForComparison`). */
    private fun cleanPath(path: String?): String {
        val raw = path?.trim().orEmpty()
        val windows = raw.length >= 2 && raw[1] == ':' || raw.startsWith("\\\\")
        val slashed = if (windows) raw.replace('\\', '/').lowercase(Locale.ROOT) else raw
        return slashed.trimEnd('/')
    }

    companion object {
        val Default = ThreadProjectGrouping()
    }
}

/** The project grouping chosen in Settings on this phone, updated when the person changes it. */
internal object ThreadProjectGroupingSetting {
    private val lock = Any()
    private var preferences: SharedPreferences? = null
    private val _mode = MutableStateFlow(SettingsProjectGrouping.REPOSITORY)
    val mode: StateFlow<SettingsProjectGrouping> = _mode.asStateFlow()

    // Android keeps only a weak reference to a preference listener, so this object holds it.
    private var listener: SharedPreferences.OnSharedPreferenceChangeListener? = null

    fun attach(context: Context) = synchronized(lock) {
        val app = context.applicationContext
        val prefs = app.getSharedPreferences(SettingsLocalPrefsStore.PREFS_NAME, Context.MODE_PRIVATE)
        if (preferences === prefs) return@synchronized
        preferences?.unregisterOnSharedPreferenceChangeListener(listener)
        preferences = prefs
        listener = SharedPreferences.OnSharedPreferenceChangeListener { _, _ -> _mode.value = read(app) }
            .also(prefs::registerOnSharedPreferenceChangeListener)
        _mode.value = read(app)
    }

    private fun read(context: Context): SettingsProjectGrouping {
        val (_, choices, _) = SettingsLocalPrefsStore { context }.snapshot()
        return choices[SettingsControlIds.GROUPING_MODE]?.let(SettingsProjectGrouping.entries::getOrNull) ?: SettingsProjectGrouping.REPOSITORY
    }
}
