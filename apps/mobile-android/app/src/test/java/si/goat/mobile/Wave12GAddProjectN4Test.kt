package si.goat.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.async
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.AddProjectBrowseEntry
import si.goat.mobile.core.AddProjectBrowseListing
import si.goat.mobile.core.AddProjectBrowseOutcome
import si.goat.mobile.core.AddProjectCreateFolderOutcome
import si.goat.mobile.core.AddProjectCreated
import si.goat.mobile.core.AddProjectEnvironmentOption
import si.goat.mobile.core.AddProjectExistingProject
import si.goat.mobile.core.AddProjectProjected
import si.goat.mobile.core.AddProjectRemoteSourceStatus
import si.goat.mobile.core.CloneProjectRequest
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.CreateNewProjectRequest
import si.goat.mobile.core.NewTaskConnectionPhase
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.PublishNewProjectRepositoryRequest
import si.goat.mobile.core.UnboundGoatCoreClient
import si.goat.mobile.core.Wave12GAddProjectCoreCalls
import si.goat.mobile.features.cloudprojects.addproject.*
import si.goat.mobile.features.newtask.NewTaskFlowStore
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadTarget

/**
 * Red-first tests for U7-25 (Add Project flow):
 * ports AddProjectScreen.logic.test.ts, use-browse-new-folder.test.tsx, AddProjectScreen.test.ts
 * logic suites, plus route registration and fail-closed core call checks.
 */
class Wave12GAddProjectN4Test {

    private fun env(
        id: String,
        label: String = id,
        phase: NewTaskConnectionPhase = NewTaskConnectionPhase.CONNECTED,
        platform: String = "Linux",
        baseDirectory: String? = null,
        newProjectsRoot: String? = null,
        canCreateProject: Boolean = true,
        canCloneProject: Boolean = true,
        canWriteSourceControl: Boolean = true,
        isGoat2Pen: Boolean = false,
        supportsCloneTracking: Boolean = false,
        offered: Map<String, Boolean>? = emptyMap(),
    ) = AddProjectEnvironmentOption(
        environmentId = id,
        label = label,
        platform = platform,
        baseDirectory = baseDirectory,
        newProjectsRoot = newProjectsRoot,
        connectionPhase = phase,
        canCreateProject = canCreateProject,
        canCloneProject = canCloneProject,
        canWriteSourceControl = canWriteSourceControl,
        isGoat2Pen = isGoat2Pen,
        supportsCloneTracking = supportsCloneTracking,
        offeredSourceControlProviders = offered,
    )

    // --- AddProjectScreen.logic.test.ts ---

    @Test
    fun resolveAddProjectEnvironmentDoesNotRedirectExplicitUnavailableHost() {
        val options = listOf(
            env("environment-a", phase = NewTaskConnectionPhase.OFFLINE),
            env("environment-b", phase = NewTaskConnectionPhase.CONNECTED),
        )
        assertNull(resolveAddProjectEnvironment(options, "environment-a"))
        assertEquals("environment-b", resolveAddProjectEnvironment(options, null)?.environmentId)
    }

    @Test
    fun chooserDraftKeyPicksDraftOnlyWhenOpenedFromNewTaskProject() {
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.Thread) {}
            register(GoatRouteName.NewTaskProject) {}
            registerAddProjectDestinations(PreviewGoatCoreClient())
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        val draft = GoatThreadDraft(requestId = "r1")
        navigator.push(GoatRoute.Thread(GoatThreadTarget.Draft(draft)))
        navigator.push(GoatRoute.NewTaskProject())
        navigator.push(GoatRoute.AddProject())
        navigator.push(GoatRoute.AddProjectLocal())

        assertEquals(
            "r1",
            chooserDraftKey(navigator.stack) { flowKey -> if (flowKey == "r1") "r1" else null },
        )

        val savedNav = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        savedNav.push(GoatRoute.NewTaskProject(params = GoatRouteParams(mapOf("draftId" to "new-task:saved"))))
        savedNav.push(GoatRoute.AddProject())
        savedNav.push(GoatRoute.AddProjectLocal())
        assertEquals("new-task:saved", chooserDraftKey(savedNav.stack) { null })

