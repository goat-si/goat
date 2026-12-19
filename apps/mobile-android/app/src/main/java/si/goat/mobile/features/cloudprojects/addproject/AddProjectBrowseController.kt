package si.goat.mobile.features.cloudprojects.addproject

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CreateNewFolder
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.SubdirectoryArrowLeft
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import si.goat.mobile.core.AddProjectBrowseListing
import si.goat.mobile.core.AddProjectBrowseOutcome
import si.goat.mobile.core.AddProjectCreateFolderOutcome
import si.goat.mobile.core.AddProjectEnvironmentOption
import si.goat.mobile.core.Wave12GAddProjectCoreCalls
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Pure controller porting `useBrowsePathInput` (apps/mobile/src/features/projects/use-browse-path-input.ts:20-134).
 * Keeps typed/browsed path per host (`byHost`), remembers the last path when no host is selected,
 * preloads directories behind a generation coordinator so superseded navigations never overwrite
 * newer input, and expands `~` via host browse.
 */
class BrowsePathController(
    private val preloadBrowse: suspend (environmentId: String, partialPath: String) -> AddProjectBrowseOutcome,
) {
    private val byHost = LinkedHashMap<String, String>()
    private var lastPath: String? = null
    private var generation: Int = 0

    var navigatingEnvironmentId: String? = null
        private set

    fun seedPathFor(
        environment: AddProjectEnvironmentOption?,
        cloneDirectoryPath: String = "",
    ): String = getCloneDestinationPath(
        getAddProjectInitialQuery(environment?.baseDirectory),
        cloneDirectoryPath,
    )

    fun pathFor(
        environment: AddProjectEnvironmentOption?,
        pinnedDirectoryName: String = "",
        cloneDirectoryPath: String = pinnedDirectoryName,
    ): String {
        val seed = seedPathFor(environment, cloneDirectoryPath)
        if (lastPath == null) lastPath = seed
        val id = environment?.environmentId ?: return lastPath ?: seed
        return byHost[id] ?: seed
    }

    fun isBrowseNavigating(environmentId: String?): Boolean =
        navigatingEnvironmentId != null && navigatingEnvironmentId == environmentId

    fun invalidate() {
        generation += 1
        navigatingEnvironmentId = null
    }

    fun setPathInput(environment: AddProjectEnvironmentOption?, path: String) {
        invalidate()
        commit(environment?.environmentId, path)
    }

    private fun commit(environmentId: String?, path: String) {
        if (environmentId != null) {
            byHost[environmentId] = path
        }
        lastPath = path
    }

    suspend fun navigateToBrowsePath(
        environment: AddProjectEnvironmentOption?,
        browseDirectoryPath: String,
        selectedDirectoryName: String? = null,
        pinnedDirectoryName: String = "",
    ): Boolean {
        val selectedDirectoryPath = if (!selectedDirectoryName.isNullOrEmpty()) {
            appendBrowsePathSegment(browseDirectoryPath, selectedDirectoryName)
        } else {
            browseDirectoryPath
        }
        val caseSensitive = !isWindowsPlatform(environment?.platform.orEmpty())
        val nextPathInput = if (pinnedDirectoryName.isNotEmpty() && !selectedDirectoryName.isNullOrEmpty()) {
            getCloneDestinationBrowsePath(
                browseDirectoryPath = browseDirectoryPath,
                selectedDirectoryName = selectedDirectoryName,
                cloneDirectoryName = pinnedDirectoryName,
                caseSensitive = caseSensitive,
            )
        } else {
            getCloneDestinationPath(selectedDirectoryPath, pinnedDirectoryName)
        }

        val currentGeneration = ++generation
        val envId = environment?.environmentId
        navigatingEnvironmentId = envId
        if (environment != null && environment.canReadFiles && canPreloadBrowsePath(environment.connectionPhase)) {
            preloadBrowse(environment.environmentId, selectedDirectoryPath)
        }
        if (currentGeneration != generation) {
            return false
        }
        commit(envId, nextPathInput)
        navigatingEnvironmentId = null
        return true
    }

    /** RN: apps/mobile/src/features/projects/use-browse-path-input.ts:115-131. */
    suspend fun resolveHomePath(environment: AddProjectEnvironmentOption?, path: String): String {
        if (
            !Regex("""^~(?:[/\\]|$)""").containsMatchIn(path) ||
            environment == null ||
            !environment.canReadFiles ||
            !canPreloadBrowsePath(environment.connectionPhase)
        ) {
            return path
        }
        return when (val home = preloadBrowse(environment.environmentId, "~")) {
            is AddProjectBrowseOutcome.Success -> {
                val base = (home.listing.parentPath ?: home.listing.directoryPath).trimEnd('/', '\\')
                if (base.isEmpty()) path else "$base${path.drop(1)}"
            }
            is AddProjectBrowseOutcome.Failure -> path
        }
    }
}

