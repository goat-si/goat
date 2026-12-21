package si.goat.mobile.features.threads.newtask

import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.features.threads.ThreadProjectLabel

/**
 * One row of "Choose project" (RN ProjectPickerRow, new-task-project-picker.ts:17-25): one project however
 * many machines and worktrees hold it. [projects] are the checkouts a tap can start in.
 */
data class ProjectPickerRow(
    val key: String,
    val title: String,
    val projects: List<NewTaskProject>,
    val machines: List<String>,
    val subtitle: String,
) {
    val representative: NewTaskProject get() = projects.first()
}

private val HOME_PREFIX = Regex("""^(?:/Users/[^/]+|/home/[^/]+|/root|[A-Za-z]:[\\/]Users[\\/][^\\/]+)(?=[\\/]|$)""")
private val TRAILING_SEPARATOR = Regex("""(.)[\\/]+$""")

/** RN `displayWorkspacePath`: the home folder shown as "~". */
fun displayWorkspacePath(workspaceRoot: String): String {
    val trimmed = workspaceRoot.trim().replace(TRAILING_SEPARATOR, "$1")
    if (trimmed == "~" || trimmed.startsWith("~/")) return trimmed
    val home = HOME_PREFIX.find(trimmed) ?: return trimmed
    return "~" + trimmed.substring(home.value.length).replace('\\', '/')
}

private val BARE_CACHE_REGEX = Regex("""--[0-9a-f]{12}(?:\.git)?$""", RegexOption.IGNORE_CASE)
private val AUXILIARY_SUFFIX_REGEX = Regex("""(?:^|[_-])(review|shard|devbuild|bare)$""", RegexOption.IGNORE_CASE)

private fun checkoutRank(project: NewTaskProject): Int {
    val leaf = workspaceFolderName(project.workspaceRoot)?.lowercase() ?: return 2
    val repoSlug = project.repositoryKey?.trim()?.split('/')?.lastOrNull { it.isNotEmpty() }?.lowercase()
    if (BARE_CACHE_REGEX.containsMatchIn(leaf)) return 3
    if (repoSlug != null && leaf == repoSlug) return 0
    if (AUXILIARY_SUFFIX_REGEX.containsMatchIn(leaf)) return 2
    return 1
}

/** RN `managedWorktreeSourceFolder`: a worktree the host made at <data dir>/worktrees/<source folder>/<name>. */
fun managedWorktreeSourceFolder(workspaceRoot: String): String? {
    val segments = workspaceRoot.trim().split('/', '\\').filter { it.isNotEmpty() }
    val count = segments.size
    if (count < 4 || segments[count - 3] != "worktrees") return null
    return if (segments.take(count - 3).any { it.startsWith(".goat") }) {
        ThreadProjectLabel.stripManagedBareRepoSuffix(segments[count - 2])
    } else {
        null
    }
}

/** RN `workspaceFolderName`: empty and drive roots have no folder name. */
fun workspaceFolderName(workspaceRoot: String): String? =
    if (Regex("""^(?:[a-zA-Z]:)?[/\\]*$""").matches(workspaceRoot)) {
        null
    } else {
        workspaceRoot.trimEnd('/', '\\').split('/', '\\').last()
    }

/** The pickable project scopes in catalog order: live, not scratch-only (NewTaskRouteScreen.tsx:401-408). */
fun pickableProjectScopes(catalog: NewTaskCatalog): List<List<NewTaskProject>> =
    catalog.projects
        .filter { !it.isArchived && !it.isScratch }
        .groupBy { it.scopeKey }
        .values
        .toList()

private fun folderKey(project: NewTaskProject) = project.environmentId + "\u0000" + displayWorkspacePath(project.workspaceRoot)

private class Cluster(val order: Int, val bases: MutableList<List<NewTaskProject>>, val attached: MutableList<List<NewTaskProject>>)

