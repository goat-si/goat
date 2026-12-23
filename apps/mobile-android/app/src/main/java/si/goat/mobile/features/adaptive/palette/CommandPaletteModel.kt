package si.goat.mobile.features.adaptive.palette

import si.goat.mobile.core.models.PaletteProject
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget

/** The palette's visible words, resolved from string resources by the composable. */
data class PaletteLabels(
    val openNotes: String,
    val newThreadIn: String,
    val newThreadInProject: (String) -> String,
    val addProject: String,
    val openSettings: String,
    val appearance: String,
    val manageEnvironments: String,
    val scheduledTasks: String,
    val usage: String,
    val archivedThreads: String,
    val openMemory: String,
    val copyThreadId: String,
    val goToFile: String,
    val openTerminal: String,
    val reviewChanges: String,
    val copyReference: String,
    val newThread: String,
    val untitledThread: String,
)

/** What the palette lists: the workspace threads, the projects from the host, the open thread and the machine names. */
data class PaletteSources(
    val threads: List<ThreadSummary>,
    val projects: List<PaletteProject>,
    val activeThread: GoatThreadRef?,
    /** Machine names by environment id; RN adds them to thread rows only with more than one machine. */
    val environmentLabels: Map<String, String>,
)

/**
 * RN CommandPalette items (features/keyboard/CommandPalette.tsx:340-583), in RN order: the actions, the open
 * thread's actions, the projects (pinned first) and the threads by recent use. A row whose screen is not
 * registered in [navigator] is left out, so the palette never offers a destination that cannot open.
 *
 * @param onCopyThreadReference the Ctrl+Shift+C action ("Copy PR link or thread"); null leaves the row out.
 * @param memoryAvailable RN memoryPaletteAvailable (memoryReachability.logic.ts): the open thread's host, or with
 *   no thread open any host, serves memory.
 * @param notesAvailable a paired computer has a notes service.
 */
