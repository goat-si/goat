package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.git.GitRefKind
import si.goat.mobile.features.git.GitSourceControlProviderKind
import si.goat.mobile.features.git.GitStackedAction
import si.goat.mobile.features.git.GitStackedActionRequest
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.media.LiveMediaHostCalls
import si.goat.mobile.features.notes.LiveNotesHostCalls
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.media.MediaLibraryQuery
import si.goat.mobile.core.media.MediaRouteKind
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.features.notes.NoteOutboxRow
import si.goat.mobile.features.notes.NoteStatus
import si.goat.mobile.features.notes.NoteWriteRequest
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.git.resolveThreadPullRequestRoute
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestCheckStatus
import si.goat.mobile.features.prs.data.PullRequestCommentKind
import si.goat.mobile.features.prs.data.PullRequestDiffSide
import si.goat.mobile.features.prs.data.PullRequestFilterOptionKind
import si.goat.mobile.features.prs.data.PullRequestFilterOptionsInput
import si.goat.mobile.features.prs.data.PullRequestListFilters
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListState
import si.goat.mobile.features.prs.data.PullRequestMergeMethod
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestReviewCommentDraft
import si.goat.mobile.features.prs.data.PullRequestReviewPosition
import si.goat.mobile.features.prs.data.PullRequestReviewVerdict
import si.goat.mobile.features.prs.data.PullRequestSubmitReviewInput
import si.goat.mobile.navigation.GoatThreadRef
import java.io.File

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LiveTF5DWireAndHttpTest {

    private fun testHost(
        envId: String = "env-hub-1",
        direct: List<String> = emptyList(),
        relays: List<String> = emptyList(),
    ): PersistedPairedHost = PersistedPairedHost(
        environmentId = envId,
        label = "Mac Studio",
        nodeId = "PENNODEIDBASE32ABCDEF12345",
        remoteNoisePubB64 = "ZmFrZS1ub2lzZS1wdWI=",
        deviceId = "phone-dev-1",
        relays = relays,
        direct = direct,
        routeKind = if (direct.isNotEmpty()) ConnectionRouteKind.DIRECT_LAN else ConnectionRouteKind.PEN_RELAY,
    )

    private fun testIdentity(): PenPhoneIdentityRecord = PenPhoneIdentityRecord(
        nodeId = "PHONENODEIDBASE32ABC123456",
        noisePubB64 = "ZmFrZS1ub2lzZS1wdWI=",
        signPubB64 = "ZmFrZS1zaWduLXB1Yg==",
        noiseKeyB64 = "ZmFrZS1ub2lzZS1rZXk=",
    )

    private fun attachHubAndFleetClient(
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        hubEnvId: String = "env-hub-1",
        peerNodeId: String = "peer-linux-1",
        registerProject: Boolean = true,
    ): LiveGoatCoreClient {
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            ioDispatcher = dispatcher,
        )
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = hubEnvId,
                socketId = "pen-$hubEnvId-1",
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        bridge.emitInboundFrame(
            hubEnvId,
            "pen-$hubEnvId-1",
            JSONObject()
                .put("type", "phone_hello")
                .put("environmentId", hubEnvId)
                .put("label", "Mac Studio")
                .toString(),
        )
        if (registerProject) {
            bridge.emitInboundFrame(
                hubEnvId,
                "pen-$hubEnvId-1",
                JSONObject()
                    .put("type", "projects")
                    .put(
                        "projects",
                        JSONArray().put(
                            JSONObject()
                                .put("id", "proj-goat")
                                .put("title", "goat")
                                .put("workspaceRoot", "/Users/jun/Developer/goat"),
                        ),
                    )
                    .toString(),
            )
        }
        bridge.emitInboundFrame(
            hubEnvId,
            "pen-$hubEnvId-1",
            JSONObject()
                .put("type", "fleet_summary")
                .put(
                    "machines",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put("nodeId", hubEnvId)
                                .put("name", "Mac Studio")
                                .put("isLocal", true)
                                .put("online", true),
                        )
                        .put(
                            JSONObject()
                                .put("nodeId", peerNodeId)
                                .put("name", "Linux Box")
                                .put("isLocal", false)
                                .put("online", true),
                        ),
                )
                .toString(),
        )
        return client
    }

    // --- LivePenHttp: P1-02, P1-03, S5-10 ---

    @Test
    fun penHttpDirectOnlyHostPassesEmptyRelaysAndRaisesCapsAndAccepts206AndEmptyFiles() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val capturedRequests = mutableListOf<JSONObject>()
        val directHost = testHost(
            envId = "env-lan-1",
            direct = listOf("192.168.1.42:8765"),
            relays = emptyList(),
        )
        val penHttp = LivePenHttp(
            channel = PenChannel.DEV,
            hostFor = { if (it == directHost.environmentId) directHost else null },
            identityFor = { testIdentity() },
            socketFor = { if (it == directHost.environmentId) "sock-lan-1" else null },
            ioDispatcher = dispatcher,
            execute = { req, _ ->
                capturedRequests.add(req)
                val sinkPath = req.optString("sinkPath")
                if (sinkPath.isNotEmpty()) {
                    // Simulate 0-byte HTTP 206 response
                    File(sinkPath).writeBytes(ByteArray(0))
                }
                JSONObject()
                    .put("status", 206)
                    .put("bytesWritten", 0L)
                    .put("headers", JSONObject().put("content-type", "text/plain"))
            },
        )

        // P1-03: verify raised caps
        assertEquals(100L * 1024L * 1024L, LivePenHttp.MAX_MEDIA_BYTES)
        assertEquals(50L * 1024L * 1024L, LivePenHttp.MAX_ASSET_BYTES)
        // S5-10: isAllowedAssetPath must allow /api/media-gen/ and ?machine= query on valid bot avatars
        assertTrue(LivePenHttp.isAllowedAssetPath("/api/media-gen/file/abc123"))
        assertTrue(LivePenHttp.isAllowedAssetPath("/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png?machine=peer-1"))
        assertFalse(LivePenHttp.isAllowedAssetPath("/api/assets/../secret"))

        // P1-02 & P1-03: direct-only host sends empty relays, accepts 206 and 0-byte file
        val (bytes, mime) = penHttp.fetchAsset("env-lan-1", "/api/assets/tok/empty.txt")
        assertEquals(0, bytes.size)
        assertEquals("text/plain", mime)
        assertEquals(1, capturedRequests.size)
        val relays = capturedRequests.first().getJSONArray("relays")
        assertEquals("Direct-only LAN host must NOT inject compiled default relays", 0, relays.length())
    }

    // --- LiveMediaHostCalls: P1-01, P1-03, P2-03, S8-06, S8-07, S8-08, S8-10 ---

    @Test
    fun mediaHostCallsRoutesFleetMachineExtractsNestedErrorParsesAll5CapabilityFieldsAndStreamsVideo() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val capturedPaths = mutableListOf<String>()
        val hubHost = testHost(envId = "env-hub-1", relays = listOf("relay.goat.si"))
        var nextStatus = 200
        var nextBody = ""
        var nextBytes: ByteArray? = null
        val penHttp = LivePenHttp(
            channel = PenChannel.DEV,
            hostFor = { if (it == hubHost.environmentId) hubHost else null },
            identityFor = { testIdentity() },
            socketFor = { if (it == hubHost.environmentId) "sock-hub-1" else null },
            ioDispatcher = dispatcher,
            execute = { req, _ ->
                capturedPaths.add(req.getString("path"))
                val sinkPath = req.optString("sinkPath")
                if (sinkPath.isNotEmpty()) {
                    val data = nextBytes ?: nextBody.toByteArray(Charsets.UTF_8)
                    File(sinkPath).writeBytes(data)
                    JSONObject()
                        .put("status", nextStatus)
                        .put("bytesWritten", data.size.toLong())
                        .put("headers", JSONObject().put("content-type", if (nextBytes != null) "video/mp4" else "application/json"))
                } else {
                    JSONObject().put("status", nextStatus).put("body", nextBody)
                }
            },
        )
        val media = LiveMediaHostCalls(penHttp) { envId ->
            if (envId == "peer-gpu-1") "env-hub-1" to "peer-gpu-1" else envId to null
        }

        // S8-06 + P2-03 + P1-01: capabilities with all 5 fields + ?machine=peer-gpu-1
        nextStatus = 200
        nextBody = JSONObject()
            .put(
                "models",
                JSONArray().put(
                    JSONObject()
                        .put("provider", "xai")
                        .put("modelId", "grok-video")
                        .put("displayName", "Grok Video")
                        .put("kind", "video")
                        .put("operations", JSONArray().put("generate_video"))
                        .put("configured", true)
                        .put("routeKind", "byos_cli")
                        .put("aspectRatios", JSONArray().put("16:9").put("9:16"))
                        .put("resolutions", JSONArray().put("720p").put("1080p"))
                        .put("durationsSeconds", JSONArray().put(5).put(8).put(12))
                        .put("r2vMaxResolution", "720p"),
                ),
            )
            .toString()
        val capsRes = media.fetchMediaCapabilities("peer-gpu-1") as CoreValueResult.Success
        assertEquals("/api/media-gen/capabilities?machine=peer-gpu-1", capturedPaths.last())
        val model = capsRes.value.models.single()
        assertEquals(MediaRouteKind.BYOS_CLI, model.routeKind)
        assertEquals(listOf("16:9", "9:16"), model.aspectRatios)
        assertEquals(listOf("720p", "1080p"), model.resolutions)
        assertEquals(listOf(5, 8, 12), model.durationsSeconds)
        assertEquals("720p", model.r2vMaxResolution)

        // P2-03 + S8-08: nested {"error":{"code","message"}} must extract clean message
        nextStatus = 429
        nextBody = JSONObject()
            .put("error", JSONObject().put("code", "rate_limited").put("message", "Provider quota exceeded"))
            .toString()
        val errRes = media.fetchMediaLibrary("peer-gpu-1", MediaLibraryQuery()) as CoreValueResult.Failure
        assertEquals("Provider quota exceeded", errRes.message)
        assertTrue(capturedPaths.last().contains("machine=peer-gpu-1"))

        // P1-03 + S8-10: openMediaStream streams via file-backed InputStream (not ByteArrayInputStream)
        nextStatus = 200
        nextBytes = "fake-mp4-stream-payload".toByteArray()
        val streamRes = media.openMediaStream("peer-gpu-1", "/api/media-gen/file/tok-video") as CoreValueResult.Success
        assertEquals("/api/media-gen/file/tok-video?machine=peer-gpu-1", capturedPaths.last())
        assertFalse(
            "openMediaStream must stream from sink file instead of ByteArrayInputStream",
            streamRes.value.stream is java.io.ByteArrayInputStream,
        )
        val readText = streamRes.value.stream.use { it.readBytes().decodeToString() }
        assertEquals("fake-mp4-stream-payload", readText)
    }

    // --- LiveGitHostCalls: S8-01, S8-02, P0-24 ---

    @Test
    fun gitHostCallsRoutesFleetPeersParsesProviderKindAndRootPathAndRejectsRelativeCwd() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "git_status" -> true to JSONObject()
                    .put("isRepo", true)
                    .put("refName", "feat/gitlab")
                    .put("hasPrimaryRemote", true)
                    .put("hasUpstream", true)
                    .put(
                        "sourceControlProvider",
                        JSONObject().put("kind", "gitlab").put("name", "GitLab").put("baseUrl", "https://gitlab.example.com"),
                    )
                    .put(
                        "workingTree",
                        JSONObject()
                            .put("hasChanges", false)
                            .put("rootPath", "/home/dev/worktrees/feat-gitlab")
                            .put("files", JSONArray()),
                    )
                    .toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }

        // P0-24: when no project/thread workspace root exists, must NOT send cwd: "."
        val noProjectBridge = FakeNativeClientBridge()
        val noProjectClient = attachHubAndFleetClient(noProjectBridge, dispatcher, registerProject = false)
        val noCwdRes = noProjectClient.loadGitStatus("env-hub-1", "thr-missing")
        assertTrue("Must fail cleanly instead of sending cwd='.'", noCwdRes is CoreValueResult.Failure)
        assertTrue("Must not transmit git_status with cwd='.'", noProjectBridge.sentRpcs.none { it.method == "git_status" })

        // S8-01 + S8-02: fleet peer routing attaches machine + parses sourceControlProvider.kind & workingTree.rootPath
        val live = attachHubAndFleetClient(bridge, dispatcher, registerProject = true)
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-remote-1")
                        .put("title", "Remote Git Thread")
                        .put("cwd", "/home/dev/repo")
                        .put("machine", JSONObject().put("nodeId", "peer-linux-1").put("name", "Linux Box")),
                )
                .toString(),
        )
        val statusRes = live.loadGitStatus("peer-linux-1", "goat2-remote:peer-linux-1:thr-remote-1") as CoreValueResult.Success
        val sentGit = bridge.sentRpcs.last { it.method == "git_status" }
        val sentParams = JSONObject(sentGit.paramsJson)
        assertEquals("/home/dev/repo", sentParams.getString("cwd"))
        assertEquals("thr-remote-1", sentParams.getString("threadId"))
        assertEquals("peer-linux-1", sentParams.getJSONObject("machine").getString("nodeId"))
        assertEquals(GitSourceControlProviderKind.GITLAB, statusRes.value.sourceControlProviderKind)
        assertEquals("/home/dev/worktrees/feat-gitlab", statusRes.value.worktreePath)
    }

    // --- LiveNotesHostCalls: P0-24, S8-04, S8-05 ---

    @Test
    fun notesHostCallsNeverSendsRelativeCwdOrEmptyThreadIdOrEmptyExpectedVersion() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _ -> true to JSONObject().put("ok", true).toString() }
        val live = attachHubAndFleetClient(bridge, dispatcher, registerProject = false)

        // No absolute workspace root -> must fail without sending cwd=".goat/notes"
        val feedRes = live.loadNotesFeed("env-hub-1")
        assertTrue(feedRes is CoreValueResult.Failure)
        assertTrue(bridge.sentRpcs.none { it.paramsJson.contains(".goat/notes") })

        // With project root -> loadNotesFeed sends cwd=projectRoot and directoryPath=".goat/notes" (never ".")
        val withProjBridge = FakeNativeClientBridge()
        withProjBridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "workspace_write_file" -> true to JSONObject()
                    .put(
                        "workspaceFileWritten",
                        JSONObject()
                            .put("relativePath", ".goat/notes/idea.md")
                            .put("version", "rev-2"),
                    )
                    .toString()
                else -> true to JSONObject().put("workspaceListing", JSONObject().put("entries", JSONArray())).toString()
            }
        }
        val withProjClient = attachHubAndFleetClient(withProjBridge, dispatcher, registerProject = true)
        val okFeed = withProjClient.loadNotesFeed("env-hub-1")
        assertTrue("loadNotesFeed must succeed with absolute project root", okFeed is CoreValueResult.Success)
        val feedParams = JSONObject(withProjBridge.sentRpcs.last { it.method == "workspace_list_entries" }.paramsJson)
        assertEquals("/Users/jun/Developer/goat", feedParams.getString("cwd"))
        assertEquals(".goat/notes", feedParams.getString("directoryPath"))

        // P1 #3: fleet peer note asset downloads resolve to hub transportEnvironmentId
        val peerDownloadEnv = si.goat.mobile.features.notes.resolveNoteAssetDownloadEnvId(
            environmentId = "peer-linux-1",
            catalog = withProjClient.newTaskCatalog.value,
        )
        assertEquals("env-hub-1", peerDownloadEnv)

        // With project root + no matching thread -> writeNote must never send threadId="" or expectedVersion=""
        val writeRes = withProjClient.writeNote("env-hub-1", NoteWriteRequest("idea.md", "hello", baseRevision = ""))
        assertTrue("writeNote without matching workspace thread must fail cleanly", writeRes is CoreValueResult.Failure)
        assertTrue(
            "Must never send threadId='' or expectedVersion='' or relative .goat/notes cwd",
            withProjBridge.sentRpcs.none { rpc ->
                val p = JSONObject(rpc.paramsJson)
                p.optString("cwd") == ".goat/notes" ||
                    (p.has("threadId") && p.optString("threadId").isEmpty()) ||
                    (p.has("expectedVersion") && p.optString("expectedVersion").isEmpty())
            },
        )

        // With a thread whose workspace matches projectRoot -> writeNote sends cwd=projectRoot, relativePath=".goat/notes/idea.md", matched threadId
        withProjBridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-notes-1")
                        .put("title", "Notes Thread")
                        .put("cwd", "/Users/jun/Developer/goat"),
                )
                .toString(),
        )
        val okWrite = withProjClient.writeNote("env-hub-1", NoteWriteRequest("idea.md", "hello", baseRevision = "rev-1"))
        assertTrue("writeNote with matched thread must succeed", okWrite is CoreValueResult.Success)
        val writeParams = JSONObject(withProjBridge.sentRpcs.last { it.method == "workspace_write_file" }.paramsJson)
        assertEquals("/Users/jun/Developer/goat", writeParams.getString("cwd"))
        assertEquals("thr-notes-1", writeParams.getString("threadId"))
        assertEquals(".goat/notes/idea.md", writeParams.getString("relativePath"))
        assertEquals("rev-1", writeParams.getString("expectedVersion"))
    }

    // --- LivePullRequestCoreCalls: S7-01..09, P0-24 ---

    @Test
    fun pullRequestCoreCallsFixesCwdSearchChecksCapabilitiesActivityReviewStartPositionAndRemoteRouting() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "pull_request_list" -> true to JSONObject()
                    .put(
                        "pullRequestList",
                        JSONObject()
                            .put(
                                "items",
                                JSONArray().put(
                                    JSONObject()
                                        .put("host", "github.com")
                                        .put("repository", "goat-si/goat")
                                        .put("number", 99)
                                        .put("title", "Wire Parity")
                                        .put("url", "https://github.com/goat-si/goat/pull/99")
                                        .put("state", "open")
                                        .put("headBranch", "feat/pr")
                                        .put("baseBranch", "goat2")
                                        .put("isDraft", false),
                                ),
                            )
                            .put(
                                "nextCursor",
                                JSONObject()
                                    .put("updatedBefore", "2026-12-20T00:00:00Z")
                                    .put("scopeHash", "a".repeat(64)),
                            )
                            .put("truncated", true),
                    )
                    .toString()
                "pull_request_search" -> true to JSONObject()
                    .put("pullRequestSearch", JSONObject().put("labels", JSONArray()).put("authors", JSONArray()))
                    .toString()
                "pull_request_get" -> true to JSONObject()
                    .put(
                        "pullRequestDetail",
                        JSONObject()
                            .put(
                                "summary",
                                JSONObject()
                                    .put("host", "github.com")
                                    .put("repository", "goat-si/goat")
                                    .put("number", 99)
                                    .put("title", "Wire Parity")
                                    .put("url", "https://github.com/goat-si/goat/pull/99")
                                    .put("state", "open")
                                    .put("headBranch", "feat/pr")
                                    .put("baseBranch", "goat2")
                                    .put("isDraft", false),
                            )
                            .put(
                                "checks",
                                JSONArray().put(
                                    JSONObject()
                                        .put("name", "CI Build")
                                        .put("status", "completed")
                                        .put("conclusion", "success"),
                                ).put(
                                    JSONObject()
                                        .put("name", "Lint")
                                        .put("status", "completed")
                                        .put("conclusion", "failure"),
                                ),
                            ),
                    )
                    .toString()
                "pull_request_capabilities" -> true to JSONObject()
                    .put(
                        "pullRequestCapabilities",
                        JSONObject()
                            .put(
                                "capabilities",
                                JSONObject()
                                    .put("diff", true)
                                    .put("comment", true)
                                    .put("actions", JSONArray().put("merge").put("ready").put("draft").put("delete-branch"))
                                    .put("mergeMethods", JSONArray().put("squash").put("fast-forward"))
                                    .put("search", true)
                                    .put("deleteBranch", true)
                                    .put("labels", true),
                            )
                            .put(
                                "viewerPermissions",
                                JSONObject()
                                    .put("actions", JSONArray().put("merge"))
                                    .put("comment", true)
                                    .put("resolve", false)
                                    .put("verdicts", JSONArray().put("comment"))
                                    .put("requestReviewers", false)
                                    .put("labels", false)
                                    .put("editChangeRequest", false),
                            ),
                    )
                    .toString()
                "pull_request_timeline" -> true to JSONObject()
                    .put(
                        "pullRequestTimeline",
                        JSONObject()
                            .put(
                                "comments",
                                JSONArray().put(
                                    JSONObject()
                                        .put("id", "c1")
                                        .put("kind", "review")
                                        .put("body", "LGTM")
                                        .put("createdAt", "2026-12-20T00:00:00Z")
                                        .put("canEdit", true)
                                        .put(
                                            "reactions",
                                            JSONArray().put(
                                                JSONObject()
                                                    .put("content", "thumbs-up")
                                                    .put("count", 2)
                                                    .put("actors", JSONArray().put("alice"))
                                                    .put("viewerHasReacted", true),
                                            ),
                                        ),
                                ),
                            )
                            .put("commentCount", 1)
                            .put("commentsTruncated", false)
                            .put(
                                "reviewThreads",
                                JSONArray().put(
                                    JSONObject()
                                        .put("id", "rt1")
                                        .put("path", "App.kt")
                                        .put("line", 42)
                                        .put("side", "right")
                                        .put("isResolved", false)
                                        .put("isOutdated", false)
                                        .put("canResolve", true)
                                        .put("nextCommentsCursor", "cur-2")
                                        .put(
                                            "comments",
                                            JSONArray().put(
                                                JSONObject()
                                                    .put("id", "tc1")
                                                    .put("body", "Nit")
                                                    .put("createdAt", "2026-12-20T00:00:00Z")
                                                    .put("diffHunk", "@@ -1,3 +1,4 @@")
                                                    .put("originalLine", 40)
                                                    .put("canEdit", true),
                                            ),
                                        ),
                                ),
                            )
                            .put(
                                "overviewThreads",
                                JSONArray().put(
                                    JSONObject()
                                        .put("id", "ot1")
                                        .put("side", "right")
                                        .put("isResolved", false)
                                        .put("isOutdated", false)
                                        .put("comments", JSONArray()),
                                ),
                            )
                            .put("commits", JSONArray()),
                    )
                    .toString()
                "thread_pull_request" -> true to JSONObject()
                    .put(
                        "threadPullRequest",
                        JSONObject()
                            .put(
                                "pullRequest",
                                JSONObject()
                                    .put("host", "gitlab.com")
                                    .put("repository", "team/app")
                                    .put("number", 7)
                                    .put("url", "https://gitlab.com/team/app/-/merge_requests/7")
                                    .put("state", "open")
                                    .put("title", "GitLab MR 7")
                                    .put("isDraft", true)
                                    .put("additions", 15)
                                    .put("deletions", 3),
                            ),
                    )
                    .toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }
        val live = attachHubAndFleetClient(bridge, dispatcher, registerProject = true)

        // S7-09 + P0-24: reviewGuidesEnabled = false; manual link/unlink gated LocalUiOnly
        val envs = (live.loadPullRequestEnvironments() as CoreValueResult.Success).value
        assertFalse(envs.first().reviewGuidesEnabled)
        val linkRes = live.linkThreadPullRequest("env-hub-1", "thr-1", "#123")
        assertTrue("Manual PR link is LocalUiOnly on phones", linkRes is CoreValueResult.Failure)
        assertTrue(bridge.sentRpcs.none { it.method == "link_thread_pull_request" })

        // S7-01 + P0-24: listPullRequests uses registered project root (never "."), omits author="", injects projectId, preserves nextCursors
        val listRes = live.listPullRequests(
            "env-hub-1",
            PullRequestListInput(
                state = PullRequestListState.OPEN,
                filters = PullRequestListFilters(author = ""),
            ),
        ) as CoreValueResult.Success
        val listRpc = bridge.sentRpcs.last { it.method == "pull_request_list" }
        val listParams = JSONObject(listRpc.paramsJson)
        assertEquals("/Users/jun/Developer/goat", listParams.getString("cwd"))
        assertFalse("Must never send empty author=''", listParams.has("author"))
        assertEquals("proj-goat", listRes.value.entries.single().projectId)
        assertTrue("Must preserve nextCursors", listRes.value.nextCursors.containsKey("proj-goat"))

        // S7-02 + P0-24: pull_request_search sends relation="involved" when repos/orgs empty
        live.loadPullRequestFilterOptions(
            "env-hub-1",
            PullRequestFilterOptionsInput(kind = PullRequestFilterOptionKind.LABELS),
        ) as CoreValueResult.Success
        val searchParams = JSONObject(bridge.sentRpcs.last { it.method == "pull_request_search" }.paramsJson)
        assertEquals("/Users/jun/Developer/goat", searchParams.getString("cwd"))
        assertEquals("involved", searchParams.getString("relation"))

        // S7-05: loadPullRequestChecks maps conclusion (success/failure), never PENDING
        val prRef = PullRequestRef("env-hub-1", "proj-goat", "goat-si/goat", 99)
        val checks = (live.loadPullRequestChecks(prRef) as CoreValueResult.Success).value
        assertEquals(PullRequestCheckStatus.SUCCESS, checks[0].status)
        assertEquals(PullRequestCheckStatus.FAILURE, checks[1].status)

        // S7-06: loadPullRequestDetail calls pull_request_capabilities & respects viewerPermissions + fast-forward
        val detail = (live.loadPullRequestDetail(prRef) as CoreValueResult.Success).value
        assertTrue(PullRequestMergeMethod.FAST_FORWARD in detail.capabilities.mergeMethods)
        assertTrue(PullRequestAction.READY in detail.capabilities.actions)
        assertFalse("Viewer permission resolve=false must not be hardcoded true", detail.viewerPermissions.resolve)
        assertEquals(false, detail.viewerPermissions.labels)

        // S7-07: loadPullRequestActivity preserves overviewThreads, reactions, canEdit, canResolve, kind, diffHunk, originalLine, nextCommentsCursor
        val activity = (live.loadPullRequestActivity(prRef) as CoreValueResult.Success).value
        assertEquals(PullRequestCommentKind.REVIEW, activity.comments.single().kind)
        assertEquals(true, activity.comments.single().canEdit)
        assertEquals(1, activity.comments.single().reactions.size)
        assertEquals(1, activity.overviewThreads.size)
        assertEquals(true, activity.reviewThreads.single().canResolve)
        assertEquals("cur-2", activity.reviewThreads.single().nextCommentsCursor)
        assertEquals("@@ -1,3 +1,4 @@", activity.reviewThreads.single().comments.single().diffHunk)
        assertEquals(40, activity.reviewThreads.single().comments.single().originalLine)

        // S7-08: submitPullRequestReview includes startPosition on multi-line diff comments
        live.submitPullRequestReview(
            PullRequestSubmitReviewInput(
                ref = prRef,
                verdict = PullRequestReviewVerdict.COMMENT,
                body = "Multi-line comment",
                comments = listOf(
                    PullRequestReviewCommentDraft(
                        path = "App.kt",
                        position = PullRequestReviewPosition.Added(newLine = 20),
                        startPosition = PullRequestReviewPosition.Added(newLine = 15),
                        body = "Range nit",
                    ),
                ),
            ),
        ) as CoreValueResult.Success
        val reviewParams = JSONObject(bridge.sentRpcs.last { it.method == "pull_request_submit_review" }.paramsJson)
        val firstComment = reviewParams.getJSONObject("input").getJSONArray("comments").getJSONObject(0)
        assertEquals(15, firstComment.getJSONObject("startPosition").getInt("newLine"))

        // S7-04: loadThreadPullRequests parses top-level PullRequestSummary + resolves projectId for in-app route
        val threadPrs = (live.loadThreadPullRequests("env-hub-1", "thr-1") as CoreValueResult.Success).value
        assertEquals("GitLab MR 7", threadPrs.single().snapshot?.title)
        assertEquals("gitlab", threadPrs.single().provider)
        assertNotNull("projectId must be resolved so GitPullRequestRoute opens in-app", threadPrs.single().projectId)
        val route = resolveThreadPullRequestRoute(live, GoatThreadRef("env-hub-1", "thr-1"), "https://gitlab.com/team/app/-/merge_requests/7")
        assertNotNull("resolveThreadPullRequestRoute must resolve in-app route", route)

        // S7-03: remote fleet peer PR RPC routes through hub with machine ref
        bridge.emitInboundFrame(
            "env-hub-1",
            "pen-env-hub-1-1",
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-remote-pr")
                        .put("title", "Remote PR Thread")
                        .put("cwd", "/home/dev/repo")
                        .put("projectId", "proj-remote")
                        .put("machine", JSONObject().put("nodeId", "peer-linux-1").put("name", "Linux Box")),
                )
                .toString(),
        )
        val remoteListRes = live.listPullRequests(
            "peer-linux-1",
            PullRequestListInput(state = PullRequestListState.OPEN),
        ) as CoreValueResult.Success
        val remoteListParams = JSONObject(bridge.sentRpcs.last { it.method == "pull_request_list" }.paramsJson)
        assertEquals("peer-linux-1", remoteListParams.getJSONObject("machine").getString("nodeId"))
        assertEquals("/home/dev/repo", remoteListParams.getString("cwd"))
        assertEquals("/home/dev/repo", remoteListRes.value.entries.single().projectId)

        // S7-04 / P0-24: watch_thread_pull_request parses HTTPS GitLab MR URL cleanly and rejects non-URL "#123" and http://
        val badWatch = live.setThreadPullRequestWatch("env-hub-1", "thr-1", "#123", true)
        assertTrue("Non-URL '#123' must be rejected before RPC", badWatch is CoreValueResult.Failure)
        val httpWatch = live.setThreadPullRequestWatch("env-hub-1", "thr-1", "http://github.com/goat-si/goat/pull/99", true)
        assertTrue("http:// PR URL must be rejected per Rust valid_pr_url", httpWatch is CoreValueResult.Failure)
        val okWatch = live.setThreadPullRequestWatch(
            "env-hub-1",
            "thr-1",
            "https://gitlab.com/team/sub/app/-/merge_requests/7",
            true,
        )
        assertTrue(okWatch is CoreValueResult.Success)
        val watchParams = JSONObject(bridge.sentRpcs.last { it.method == "watch_thread_pull_request" }.paramsJson)
        assertEquals("gitlab.com", watchParams.getJSONObject("pullRequest").getString("host"))
        assertEquals("team/sub/app", watchParams.getJSONObject("pullRequest").getString("repository"))
        assertEquals(7, watchParams.getJSONObject("pullRequest").getInt("number"))
    }
}