/** RN `buildProjectPickerRows` (new-task-project-picker.ts:69-185). */
fun buildProjectPickerRows(
    scopes: List<List<NewTaskProject>>,
    environmentLabels: Map<String, String>,
    startsOn: (List<NewTaskProject>) -> String? = { null },
): List<ProjectPickerRow> {
    fun isWorktree(project: NewTaskProject) = managedWorktreeSourceFolder(project.workspaceRoot) != null
    fun nameOf(scope: List<NewTaskProject>): String {
        val checkout = scope.first { !isWorktree(it) }
        return (workspaceFolderName(checkout.workspaceRoot) ?: checkout.title).lowercase()
    }
    val bases = scopes.indices.filter { index -> scopes[index].any { !isWorktree(it) } }
    val worktreeOnly = scopes.indices.filter { it !in bases }
    val clusterOf = LinkedHashMap<Int, Cluster>()
    val byName = LinkedHashMap<String, MutableList<Int>>()
    for (index in bases) {
        val scope = scopes[index]
        if (scope.first().repositoryKey != null) {
            clusterOf[index] = Cluster(index, mutableListOf(scope), mutableListOf())
        } else {
            byName.getOrPut(nameOf(scope)) { mutableListOf() } += index
        }
    }
    val clusterByName = HashMap<String, Cluster>()
    for ((name, indexes) in byName) {
        val foldersByEnvironment = HashMap<String, MutableSet<String>>()
        indexes.flatMap { scopes[it] }.filter { !isWorktree(it) }.forEach {
            foldersByEnvironment.getOrPut(it.environmentId) { HashSet() } += folderKey(it)
        }
        if (foldersByEnvironment.values.any { it.size > 1 }) {
            indexes.forEach { clusterOf[it] = Cluster(it, mutableListOf(scopes[it]), mutableListOf()) }
            continue
        }
        val cluster = Cluster(indexes.first(), indexes.mapTo(mutableListOf()) { scopes[it] }, mutableListOf())
        clusterByName[name] = cluster
        indexes.forEach { clusterOf[it] = cluster }
    }
    // A managed worktree joins the project its path names; an unknown one is not offered.
    for (index in worktreeOnly) {
        val source = scopes[index].firstNotNullOfOrNull { managedWorktreeSourceFolder(it.workspaceRoot) }
        source?.let { clusterByName[it.lowercase()] }?.attached?.add(scopes[index])
    }
    return clusterOf.values.distinct().sortedBy { it.order }.map { cluster ->
        val first = cluster.bases.first()
        val checkouts = cluster.bases.flatMap { scope -> scope.filter { !isWorktree(it) } }
            .sortedBy(::checkoutRank)
        val start = startsOn(checkouts)
        val ordered = checkouts.filter { it.environmentId == start } + checkouts.filter { it.environmentId != start }
        val machines = ordered.mapNotNull { environmentLabels[it.environmentId]?.trim()?.takeIf(String::isNotEmpty) }.distinct()
        ProjectPickerRow(
            key = first.first().scopeKey,
            title = ordered.firstOrNull()?.title ?: first.first().title,
            projects = ordered,
            machines = machines,
            subtitle = pickerSubtitle(ordered, machines),
        )
    }
}

private fun pickerSubtitle(checkouts: List<NewTaskProject>, machines: List<String>): String {
    val environments = checkouts.map { it.environmentId }.toSet()
    if (environments.size > 1) {
        val shown = machines.take(3)
        val more = environments.size - shown.size
        return if (more > 0) shown.joinToString(", ") + " +" + more else shown.joinToString(", ")
    }
    val folders = checkouts.map { displayWorkspacePath(it.workspaceRoot) }.distinct()
    val where = if (folders.size == 1) folders.first() else "${folders.size} folders"
    return machines.firstOrNull()?.let { "$it · $where" } ?: where
}

/** RN `filterProjectPickerRows`: project name, folder or machine. */
fun filterProjectPickerRows(rows: List<ProjectPickerRow>, searchText: String): List<ProjectPickerRow> {
    val query = searchText.trim().lowercase()
    if (query.isEmpty()) return rows
    return rows.filter { row ->
        query in row.title.lowercase() ||
            row.machines.any { query in it.lowercase() } ||
            row.projects.any {
                query in it.title.lowercase() || query in it.workspaceRoot.lowercase() ||
                    query in displayWorkspacePath(it.workspaceRoot).lowercase()
            }
    }
}