fun buildCommandPaletteItems(
    navigator: GoatNavigator,
    labels: PaletteLabels,
    sources: PaletteSources,
    onNewTask: (() -> Unit)?,
    copyText: (String) -> Unit,
    onCopyThreadReference: ((GoatThreadRef) -> Unit)?,
    memoryAvailable: Boolean,
    notesAvailable: Boolean,
): List<CommandPaletteItem> {
    val actions = ArrayList<CommandPaletteItem>()
    fun action(key: String, title: String, terms: List<String>, run: () -> Unit) {
        actions += CommandPaletteItem(key = key, kind = CommandPaletteItemKind.ACTION, title = title, searchTerms = terms, run = run)
    }
    fun settingsPage(key: String, title: String, terms: List<String>, page: GoatRouteName) {
        val route = GoatRoute.settingsPageRoute(page) ?: return
        if (navigator.canOpen(GoatRouteName.Settings) && navigator.canDraw(route)) action(key, title, terms) { navigator.openSettings(route) }
    }
    if (notesAvailable && navigator.canOpen(GoatRouteName.Notes)) {
        action("notes", labels.openNotes, listOf("Open notes", "note", "markdown", "hub", "노트", "메모")) { navigator.navigate(GoatRoute.Notes) }
    }
    if (onNewTask != null) action("newTask", labels.newThreadIn, listOf("New thread in…", "new task", "chat", "create", "project"), onNewTask)
    if (navigator.canOpen(GoatRouteName.AddProject)) {
        action("addProject", labels.addProject, listOf("Add project", "folder", "clone", "repository", "git")) { navigator.navigate(GoatRoute.AddProject()) }
    }
    if (navigator.canOpen(GoatRouteName.Settings)) {
        action("settings", labels.openSettings, listOf("Open settings", "preferences", "configuration")) { navigator.selectSettingsTab() }
    }
    settingsPage("appearance", labels.appearance, listOf("Appearance", "theme", "colors", "dark", "light"), GoatRouteName.SettingsAppearance)
    settingsPage("environments", labels.manageEnvironments, listOf("Manage environments", "connections", "server", "remote"), GoatRouteName.SettingsEnvironments)
    settingsPage("scheduledTasks", labels.scheduledTasks, listOf("Scheduled tasks", "schedule", "automations", "recurring"), GoatRouteName.SettingsScheduledTasks)
    settingsPage("usage", labels.usage, listOf("Usage", "limits", "accounts", "quota"), GoatRouteName.SettingsUsage)
    settingsPage("archive", labels.archivedThreads, listOf("Archived threads", "restore", "history"), GoatRouteName.SettingsArchive)

    val active = sources.activeThread
    // RN memoryPaletteItem (commandPaletteItems.ts:107-123) opening SettingsMemory for the open thread (CommandPalette.tsx:408-437).
    val memoryParams = active?.let { GoatRouteParams(mapOf("environmentId" to it.environmentId, "threadId" to it.threadId)) } ?: GoatRouteParams.None
    val memoryRoute = GoatRoute.settingsPageRoute(GoatRouteName.SettingsMemory, memoryParams)
    if (memoryAvailable && memoryRoute != null && navigator.canOpen(GoatRouteName.Settings) && navigator.canDraw(memoryRoute)) {
        actions += memoryPaletteItem(labels.openMemory) { navigator.openSettings(memoryRoute) }
    }

    val projectsByKey = sources.projects.associateBy { projectKey(it.environmentId, it.id) }
    val activeSummary = active?.let { ref -> sources.threads.firstOrNull { it.id == ref.threadId && it.environmentId == ref.environmentId } }
    val activeProject = activeSummary?.let { thread ->
        sources.projects.firstOrNull { it.environmentId == thread.environmentId && it.title == thread.projectName }
    }
    val activeDraft = activeProject?.let(::draftRoute)
    if (activeProject != null && activeDraft != null && navigator.canDraw(activeDraft)) {
        val title = labels.newThreadInProject(activeProject.title)
        actions.add(
            0,
            CommandPaletteItem(
                key = "newThread",
                kind = CommandPaletteItemKind.ACTION,
                title = title,
                searchTerms = listOf("New thread in " + activeProject.title, "new task", "chat", "create"),
                run = { navigator.selectDetail(activeDraft) },
            ),
        )
    }
    if (active != null) {
        action("copy-thread-id", labels.copyThreadId, listOf("Copy thread ID", "thread", "id", "clipboard")) { copyText(active.threadId) }
        if (navigator.canOpen(GoatRouteName.ThreadFiles)) {
            action("files", labels.goToFile, listOf("Go to file", "open", "files", "browse", "search")) {
                navigator.navigate(GoatRoute.ThreadFiles(GoatFilesScope(environmentId = active.environmentId, threadId = active.threadId)))
            }
        }
        if (navigator.canOpen(GoatRouteName.ThreadTerminal)) {
            action("terminal", labels.openTerminal, listOf("Open terminal", "shell", "console")) { navigator.navigate(GoatRoute.ThreadTerminal(active)) }
        }
        if (navigator.canOpen(GoatRouteName.ThreadReview)) {
            action("review", labels.reviewChanges, listOf("Review changes", "diff", "git", "pull request")) { navigator.navigate(GoatRoute.ThreadReview(active)) }
        }
        if (onCopyThreadReference != null) {
            action("copyThreadReference", labels.copyReference, listOf("Copy PR link or thread", "reference", "clipboard")) { onCopyThreadReference(active) }
        }
    }

    val open = sources.projects.filter { !it.archived }
    val projectItems = (open.filter { it.pinned } + open.filter { !it.pinned }).mapNotNull { project ->
        val route = draftRoute(project)
        if (!navigator.canDraw(route)) return@mapNotNull null
        CommandPaletteItem(
            key = "project:" + projectKey(project.environmentId, project.id),
            kind = CommandPaletteItemKind.PROJECT,
            title = project.title,
            detail = labels.newThread + " · " + (sources.environmentLabels[project.environmentId] ?: project.environmentId),
            searchTerms = listOf(project.workspaceRoot, "new thread", "project"),
            projectKey = projectKey(project.environmentId, project.id),
            run = { navigator.selectDetail(route) },
        )
    }

    val multipleEnvironments = sources.environmentLabels.size > 1
    val threadItems = sources.threads.filter { !it.isArchived && it.environmentId.isNotEmpty() }.mapNotNull { thread ->
        val route = GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(thread.environmentId, thread.id)))
        if (!navigator.canDraw(route)) return@mapNotNull null
        val project = projectsByKey.values.firstOrNull { it.environmentId == thread.environmentId && it.title == thread.projectName }
        val environment = sources.environmentLabels[thread.environmentId] ?: thread.environmentName.ifBlank { thread.environmentId }
        CommandPaletteItem(
            key = threadSearchMatchKey(thread.environmentId, thread.id),
            kind = CommandPaletteItemKind.THREAD,
            title = thread.title.ifBlank { labels.untitledThread },
            detail = listOfNotNull(project?.title ?: thread.projectName.ifBlank { null }, environment).joinToString(" · "),
            searchTerms = emptyList(),
            threadSearch = threadSearchSubject(thread, environmentLabel = if (multipleEnvironments) environment else null),
            secondary = active != null && thread.environmentId == active.environmentId && thread.id == active.threadId,
            projectKey = project?.let { projectKey(it.environmentId, it.id) },
            run = { navigator.selectDetail(route) },
        )
    }.sortedByDescending { item -> item.threadSearch?.let(::threadRecentUse) ?: 0L }
    return actions + projectItems + threadItems
}

/** RN scopedProjectKey. */
fun projectKey(environmentId: String, projectId: String): String = environmentId + ":" + projectId

/** RN's project row draft (CommandPalette.tsx:534-545): environment, project and the project title. */
private fun draftRoute(project: PaletteProject): GoatRoute.Thread = GoatRoute.Thread(
    GoatThreadTarget.Draft(
        GoatThreadDraft(
            environmentId = project.environmentId,
            projectId = project.id,
            defaultMachine = false,
            extras = mapOf("title" to project.title),
        ),
    ),
)