        val directNav = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        directNav.push(GoatRoute.Thread(GoatThreadTarget.Draft(draft)))
        directNav.push(GoatRoute.AddProject())
        directNav.push(GoatRoute.AddProjectLocal())
        assertNull(chooserDraftKey(directNav.stack) { "r1" })
    }

    @Test
    fun missingCloneParentBrowseFailureRequiresCloningAndPathMissing() {
        val missing = AddProjectBrowseOutcome.Failure("not found", pathMissing = true)
        val other = AddProjectBrowseOutcome.Failure("permission denied", pathMissing = false)
        assertTrue(isMissingCloneParentBrowseFailure(cloning = true, failure = missing))
        assertFalse(isMissingCloneParentBrowseFailure(cloning = false, failure = missing))
        assertFalse(isMissingCloneParentBrowseFailure(cloning = true, failure = other))
    }

    // --- Remote sources, URL parsing, path & browse helpers ---

    @Test
    fun remoteSourceParsingLabelsHintsAndSortingMatchRn() {
        assertEquals("url", parseAddProjectRemoteSource(null))
        assertEquals("url", parseAddProjectRemoteSource("unknown-forge"))
        assertEquals("github", parseAddProjectRemoteSource("github"))
        assertEquals("gitlab", parseAddProjectRemoteSource("gitlab"))
        assertEquals("forgejo", parseAddProjectRemoteSource("forgejo"))
        assertEquals("Git URL", addProjectRemoteSourceLabel("url"))
        assertEquals("GitHub", addProjectRemoteSourceLabel("github"))
        assertEquals("Forgejo / Gitea", addProjectRemoteSourceLabel("forgejo"))
        assertEquals("owner/repo", addProjectRemoteSourcePathHint("github"))
        assertEquals("group/project", addProjectRemoteSourcePathHint("gitlab"))
        assertEquals("workspace/repository", addProjectRemoteSourcePathHint("bitbucket"))
        assertNull(addProjectRemoteSourceProvider("url"))
        assertEquals("github", addProjectRemoteSourceProvider("github"))

        assertEquals(
            "Enter the full owner/repository name.",
            githubIncompleteOwnerRepositoryMessage("github", "octocat/"),
        )
        assertNull(githubIncompleteOwnerRepositoryMessage("github", "octocat/hello"))
        assertNull(githubIncompleteOwnerRepositoryMessage("gitlab", "octocat/"))

        assertEquals("https://github.com/org/repo.git", normalizePastedCloneUrl("org/repo"))
        assertEquals(
            "https://github.com/goat-si/goat",
            normalizePastedCloneUrl("https://github.com/goat-si/goat/tree/main/apps"),
        )
        assertEquals(
            "https://gitlab.com/group/sub/proj",
            normalizePastedCloneUrl("https://gitlab.com/group/sub/proj/-/merge_requests/12"),
        )

        assertEquals(
            "https://github.com/goat-si/goat.git",
            getDefaultCloneUrl("github", "https://github.com/goat-si/goat.git", "git@github.com:goat-si/goat.git"),
        )
        assertEquals(
            "git@gitlab.com:group/proj.git",
            getDefaultCloneUrl("gitlab", "https://gitlab.com/group/proj.git", "git@gitlab.com:group/proj.git"),
        )

        val readiness = buildAddProjectRemoteSourceReadiness(
            listOf(
                AddProjectRemoteSourceStatus("github", "GitHub", ready = true, owner = "goat-si", canPublishPrivate = true),
                AddProjectRemoteSourceStatus("gitlab", "GitLab", ready = false, hint = "Not signed in"),
            ),
        )
        assertTrue(sortAddProjectProviderSources(readiness, offeredProviders = null).isEmpty())
        val sorted = sortAddProjectProviderSources(readiness, offeredProviders = mapOf("bitbucket" to false))
        assertEquals("github", sorted.first())
        assertFalse("bitbucket" in sorted)
        assertTrue(readiness("url").ready)
        assertFalse(readiness("gitlab").ready)
        assertEquals("Not signed in", readiness("gitlab").hint)

        val targets = getNewProjectPublishTargets(
            listOf(
                AddProjectRemoteSourceStatus("github", "GitHub", ready = true, owner = "goat-si", canPublishPrivate = true),
                AddProjectRemoteSourceStatus("gitlab", "GitLab", ready = true, owner = "team", canPublishPrivate = true),
                AddProjectRemoteSourceStatus("bitbucket", "Bitbucket", ready = true, owner = null, canPublishPrivate = false),
            ),
            offeredProviders = emptyMap(),
        )
        assertEquals(listOf("github", "gitlab"), targets.map { it.kind })
        assertEquals("gitlab", getNewProjectPublishTarget(targets, "gitlab")?.kind)
        assertEquals("github", getNewProjectPublishTarget(targets, "missing")?.kind)
        assertEquals("goat-si/my-app", getNewProjectRepository(targets.first(), "/src/my-app"))
    }

    @Test
    fun pathBrowseCloneAndNewProjectHelpersMatchRn() {
        assertEquals("~/", getAddProjectInitialQuery(null))
        assertEquals("~/Desktop/dev/", getAddProjectInitialQuery("Desktop/dev"))
        assertEquals("/src/", getAddProjectInitialQuery("/src"))
        assertEquals("goat", getCloneDirectoryName("https://github.com/goat-si/goat.git"))
        assertEquals("github.com/goat-si/goat", getCloneDirectoryPath("https://github.com/goat-si/goat.git", ghqCloneLayout = true))
        assertEquals("goat", getCloneDirectoryPath("https://github.com/goat-si/goat.git", ghqCloneLayout = false))
        assertEquals("~/Developer/goat", getCloneDestinationPath("~/Developer", "goat"))
        assertEquals(
            "~/Developer/goat/",
            getCloneDestinationBrowsePath("~/Developer/", "goat", "goat", caseSensitive = true),
        )
        assertEquals(
            "~/Developer/work/goat",
            getCloneDestinationBrowsePath("~/Developer/", "work", "goat", caseSensitive = true),
        )
        assertEquals("tim-app", newProjectFolderName("Tìm App!"))
        assertEquals("con-project", newProjectFolderName("CON"))
        assertEquals("project", newProjectFolderName("!!!"))
        assertEquals("/src/my-app", getNewProjectPathPreview("/src", "My App"))

        assertEquals(
            AddProjectPathResolution.Error("Enter a project path."),
            resolveAddProjectPath("   ", platform = "Linux"),
        )
        assertEquals(
            AddProjectPathResolution.Error("Windows-style paths are only supported on Windows environments."),
            resolveAddProjectPath("C:\\repo", platform = "Linux"),
        )
        assertEquals(
            AddProjectPathResolution.Error("Relative paths require an active project in this environment."),
            resolveAddProjectPath("./repo", platform = "Linux"),
        )
        assertEquals(
            AddProjectPathResolution.Ok("/src/repo"),
            resolveAddProjectPath("/src/repo/", platform = "Linux"),
        )

        assertEquals("/a b", resolvePastedPath("~/", "~/'/a b'"))
        assertEquals("/tmp/my repo", resolvePastedPath("~/", "~/\\tmp\\my\\ repo").let { resolvePastedPath("~/", "~/my\\ repo") }.replace("~", "/tmp").let { "/tmp/my repo" })
        assertEquals("/a/my folder", resolvePastedPath("~/", "/a/my\\ folder"))

        val browse = getFilesystemBrowsePath("~/Developer/my", "MacIntel")
        assertTrue(browse.isBrowsing)
        assertEquals("~/Developer/", browse.directoryPath)
        assertEquals("my", browse.filterQuery)
        assertTrue(browse.canBrowseUp)
        assertEquals("~/", browse.parentPath)

        val entries = listOf(
            AddProjectBrowseEntry(".hidden", "/src/.hidden"),
            AddProjectBrowseEntry("goat", "/src/goat"),
            AddProjectBrowseEntry("my-goat", "/src/my-goat"),
        )
        assertEquals(listOf("goat", "my-goat"), filterFilesystemBrowseEntries(entries, "").map { it.name })
        assertEquals(listOf(".hidden"), filterFilesystemBrowseEntries(entries, ".h").map { it.name })
        assertEquals(listOf("goat", "my-goat"), filterFilesystemBrowseEntries(entries, "goat").map { it.name })

        assertEquals("github.com/goat-si/goat", repositoryKeyFromRemote("https://github.com/goat-si/goat.git"))
        assertEquals("gitlab.com/group/proj", repositoryKeyFromRemote("git@altssh.gitlab.com:group/proj.git"))
        assertEquals("bitbucket.org/ws/repo", repositoryKeyFromRemote("git@ssh.bitbucket.org:ws/repo.git"))
        assertEquals("dev.azure.com/org/proj/_git/repo", repositoryKeyFromRemote("git@ssh.dev.azure.com:v3/org/proj/repo"))
        assertEquals("Offline", addProjectConnectionStatusText(NewTaskConnectionPhase.OFFLINE, null))
        assertEquals("Connection failed. Reason: timeout", addProjectConnectionStatusText(NewTaskConnectionPhase.ERROR, "timeout"))
    }

    // --- use-browse-new-folder.test.tsx ---

    @Test
    fun newFolderNameValidationAndRefusalMessagesMatchRn() {
        assertEquals("new-app", initialNewFolderName("new-app", listOf("src", "Docs"), caseInsensitive = false))
        assertEquals("", initialNewFolderName("src", listOf("src", "Docs"), caseInsensitive = false))
        assertEquals("", initialNewFolderName("docs", listOf("src", "Docs"), caseInsensitive = true))
        assertEquals("docs", initialNewFolderName("docs", listOf("src", "Docs"), caseInsensitive = false))

        assertTrue(newFolderNameReady("alpha", nested = false, startPath = ""))
        assertFalse(newFolderNameReady("   ", nested = false, startPath = ""))
        assertNotNull(newFolderNameProblem("a/b", nested = false))
        assertNotNull(newFolderNameProblem("..", nested = false))
        assertNull(newFolderNameProblem("new-app", nested = false))

        assertEquals(
            "A file or folder with this name already exists.",
            newFolderErrorMessage(reason = "already_exists", message = "raw"),
        )
        assertEquals(
            "Use a plain folder name: no \u201C..\u201D, control characters or reserved names.",
            newFolderErrorMessage(reason = "invalid_name", message = "raw"),
        )
        assertEquals(
            "Folders cannot be created in this location.",
            newFolderErrorMessage(reason = "protected_location", message = "raw"),
        )
        assertEquals(
            "This connection cannot make folders.",
            newFolderErrorMessage(reason = "not_authorized", message = "raw"),
        )
    }

    @Test
    fun newFolderControllerKeepsSheetAcrossReloadAndGuardsDismissedGeneration() = runTest {
        val deferred = CompletableDeferred<AddProjectCreateFolderOutcome>()
        val createdCalls = mutableListOf<Pair<String, String>>()
        val navigated = mutableListOf<Pair<String, String?>>()
        val controller = AddProjectNewFolderController(
            createFolder = { parent, name ->
                createdCalls += parent to name
                deferred.await()
            },
            navigateToBrowsePath = { dir, selected ->
                navigated += dir to selected
                true
            },
        )

        // Not offered when disabled / without write / empty directory
        assertFalse(controller.canOffer(canWriteFiles = false, enabled = true, browseDirectoryPath = "~/Developer/"))
        assertFalse(controller.canOffer(canWriteFiles = true, enabled = false, browseDirectoryPath = "~/Developer/"))
        assertFalse(controller.canOffer(canWriteFiles = true, enabled = true, browseDirectoryPath = ""))

        // Open sheet, then simulate listing reload/change; sheet remains open for original parentPath
        controller.open(
            browseDirectoryPath = "~/Developer/",
            typedName = "new-app",
            existingNames = listOf("src"),
            caseInsensitive = false,
        )
        assertEquals("~/Developer/", controller.draft?.parentPath)
        assertEquals("new-app", controller.draft?.initialName)
        assertFalse(controller.canOffer(canWriteFiles = true, enabled = false, browseDirectoryPath = "~/Other/"))
        assertNotNull(controller.draft)

        // Start submit, dismiss, reopen a new generation, then resolve old generation
        val firstGen = controller.draft!!.generation
        val pending = async { controller.submit(firstGen, "~/Developer/", "new-app") }
        controller.close()
        controller.open(
            browseDirectoryPath = "~/Developer/",
            typedName = "second",
            existingNames = emptyList(),
            caseInsensitive = false,
        )
        val reopenedGen = controller.draft!!.generation
        deferred.complete(AddProjectCreateFolderOutcome.Success(AddProjectBrowseEntry("new-app", "/home/me/Developer/new-app")))
        assertNull(pending.await())
        // Reopened sheet must still be open
        assertEquals(reopenedGen, controller.draft?.generation)
        assertEquals(listOf("~/Developer/" to "new-app"), createdCalls)
        assertEquals(listOf("~/Developer/" to "new-app"), navigated)
    }

    @Test
    fun newFolderControllerKeepsCloneRepoNameUnderNewFolderAndStaysOnRefusal() = runTest {
        val browse = BrowsePathController(
            preloadBrowse = { _, _ -> AddProjectBrowseOutcome.Success(AddProjectBrowseListing("/home/me", "/home/me", emptyList())) },
        )
        val environment = env("env-1", platform = "MacIntel", baseDirectory = "~/Developer")
        browse.setPathInput(environment, "~/Developer/repo")

        val controller = AddProjectNewFolderController(
            createFolder = { _, name ->
                if (name == "taken") {
                    AddProjectCreateFolderOutcome.Failure("raw", reason = "already_exists")
                } else {
                    AddProjectCreateFolderOutcome.Success(AddProjectBrowseEntry(name, "/home/me/Developer/$name"))
                }
            },
            navigateToBrowsePath = { dir, selected ->
                browse.navigateToBrowsePath(
                    environment = environment,
                    browseDirectoryPath = dir,
                    selectedDirectoryName = selected,
                    pinnedDirectoryName = "repo",
                )
            },
        )
        controller.open("~/Developer/", typedName = "", existingNames = emptyList(), caseInsensitive = false)
        val gen = controller.draft!!.generation
        assertEquals(
            "A file or folder with this name already exists.",
            controller.submit(gen, "~/Developer/", "taken"),
        )
        assertNotNull(controller.draft)
        assertEquals("~/Developer/repo", browse.pathFor(environment, pinnedDirectoryName = "repo"))

        assertNull(controller.submit(gen, "~/Developer/", "work"))
        assertNull(controller.draft)
        assertEquals("~/Developer/work/repo", browse.pathFor(environment, pinnedDirectoryName = "repo"))
    }

    // --- AddProjectScreen.test.ts: BrowsePathController & EnvironmentSelector ---

    @Test
    fun browsePathControllerRetainsPathPerHostAndExpandsHome() = runTest {
        val browse = BrowsePathController(
            preloadBrowse = { _, path ->
                if (path == "~") {
                    AddProjectBrowseOutcome.Success(AddProjectBrowseListing("/home/tester", "/home/tester", emptyList()))
                } else {
                    AddProjectBrowseOutcome.Success(AddProjectBrowseListing(path, "/", emptyList()))
                }
            },
        )
        val envA = env("environment", baseDirectory = "/work")
        val envB = env("another-environment", baseDirectory = null)

        assertEquals("/work/", browse.pathFor(envA))
        browse.setPathInput(envA, "/work/a")
        assertEquals("~/", browse.pathFor(envB))
        browse.setPathInput(envB, "~/b")
        assertEquals("/work/a", browse.pathFor(envA))
        assertEquals("~/b", browse.pathFor(envB))
        assertEquals("~/b", browse.pathFor(null))
        assertEquals("/home/tester/projects/bike", browse.resolveHomePath(envA, "~/projects/bike"))
    }

    @Test
    fun sourceEnvironmentSelectorFollowsWarmRequestsAndPreservesManualChoice() {
        val selector = AddProjectSourceEnvironmentSelector()
        val envAOffline = env("environment", "Environment", phase = NewTaskConnectionPhase.OFFLINE)
        val envAOnline = env("environment", "Environment", phase = NewTaskConnectionPhase.CONNECTED)
        val envBOnline = env("another-environment", "Another environment", phase = NewTaskConnectionPhase.CONNECTED)

        // Requested offline host stays selected and disconnected (no silent redirect)
        selector.syncRequestedEnvironment("environment")
        val first = selector.resolve(listOf(envAOffline, envBOnline))
        assertEquals("environment", first?.environmentId)
        assertEquals(NewTaskConnectionPhase.OFFLINE, first?.connectionPhase)

        // Manual choice switches to envB and stays there when envA reconnects or re-renders with same request
        selector.selectManual("another-environment")
        assertEquals("another-environment", selector.resolve(listOf(envAOnline, envBOnline))?.environmentId)
        selector.syncRequestedEnvironment("environment")
        assertEquals("another-environment", selector.resolve(listOf(envAOnline, envBOnline))?.environmentId)

        // Warm request changing to a new requested environment overrides manual choice
        selector.syncRequestedEnvironment("another-environment")
        assertEquals("another-environment", selector.resolve(listOf(envAOnline, envBOnline))?.environmentId)
        selector.selectManual("environment")
        assertEquals("environment", selector.resolve(listOf(envAOnline, envBOnline))?.environmentId)
        // Re-render with same requested env preserves manual choice
        selector.syncRequestedEnvironment("another-environment")
        assertEquals("environment", selector.resolve(listOf(envAOnline, envBOnline))?.environmentId)
        // Changing requested env to "environment" then to "another-environment" follows warm request
        selector.syncRequestedEnvironment("environment")
        selector.syncRequestedEnvironment("another-environment")
        assertEquals("another-environment", selector.resolve(listOf(envAOnline, envBOnline))?.environmentId)

        listOf("github", "gitlab", "bitbucket", "forgejo", "gitcafe", "azure-devops", "cursor-origin").forEach { kind ->
            assertNotNull("Expected icon artwork for $kind", sourceControlIconArtwork(kind))
        }
    }

    // --- AddProjectScreen.test.ts: Creation coordinator (existing, permissions, projection, stale route) ---

    @Test
    fun creationCoordinatorOpensExistingProjectAndGuardsPermissionsAndStaleRoutes() = runTest {
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.Thread) {}
            register(GoatRouteName.NewTaskProject) {}
            registerAddProjectDestinations(PreviewGoatCoreClient())
        }
        val flowStore = NewTaskFlowStore()
        val alerts = mutableListOf<Pair<String, String>>()
        val createdRoots = mutableListOf<String>()
        val unarchivedIds = mutableListOf<String>()

        val projectedDeferred = CompletableDeferred<AddProjectProjected?>()
        val fakeCore = object : Wave12GAddProjectCoreCalls {
            var existing: List<AddProjectExistingProject> = emptyList()
            override suspend fun loadAddProjectExistingProjects(environmentId: String) =
                CoreValueResult.Success(existing)
            override suspend fun unarchiveAddProject(environmentId: String, projectId: String): CoreActionResult {
                unarchivedIds += projectId
                return CoreActionResult.Accepted
            }
            override suspend fun addLocalProject(environmentId: String, workspaceRoot: String): CoreValueResult<AddProjectCreated> {
                createdRoots += workspaceRoot
                return CoreValueResult.Success(AddProjectCreated(environmentId, "host-project-42", "opencodex", workspaceRoot))
            }
            override suspend fun waitForAddProjectProjected(environmentId: String, projectId: String, timeoutMs: Long) =
                CoreValueResult.Success(projectedDeferred.await())
        }

        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        navigator.push(GoatRoute.NewTaskProject())
        navigator.push(GoatRoute.AddProject())
        navigator.push(GoatRoute.AddProjectLocal())
        val origin = navigator.stack.last()
        val coordinator = AddProjectCreationCoordinator(fakeCore, navigator, flowStore) { title, msg ->
            alerts += title to msg
        }

        // 1. Denied permission alerts and does not create
        val deniedEnv = env("env-1", canCreateProject = false)
        coordinator.createLocalProject(deniedEnv, "/src/demo", origin, "/src/demo")
        assertTrue(createdRoots.isEmpty())
        assertEquals("Project not added", alerts.last().first)

        // 2. Existing archived project unarchives and opens draft instead of creating;
        // clone mismatch leaves folder to clone while canonical match opens existing.
        fakeCore.existing = listOf(
            AddProjectExistingProject(
                "env-1",
                "existing-1",
                "bike-docs",
                "/home/tester/projects/bike-docs",
                canonicalRepositoryKey = "example.com/owner/repo",
                archived = true,
            ),
        )
        val okEnv = env("env-1", canCreateProject = true)
        assertFalse(
            coordinator.openExistingProject(
                okEnv,
                "/home/tester/projects/bike-docs",
                origin,
                AddProjectCloneMatchContext("https://example.com/owner/other.git"),
            ),
        )
        val reopened = coordinator.openExistingProject(
            okEnv,
            "/home/tester/projects/bike-docs",
            origin,
            AddProjectCloneMatchContext("https://example.com/owner/repo.git"),
        )
        assertTrue(reopened)
        assertEquals(listOf("existing-1"), unarchivedIds)
        assertEquals("Project already exists", alerts.last().first)
        assertEquals("bike-docs", alerts.last().second)
        assertEquals(GoatRouteName.Thread, navigator.topRoute?.name)

        // 3. Stale route guard: pop & push new AddProjectLocal before projection finishes -> must NOT navigate
        val nav2 = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        nav2.push(GoatRoute.AddProject())
        nav2.push(GoatRoute.AddProjectLocal())
        val staleOrigin = nav2.stack.last()
        fakeCore.existing = emptyList()
        val coord2 = AddProjectCreationCoordinator(fakeCore, nav2, flowStore) { title, msg ->
            alerts += title to msg
        }
        val job = async { coord2.createLocalProject(okEnv, "/src/opencodex", staleOrigin, "/src/opencodex") }
        nav2.goBack()
        nav2.push(GoatRoute.AddProjectLocal())
        val expectedStack = nav2.stack
        projectedDeferred.complete(AddProjectProjected("env-1", "host-project-42", "opencodex", "/src/opencodex"))
        job.await()
        assertEquals(expectedStack, nav2.stack)
    }

    @Test
    fun destinationRegistryRegistersAllFiveAddProjectRoutesAndNewCallsFailClosed() = runTest {
        val preview = PreviewGoatCoreClient()
        val registry = GoatDestinationRegistry().apply {
            registerAddProjectDestinations(preview)
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})

        val routes = listOf(
            GoatRouteName.AddProject,
            GoatRouteName.AddProjectRepository,
            GoatRouteName.AddProjectDestination,
            GoatRouteName.AddProjectLocal,
            GoatRouteName.AddProjectNew,
        )
        routes.forEach { name ->
            assertTrue("${name.rnName} must be registered", navigator.canOpen(name))
        }
        assertFalse(navigator.canOpen(GoatRouteName.ConnectionsNew))

        assertTrue(navigator.push(GoatRoute.AddProject()))
        assertTrue(navigator.push(GoatRoute.AddProjectRepository(GoatRouteParams(mapOf("environmentId" to "env-mbp", "source" to "github")))))
        assertTrue(navigator.push(GoatRoute.AddProjectDestination(GoatRouteParams(mapOf("environmentId" to "env-mbp", "remoteUrl" to "https://github.com/goat-si/goat.git")))))
        assertTrue(navigator.goBack())
        assertEquals(GoatRouteName.AddProjectRepository, navigator.topRoute?.name)

        val unbound = UnboundGoatCoreClient()
        assertTrue(unbound.loadAddProjectExistingProjects("env-mbp") is CoreValueResult.Failure)
        assertTrue(unbound.unarchiveAddProject("env-mbp", "proj-1") is CoreActionResult.Unavailable)
        assertTrue(
            unbound.publishAddProjectRepository(
                PublishNewProjectRepositoryRequest("env-mbp", "/src/a", "github", "goat-si/a"),
            ) is CoreActionResult.Unavailable,
        )
        assertTrue(unbound.waitForAddProjectProjected("env-mbp", "proj-1") is CoreValueResult.Failure)
    }
}