/**
 * Pure controller porting `useBrowseNewFolder` (apps/mobile/src/features/projects/use-browse-new-folder.tsx:19-79).
 */
data class AddProjectNewFolderDraft(
    val initialName: String,
    val parentPath: String,
    val generation: Int,
)

class AddProjectNewFolderController(
    private val createFolder: suspend (parentPath: String, name: String) -> AddProjectCreateFolderOutcome,
    private val navigateToBrowsePath: suspend (browseDirectoryPath: String, selectedDirectoryName: String) -> Boolean,
) {
    private var openings: Int = 0
    var draft: AddProjectNewFolderDraft? = null
        private set

    fun canOffer(
        canWriteFiles: Boolean,
        enabled: Boolean,
        browseDirectoryPath: String,
    ): Boolean = canWriteFiles && enabled && browseDirectoryPath.isNotEmpty()

    fun open(
        browseDirectoryPath: String,
        typedName: String,
        existingNames: List<String>,
        caseInsensitive: Boolean,
    ): AddProjectNewFolderDraft {
        openings += 1
        val created = AddProjectNewFolderDraft(
            initialName = initialNewFolderName(typedName, existingNames, caseInsensitive),
            parentPath = browseDirectoryPath,
            generation = openings,
        )
        draft = created
        return created
    }

    fun close() {
        draft = null
    }

    suspend fun submit(generation: Int, parentPath: String, rawName: String): String? {
        val folder = rawName.trim()
        if (folder.isEmpty()) {
            if (draft?.generation == generation) draft = null
            return null
        }
        val problem = newFolderNameProblem(folder, nested = false)
        if (problem != null) return problem
        return when (val outcome = createFolder(parentPath, folder)) {
            is AddProjectCreateFolderOutcome.Failure -> newFolderErrorMessage(outcome.reason, outcome.message)
            is AddProjectCreateFolderOutcome.Success -> {
                if (draft?.generation == generation) draft = null
                navigateToBrowsePath(parentPath, outcome.entry.name)
                null
            }
        }
    }
}

/**
 * RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:546-684.
 */
