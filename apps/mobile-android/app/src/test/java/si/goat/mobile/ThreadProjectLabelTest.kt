package si.goat.mobile

import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardMetadata
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardsStore
import si.goat.mobile.features.threads.LiveThreadCardParser
import si.goat.mobile.features.threads.LiveThreadModels
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadProjectLabel
import si.goat.mobile.features.threads.list.extractFolderName
import si.goat.mobile.features.threads.newtask.buildProjectPickerRows
import si.goat.mobile.features.threads.newtask.managedWorktreeSourceFolder
import si.goat.mobile.features.threads.newtask.pickableProjectScopes
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import java.util.concurrent.ConcurrentHashMap

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ThreadProjectLabelTest {
    private val uuid = "0b9a3f1e-7c2d-4e8a-9f10-2b3c4d5e6f70"

    @Test
    fun folderLabelStripsManagedBareRepoCacheSuffixWithoutFalsePositives() {
        assertEquals("goat", ThreadProjectLabel.folderLabel("/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git"))
        assertEquals("goat", ThreadProjectLabel.folderLabel("/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git", "goat--daba010135ed.git"))
        assertEquals("goat", ThreadProjectLabel.folderLabel("/home/ubuntu/.goat2/worktrees/goat--daba010135ed.git/lane-135dd0628862eb6b"))
        assertEquals("goat", ThreadProjectLabel.folderLabel("/home/ubuntu/.goat2/worktrees/goat--daba010135ed/fix-bare-repo-bootstrap-135dd0628862eb6b"))
        assertEquals("my--repo", ThreadProjectLabel.folderLabel("/home/ubuntu/.goat2/worktrees/my--repo--0123456789ab.git/lane-135dd0628862eb6b"))
        assertEquals("goat", ThreadProjectLabel.folderLabel(null, "goat--daba010135ed.git"))
        assertEquals("Custom GOAT", ThreadProjectLabel.folderLabel("/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git", "Custom GOAT"))
        assertNull(ThreadProjectLabel.folderLabel("/Users/j/$uuid"))
        assertNull(ThreadProjectLabel.folderLabel("C:"))

        // Non-matching normal folder names must never be altered.
        assertEquals("my--project", ThreadProjectLabel.folderLabel("/Users/j/dev/my--project"))
        assertEquals("foo--1234567890a.git", ThreadProjectLabel.folderLabel("/Users/j/dev/foo--1234567890a.git"))
        assertEquals("foo--1234567890abc.git", ThreadProjectLabel.folderLabel("/Users/j/dev/foo--1234567890abc.git"))
        assertEquals("foo-daba010135ed.git", ThreadProjectLabel.folderLabel("/Users/j/dev/foo-daba010135ed.git"))
        assertEquals("--daba010135ed.git", ThreadProjectLabel.folderLabel("/Users/j/dev/--daba010135ed.git"))
        assertEquals("feature", ThreadProjectLabel.folderLabel("/srv/worktrees/goat/feature"))

        assertEquals("goat", extractFolderName("/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git"))
        assertEquals("goat", extractFolderName("/home/ubuntu/.goat2/worktrees/goat--daba010135ed.git/lane-135dd0628862eb6b"))
        assertEquals("goat", managedWorktreeSourceFolder("/home/ubuntu/.goat2/worktrees/goat--daba010135ed.git/lane-135dd0628862eb6b"))
        assertEquals("goat", managedWorktreeSourceFolder("/home/ubuntu/.goat2/worktrees/goat--daba010135ed/lane-135dd0628862eb6b"))
    }

    @Test
    fun liveCardParserAndMetadataRenderCleanRepoLabelForBareBootstrapThread() {
        val cardJson = JSONObject(
            """
            {
              "id": "thr-bare",
              "kind": "user",
              "title": "Bare bootstrap lane",
              "projectId": null,
              "status": "idle",
              "effectiveCwd": "/home/ubuntu/.goat2/worktrees/goat--daba010135ed/fix-bare-repo-bootstrap-135dd0628862eb6b",
              "workspace": {
                "mode": "worktree",
                "root": "/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git",
                "worktreePath": "/home/ubuntu/.goat2/worktrees/goat--daba010135ed/fix-bare-repo-bootstrap-135dd0628862eb6b",
                "branch": "fix/bare-repo"
              },
              "checkout": {
                "mainRoot": "/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git"
              },
              "updatedAt": "2026-12-21T09:00:00Z"
            }
            """.trimIndent(),
        )
        val parsed = LiveThreadCardParser.parseThreadCard(
            environmentId = "env-linux",
            defaultEnvName = "cc-13",
            projectNames = emptyMap(),
            obj = cardJson,
            nowMs = 1_797_844_000_000L,
        )!!
        assertEquals("goat", parsed.first.projectName)

        val meta = LiveGoatCoreClientCardMetadata.parseCardMetadata(
            transportEnvironmentId = "env-linux",
            scopedId = "env-linux::thr-bare",
            cardEnvId = "env-linux",
            projectNames = emptyMap(),
            projectRootsById = emptyMap(),
            obj = cardJson,
            nowMs = 1_797_844_000_000L,
        )
        assertEquals("goat", extractFolderName(meta.projectWorkspaceRoot))
    }

    @Test
    fun pickerGroupsSameRepoCheckoutsAndPrefersNonAuxiliaryMainCheckout() {
        val catalog = NewTaskCatalog(
            attached = true,
            projects = listOf(
                NewTaskProject(
                    id = "p-review",
                    environmentId = "env-mac",
                    title = "goat2_review",
                    workspaceRoot = "/Users/dev/goat2_review",
                    scopeKey = "github.com/goat-si/goat",
                    repositoryKey = "github.com/goat-si/goat",
                ),
                NewTaskProject(
                    id = "p-main",
                    environmentId = "env-mac",
                    title = "goat",
                    workspaceRoot = "/Users/dev/goat",
                    scopeKey = "github.com/goat-si/goat",
                    repositoryKey = "github.com/goat-si/goat",
                ),
                NewTaskProject(
                    id = "p-remote",
                    environmentId = "env-linux",
                    title = "goat",
                    workspaceRoot = "/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git",
                    scopeKey = "github.com/goat-si/goat",
                    repositoryKey = "github.com/goat-si/goat",
                ),
            ),
        )
        val rows = buildProjectPickerRows(
            scopes = pickableProjectScopes(catalog),
            environmentLabels = mapOf("env-mac" to "Mac", "env-linux" to "Linux"),
        )
        assertEquals(1, rows.size)
        assertEquals("goat", rows.first().title)
        assertEquals("p-main", rows.first().representative.id)

        // Multi-machine preferred environment (`startsOn`) drives representative & row title.
        val multiRows = buildProjectPickerRows(
            scopes = pickableProjectScopes(catalog),
            environmentLabels = mapOf("env-mac" to "Mac", "env-linux" to "Linux"),
            startsOn = { "env-linux" },
        )
        assertEquals("p-remote", multiRows.first().representative.id)
        assertEquals("goat", multiRows.first().title)

        // Standalone repo literally named `code-review` keeps rank 0 when folder matches repo slug.
        val reviewRepoCatalog = NewTaskCatalog(
            attached = true,
            projects = listOf(
                NewTaskProject(
                    id = "p-alt",
                    environmentId = "env-mac",
                    title = "code-review-copy",
                    workspaceRoot = "/Users/dev/code-review-copy",
                    scopeKey = "github.com/org/code-review",
                    repositoryKey = "github.com/org/code-review",
                ),
                NewTaskProject(
                    id = "p-cr",
                    environmentId = "env-mac",
                    title = "code-review",
                    workspaceRoot = "/Users/dev/code-review",
                    scopeKey = "github.com/org/code-review",
                    repositoryKey = "github.com/org/code-review",
                ),
            ),
        )
        val crRows = buildProjectPickerRows(
            scopes = pickableProjectScopes(reviewRepoCatalog),
            environmentLabels = mapOf("env-mac" to "Mac"),
        )
        assertEquals("p-cr", crRows.first().representative.id)
    }

    @Test
    fun cardsStoreParsesOriginCanonicalKeyCaseInsensitivelyAndRejectsInvalidIdentities() {
        val threadFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
        val workspaceFlow = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Connected(
                    environmentId = "env-mac",
                    environmentName = "Mac",
                    transportLabel = "Pen Relay",
                ),
                activeEnvironmentName = "Mac",
                accountInitial = "G",
                needsYouCount = 0,
                bots = emptyList(),
                threads = emptyList(),
                inboxItems = emptyList(),
                librarySections = emptyList(),
                hosts = emptyList(),
            ),
        )
        val store = LiveGoatCoreClientCardsStore(
            workspaceFlow = workspaceFlow,
            threadFlows = threadFlows,
            streamingDeltaFlows = ConcurrentHashMap(),
            latestSeqByThread = ConcurrentHashMap(),
            threadModels = LiveThreadModels(
                catalog = LiveGoatCoreClientUsageAndCatalog(clockMs = { 1_797_844_000_000L }),
                threads = threadFlows,
            ),
            onFleetUpdated = {},
            onCardsCaughtUpProvider = { null },
            onCardsCursorUpdatedProvider = { null },
            clockMs = { 1_797_844_000_000L },
            coalesceScope = null,
            cardsPublishDebounceMs = 0L,
            coalesceYieldOnly = true,
        )
        // Upstream checkout on Mac (mixed case canonicalKey) + fork checkout on Linux (origin.canonicalKey matches upstream)
        // + malformed object `{}` and numeric identity (must NOT be stringified into spurious keys).
        store.handleProjectsFrame(
            "env-mac",
            JSONObject().put(
                "projects",
                JSONArray()
                    .put(
                        JSONObject()
                            .put("id", "p-upstream")
                            .put("title", "goat")
                            .put("workspaceRoot", "/Users/dev/goat")
                            .put("repositoryIdentity", JSONObject().put("canonicalKey", "GitHub.com/GOAT-SI/Goat")),
                    )
                    .put(
                        JSONObject()
                            .put("id", "p-empty-obj")
                            .put("title", "plain")
                            .put("workspaceRoot", "/Users/dev/plain")
                            .put("repositoryIdentity", JSONObject()),
                    )
                    .put(
                        JSONObject()
                            .put("id", "p-num")
                            .put("title", "num")
                            .put("workspaceRoot", "/Users/dev/num")
                            .put("repositoryIdentity", 42),
                    ),
            ),
        )
        store.handleProjectsFrame(
            "env-linux",
            JSONObject().put(
                "projects",
                JSONArray().put(
                    JSONObject()
                        .put("id", "p-fork")
                        .put("title", "goat--daba010135ed.git")
                        .put("workspaceRoot", "/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git")
                        .put(
                            "repositoryIdentity",
                            JSONObject()
                                .put("canonicalKey", "github.com/fork-user/goat")
                                .put("origin", JSONObject().put("canonicalKey", "github.com/goat-si/goat")),
                        ),
                ),
            ),
        )

        val projects = store.allNewTaskProjects().associateBy { it.id }
        assertEquals("github.com/goat-si/goat", projects.getValue("p-upstream").repositoryKey)
        assertEquals("github.com/goat-si/goat", projects.getValue("p-upstream").scopeKey)
        assertEquals("github.com/goat-si/goat", projects.getValue("p-fork").repositoryKey)
        assertEquals("github.com/goat-si/goat", projects.getValue("p-fork").scopeKey)
        assertEquals("goat", projects.getValue("p-fork").title)
        assertNull(projects.getValue("p-empty-obj").repositoryKey)
        assertEquals("env-mac:p-empty-obj", projects.getValue("p-empty-obj").scopeKey)
        assertNull(projects.getValue("p-num").repositoryKey)
        assertEquals("env-mac:p-num", projects.getValue("p-num").scopeKey)

        // Fork and upstream collapse into ONE chooser row across Mac and Linux.
        val rows = buildProjectPickerRows(
            scopes = pickableProjectScopes(NewTaskCatalog(attached = true, projects = projects.values.toList())),
            environmentLabels = mapOf("env-mac" to "Mac", "env-linux" to "Linux"),
        )
        val goatRow = rows.single { it.key == "github.com/goat-si/goat" }
        assertEquals("goat", goatRow.title)
        assertEquals(2, goatRow.projects.size)
        assertEquals(listOf("Mac", "Linux"), goatRow.machines)
    }
}