@Composable
internal fun FolderBrowserSection(
    coreClient: Wave12GAddProjectCoreCalls,
    environment: AddProjectEnvironmentOption,
    pathInput: String,
    pinnedDirectoryName: String = "",
    cloning: Boolean = false,
    onNavigateToBrowsePath: suspend (browseDirectoryPath: String, selectedDirectoryName: String?) -> Boolean,
) {
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    val browsePath = getFilesystemBrowsePath(pathInput, environment.platform)
    val canReadFiles = environment.canReadFiles && canCreateProjectInEnvironment(environment.connectionPhase)
    var listing by remember(environment.environmentId) { mutableStateOf<AddProjectBrowseListing?>(null) }
    var browseFailure by remember(environment.environmentId) { mutableStateOf<AddProjectBrowseOutcome.Failure?>(null) }
    var isLoading by remember(environment.environmentId) { mutableStateOf(false) }
    var refreshTick by remember { mutableIntStateOf(0) }

    LaunchedEffect(environment.environmentId, browsePath.directoryPath, canReadFiles, refreshTick) {
        if (!canReadFiles || browsePath.directoryPath.isEmpty()) {
            listing = null
            browseFailure = null
            isLoading = false
            return@LaunchedEffect
        }
        isLoading = true
        browseFailure = null
        when (val outcome = coreClient.browseAddProjectFolderWithOutcome(environment.environmentId, browsePath.directoryPath)) {
            is AddProjectBrowseOutcome.Success -> {
                listing = outcome.listing
                browseFailure = null
            }
            is AddProjectBrowseOutcome.Failure -> {
                browseFailure = outcome
            }
        }
        isLoading = false
    }

    val pinnedMatches = if (isWindowsPlatform(environment.platform)) {
        browsePath.filterQuery.equals(pinnedDirectoryName, ignoreCase = true)
    } else {
        browsePath.filterQuery == pinnedDirectoryName
    }
    val browseFilterQuery = if (pinnedMatches) "" else browsePath.filterQuery
    val rawEntries = listing?.entries.orEmpty()
    val visibleEntries = filterFilesystemBrowseEntries(rawEntries, browseFilterQuery)

    var newFolderDraft by remember(environment.environmentId) { mutableStateOf<AddProjectNewFolderDraft?>(null) }
    val newFolderController = remember(environment.environmentId, coreClient) {
        AddProjectNewFolderController(
            createFolder = { parentPath, name ->
                coreClient.createAddProjectFolderWithOutcome(environment.environmentId, parentPath, name)
            },
            navigateToBrowsePath = { dir, selected ->
                val ok = onNavigateToBrowsePath(dir, selected)
                refreshTick += 1
                ok
            },
        )
    }
    val canOfferNewFolder = newFolderController.canOffer(
        canWriteFiles = environment.canWriteFiles,
        enabled = canReadFiles && browsePath.isBrowsing && listing != null,
        browseDirectoryPath = browsePath.directoryPath,
    )

    AddProjectSectionTitle("Browse folders")
    if (!canReadFiles) {
        val message = if (!canCreateProjectInEnvironment(environment.connectionPhase)) {
            environment.connectionError ?: "This environment is not connected."
        } else {
            "This connection cannot browse host folders."
        }
        AddProjectErrorBanner(message = message)
    }
    val failure = browseFailure
    if (failure != null) {
        if (isMissingCloneParentBrowseFailure(cloning = cloning, failure = failure)) {
            Text(
                text = "This folder does not exist yet. Cloning creates it.",
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
        } else {
            AddProjectErrorBanner(message = failure.message)
        }
    }
    AddProjectListSection {
        if (isLoading && listing == null) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(vertical = 20.dp),
                contentAlignment = Alignment.Center,
            ) {
                CircularProgressIndicator(
                    color = colors.foregroundMuted,
                    strokeWidth = 2.dp,
                    modifier = Modifier.size(22.dp),
                )
            }
        }
        if (browsePath.canBrowseUp) {
            AddProjectListRow(
                title = "..",
                icon = {
                    Icon(
                        imageVector = Icons.Rounded.SubdirectoryArrowLeft,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(24.dp),
                    )
                },
                isFirst = true,
                showChevron = false,
                onClick = {
                    val parent = browsePath.parentPath
                    if (parent != null) {
                        scope.launch { onNavigateToBrowsePath(parent, null) }
                    }
                },
            )
        }
        if (canOfferNewFolder) {
            AddProjectListRow(
                title = "New folder",
                icon = {
                    Icon(
                        imageVector = Icons.Rounded.CreateNewFolder,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(24.dp),
                    )
                },
                isFirst = !browsePath.canBrowseUp,
                showChevron = false,
                onClick = {
                    newFolderDraft = newFolderController.open(
                        browseDirectoryPath = browsePath.directoryPath,
                        typedName = browseFilterQuery,
                        existingNames = rawEntries.map { it.name },
                        caseInsensitive = isWindowsPlatform(environment.platform),
                    )
                },
            )
        }
        visibleEntries.forEachIndexed { index, entry ->
            AddProjectListRow(
                title = entry.name,
                icon = {
                    Icon(
                        imageVector = Icons.Rounded.Folder,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(24.dp),
                    )
                },
                isFirst = index == 0 && !browsePath.canBrowseUp && !canOfferNewFolder,
                showChevron = false,
                onClick = {
                    scope.launch { onNavigateToBrowsePath(browsePath.directoryPath, entry.name) }
                },
            )
        }
    }

    val activeDraft = newFolderDraft
    if (activeDraft != null) {
        AddProjectNewFolderSheet(
            draft = activeDraft,
            onSubmit = { folderName ->
                val error = newFolderController.submit(activeDraft.generation, activeDraft.parentPath, folderName)
                newFolderDraft = newFolderController.draft
                error
            },
            onDismiss = {
                newFolderController.close()
                newFolderDraft = null
            },
        )
    }
}

/**
 * RN: apps/mobile/src/components/NewFolderSheet.tsx:18-112.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun AddProjectNewFolderSheet(
    draft: AddProjectNewFolderDraft,
    onSubmit: suspend (String) -> String?,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var name by remember(draft.generation) { mutableStateOf(draft.initialName) }
    var error by remember(draft.generation) { mutableStateOf<String?>(null) }
    var busy by remember(draft.generation) { mutableStateOf(false) }
    val ready = newFolderNameReady(name, nested = false, startPath = draft.initialName)

    fun submitNow() {
        if (busy) return
        val folder = name.trim()
        if (folder.isEmpty()) {
            onDismiss()
            return
        }
        val problem = newFolderNameProblem(folder, nested = false)
        if (problem != null) {
            error = problem
            return
        }
        busy = true
        error = null
        scope.launch {
            val failure = runCatching { onSubmit(folder) }
                .getOrElse { "The folder could not be created." }
            if (failure != null) {
                busy = false
                error = failure
            }
        }
    }

    ModalBottomSheet(
        onDismissRequest = { if (!busy) onDismiss() },
        sheetState = sheetState,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
        containerColor = colors.card,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding()
                .navigationBarsPadding()
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                text = "New folder",
                style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.Bold),
                color = colors.foreground,
            )
            Text(
                text = "New folder in ${draft.parentPath}",
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            AddProjectPathInput(
                value = name,
                onValueChange = {
                    name = it
                    error = null
                },
                onSubmit = ::submitNow,
                placeholder = "Folder name",
                enabled = !busy,
                normalizePaste = false,
            )
            val err = error
            if (err != null) {
                Text(
                    text = err,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.danger,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
            AddProjectPrimaryButton(
                label = "Create",
                disabled = !ready,
                loading = busy,
                onClick = ::submitNow,
            )
        }
    }
}
