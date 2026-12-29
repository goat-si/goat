package si.goat.mobile

import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.ExifInterface
import android.net.Uri
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.time.Duration
import kotlin.random.Random
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowToast
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.media.LiveAttachmentUpload
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.library.projects.IncomingShareIntentInbox
import si.goat.mobile.features.mcpapp.McpAppTestComposeHost
import si.goat.mobile.features.prs.registerPullRequestDestinations
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.attach.readCapturedPhotoCandidateFromUri
import si.goat.mobile.features.threads.attach.readFileCandidateFromUri
import si.goat.mobile.features.threads.attach.readMediaCandidateFromUri
import si.goat.mobile.features.threads.attach.validateCapturedPhotoCandidate
import si.goat.mobile.features.threads.attach.validatePickedFileCandidates
import si.goat.mobile.features.threads.attach.validatePickedMediaCandidates
import si.goat.mobile.features.threads.detail.ShareIntentIntake
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Beta .24 lanes A3 and A6 (audit 2524): DV-05, DV-06, DV-07, NQ-03, NQ-04, NQ-05 and AP-11. The screens are the real routes on
 * a live client, and each action is checked as the frame that leaves the phone. Only names that Beta .23 also has are used, so
 * the same file shows each finding failing there.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w480dp-h2400dp")
class Beta24PRsIssuesAttachTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val bridge = FakeNativeClientBridge()
    private lateinit var client: LiveGoatCoreClient
    private val answers = HashMap<String, (JSONObject) -> String>()
    private var refusal: Pair<String, String>? = null

    @Before
    fun setUp() {
        ShadowToast.reset()
        IncomingShareIntentInbox.forgetProcessForTests()
        bridge.rpcResponder = { rpc ->
            val refused = refusal?.takeIf { it.first == rpc.method && kindOf(rpc.paramsJson) !in READS }
            if (refused == null) {
                true to (answers[rpc.method]?.invoke(JSONObject(rpc.paramsJson)) ?: "{}")
            } else {
                bridge.emitChange(
                    NativeClientChange(
                        kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = ENV, requestId = rpc.requestId, method = rpc.method,
                        ok = false, errorCodeText = "forbidden", errorMessage = refused.second, revision = 1L,
                    ),
                )
                false to "{}"
            }
        }
        client = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, ioDispatcher = Dispatchers.Unconfined)
        bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV,
                socketId = SOCKET, attachmentEpoch = 1L, connected = true,
            ),
        )
        bridge.emitInboundFrame(ENV, SOCKET, """{"type":"phone_hello","environmentId":"$ENV","label":"Mac Studio"}""")
        bridge.emitInboundFrame(ENV, SOCKET, """{"type":"projects","projects":[{"id":"proj-goat","title":"goat","workspaceRoot":"/work/goat"}]}""")
    }

    @After
    fun tearDown() {
        IncomingShareIntentInbox.forgetProcessForTests()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(400))
    }

    // DV-05: an existing issue can be edited ---------------------------------------------------------------------------

    private fun answerIssue(truncated: Boolean = false) {
        answers["issue_get"] = {
            """{"issue":{"host":"github.com","repository":"goat-si/goat","number":12,"title":"Crash","state":"open","body":"Steps",
                "url":"https://github.com/goat-si/goat/issues/12","bodyTruncated":$truncated,
                "labels":[{"name":"bug","color":"ff0000"}],"assignees":[{"login":"jun"}]}}"""
        }
        answers["issue_write"] = { params ->
            when (kindOf(params.toString())) {
                "capabilities" -> """{"issueWrite":{"kind":"capabilities","accountId":"acc","create":true,"comment":true,"update":true,
                    "close":true,"reopen":true,"metadata":true}}"""
                "candidates" -> """{"issueWrite":{"kind":"candidates","labels":["bug","android","ui"],"assignees":["jun","mina"],"truncated":false}}"""
                else -> """{"issueWrite":{"kind":"applied"}}"""
            }
        }
    }

    private fun issueWrites() = sent("issue_write").map { it.getJSONObject("input") }.filter { it.getString("kind") !in READS }

    private fun onIssue(verify: Screen.() -> Unit) = mount(GoatRoute.IssueDetail(ENV, "proj-goat", "github.com", "goat-si/goat", 12), verify)

    @Test
    fun dv05_anIssueIsEditedAndOnlyTheChangedFieldsAreSent() {
        answerIssue()
        onIssue {
            click("Edit")
            type("Title", "Crash on start")
            click("android")
            click("mina")
            click("Save")
            assertSame("""{"kind":"update","title":"Crash on start","labels":["bug","android"],"assignees":["jun","mina"]}""", issueWrites().single())
            assertEquals("acc", sent("issue_write").last().getString("expectedAccountId"))
            assertNull("the sheet closes after a save", find("Save"))
        }
    }

    @Test
    fun dv05_aRefusedEditSaysWhyAndKeepsTheText() {
        answerIssue()
        refusal = "issue_write" to "Issues are locked"
        onIssue {
            click("Edit")
            type("Description", "Better steps")
            click("Save")
            assertSame("""{"kind":"update","body":"Better steps"}""", issueWrites().single())
            assertTrue("${texts()}", texts().any { "Issues are locked" in it })
            assertNotNull(find("Better steps"))
        }
    }

    @Test
    fun dv05_theNextEditStartsFromWhatWasSavedEvenWhenReadingAgainFails() {
        answerIssue()
        onIssue {
            refusal = "issue_get" to "Offline"
            click("Edit")
            click("android")
            click("Save")
            click("Edit")
            click("ui")
            click("Save")
            assertSame("""{"kind":"update","labels":["bug","android","ui"]}""", issueWrites().last())
        }
    }

    @Test
    fun dv05_aDescriptionLoadedInPartCannotBeOverwritten() {
        answerIssue(truncated = true)
        onIssue {
            click("Edit")
            assertNull(find("Description"))
            click("android")
            click("Save")
            assertSame("""{"kind":"update","labels":["bug","android"]}""", issueWrites().single())
        }
    }

    @Test
    fun dv05_anIssueCanBeClosedAsNotPlanned() {
        answerIssue()
        onIssue {
            click("Choose a close reason")
            click("Close as not planned")
            assertSame("""{"kind":"state","state":"closed","stateReason":"not_planned"}""", issueWrites().single())
        }
    }

    // DV-06 and DV-07: checks, workflow runs, deployments, merge queue, reviews ----------------------------------------------

    private fun answerPullRequest(
        actions: List<String> = FORGE_ACTIONS,
        queue: String? = null,
        labels: String = "[]",
        body: String = "",
        permitted: List<String> = actions,
    ) {
        val caps = """"capabilities":{"diff":true,"comment":true,"actions":${JSONArray(actions)},"mergeMethods":["squash"],"search":true,"workflowRuns":true},
            "viewerPermissions":{"actions":${JSONArray(permitted)},"comment":true,"resolve":true,"verdicts":[],"requestReviewers":true}"""
        answers["pull_request_get"] = {
            """{"pullRequestDetail":{"summary":{"host":"github.com","repository":"goat-si/goat","number":700,"title":"Wire it",
                "url":"https://github.com/goat-si/goat/pull/700","state":"open","mergeability":"mergeable","baseBranch":"goat2",
                "headBranch":"feat","labels":$labels},"headSha":"$HEAD","body":${JSONObject.quote(body)},${queue?.let { """"mergeQueue":$it,""" }.orEmpty()}
                "checks":[{"name":"unit","status":"failure","url":"https://github.com/goat-si/goat/actions/runs/9/job/2"},
                {"name":"cla","status":"success","url":"https://cla.example/1"}],$caps}}"""
        }
        answers["pull_request_capabilities"] = { """{"pullRequestCapabilities":{$caps}}""" }
        answers["pull_request_workflow_runs"] = { params ->
            val workflows = ""","workflows":[{"id":5,"name":"Release","inputs":[
                {"name":"version","description":"Version","type":"string","required":true},
                {"name":"channel","description":"Channel","type":"choice","required":true,"defaultValue":"beta","options":["beta","stable"]},
                {"name":"note","description":"Note","type":"string","required":false}]}]"""
            val jobs = if (params.optLong("runId") == 9L) """[{"id":2,"name":"unit tests","status":"in_progress","conclusion":null}]""" else "[]"
            """{"pullRequestWorkflowRuns":{"runs":[{"id":9,"name":"CI","runNumber":41,"attempt":1,"status":"in_progress","conclusion":null,
                "event":"pull_request","startedAt":null,"updatedAt":null,"url":"https://github.com/goat-si/goat/actions/runs/9"}],
                "jobs":$jobs,"truncated":false${if (params.optBoolean("includeWorkflows")) workflows else ""}}}"""
        }
        answers["pull_request_deployments"] = {
            """{"pullRequestDeployments":{"headSha":"$deploymentHead","deployments":[{"id":1,"environment":"preview","state":"success","environmentUrl":null}],
                "pendingReviews":[{"runId":9,"environments":[{"id":77,"name":"production"}],"canApprove":true}],"truncated":false}}"""
        }
        answers["pull_request_timeline"] = {
            """{"pullRequestTimeline":{"comments":[
                {"id":"PRR_1","kind":"review","author":{"login":"mina"},"body":"Looks good","createdAt":"2026-12-01T00:00:00Z","reviewState":"approved"},
                {"id":"IC_1","kind":"issue-comment","author":{"login":"jun"},"body":"Thanks","createdAt":"2026-12-01T00:00:00Z"}]}}"""
        }
    }

    private var deploymentHead = HEAD

    private fun runActions() = sent("pull_request_run_action").map { it.getJSONObject("input") }

    private fun onPullRequest(verify: Screen.() -> Unit) = mount(GoatRoute.PullRequest(ENV, "proj-goat", "goat-si/goat", 700), verify)

    @Test
    fun dv06_failedChecksRunAgainOnTheHeadOnScreen() {
        answerPullRequest()
        onPullRequest {
            clickStarting("Checks,")
            click("Re-run failed checks")
            assertEquals("asks first", 0, runActions().size)
            click("Re-run")
            assertSame("""{"action":"rerun-failed-checks","headSha":"$HEAD"}""", runActions().single())
        }
    }

    @Test
    fun dv06_aRefusedReRunSaysWhy() {
        answerPullRequest()
        refusal = "pull_request_run_action" to "The head moved"
        onPullRequest {
            clickStarting("Checks,")
            click("Re-run failed checks")
            click("Re-run")
            assertTrue("${texts()}", texts().any { "The head moved" in it })
        }
    }

    @Test
    fun dv06_aRunningWorkflowIsCancelled() {
        answerPullRequest()
        onPullRequest {
            openManage("Workflow runs")
            click("CI")
            assertNotNull("the jobs of the run are listed", find("unit tests"))
            click("Cancel run")
            clickLast("Cancel run")
            assertSame("""{"action":"cancel-workflow-run","headSha":"$HEAD","runId":9}""", runActions().single())
        }
    }

    @Test
    fun dv06_aWaitingDeploymentIsApprovedOrRejected() {
        answerPullRequest()
        onPullRequest {
            openManage("Deployments")
            click("production")
            type("Comment (optional)", "Ship it")
            click("Approve")
            click("production")
            click("Reject")
            val (approved, rejected) = runActions()
            assertSame(
                """{"action":"approve-deployment","headSha":"$HEAD","runId":9,"environmentIds":[77],"message":"Ship it"}""", approved,
            )
            assertSame("""{"action":"reject-deployment","headSha":"$HEAD","runId":9,"environmentIds":[77],"message":""}""", rejected)
        }
    }

    @Test
    fun dv06_aDeploymentOfAnotherHeadIsNotApproved() {
        answerPullRequest()
        deploymentHead = "other"
        onPullRequest {
            openManage("Deployments")
            assertTrue("${texts()}", texts().any { "New commits arrived" in it })
            assertNull("the row opens no review", clickable("production"))
        }
    }

    @Test
    fun dv07_allChecksRunAgain() {
        answerPullRequest()
        onPullRequest {
            clickStarting("Checks,")
            click("Re-run all checks")
            assertTrue("says which checks stay: ${texts()}", texts().any { "other services" in it && "(1)" in it })
            click("Re-run")
            assertSame("""{"action":"rerun-all-checks","headSha":"$HEAD"}""", runActions().single())
        }
    }

    @Test
    fun dv07_theMergeQueueIsJoinedAndLeft() {
        answerPullRequest(queue = """{"enabled":true,"autoMergeAllowed":false,"entryState":null}""")
        onPullRequest {
            click("Add to merge queue")
            click("Add")
            assertSame("""{"action":"enqueue-merge-queue","headSha":"$HEAD"}""", runActions().single())
        }
        answerPullRequest(queue = """{"enabled":true,"autoMergeAllowed":false,"entryState":"QUEUED"}""")
        onPullRequest {
            click("Remove from merge queue")
            click("Remove")
            assertSame("""{"action":"dequeue-merge-queue","headSha":"$HEAD"}""", runActions().last())
        }
    }

    @Test
    fun dv07_aHeldPullRequestIsNotOfferedForTheQueue() {
        val queue = """{"enabled":true,"autoMergeAllowed":false,"entryState":null}"""
        for ((labels, body) in listOf("""[{"name":"Do not merge"}]""" to "", "[]" to "Intro\n\n> **HOLD** until Monday")) {
            answerPullRequest(queue = queue, labels = labels, body = body)
            onPullRequest { assertNull("$labels $body", find("Add to merge queue")) }
        }
        answerPullRequest(queue = queue, body = "We hold hands\n```\nHOLD\n```\nHOLDING")
        onPullRequest { assertNotNull("only a line that starts with HOLD counts", find("Add to merge queue")) }
    }

    @Test
    fun dv07_aStaleReviewIsDismissedWithAReason() {
        answerPullRequest()
        onPullRequest {
            click("Activity")
            click("Dismiss review")
            type("Reason", "The code changed")
            clickLast("Dismiss review")
            assertSame("""{"action":"dismiss-review","reviewId":"PRR_1","message":"The code changed"}""", runActions().single())
        }
    }

    @Test
    fun dv07_aWorkflowIsStartedWithItsInputs() {
        answerPullRequest()
        onPullRequest {
            openManage("Workflow runs")
            click("Run a workflow")
            click("Release")
            click("Run workflow")
            assertEquals("a required input is missing", 0, runActions().size)
            type("Version *", "1.2.3")
            click("Channel *")
            click("stable")
            click("Run workflow")
            assertSame(
                """{"action":"dispatch-workflow","headSha":"$HEAD","workflowId":5,"workflowInputs":{"version":"1.2.3","channel":"stable"}}""",
                runActions().single(),
            )
        }
    }

    @Test
    fun dv06_dv07_nothingIsOfferedThatTheAccountMayNotDo() {
        answerPullRequest(permitted = emptyList(), queue = """{"enabled":true,"autoMergeAllowed":false,"entryState":null}""")
        onPullRequest {
            clickStarting("Checks,")
            for (label in listOf("Re-run failed checks", "Re-run all checks", "Add to merge queue")) assertNull(label, find(label))
            openManage("Workflow runs")
            assertNull(find("Run a workflow"))
            click("CI")
            assertNull(find("Cancel run"))
        }
    }

    // NQ-03, NQ-04 and NQ-05: files and photos ---------------------------------------------------------------------------

    private class Uploaded(val request: JSONObject, val bytes: ByteArray)

    private fun upload(attachment: ComposerAttachment, content: ByteArray): Uploaded = runBlocking {
        lateinit var request: JSONObject
        lateinit var sent: ByteArray
        LiveAttachmentUpload(
            openContent = { ByteArrayInputStream(content) },
            sign = { _, _, asked ->
                request = JSONObject(asked.toString())
                JSONObject().put("attachmentId", "a1").put("relativeUrl", "/api/attachments/upload/token")
            },
            upload = { _, _, _, bytes ->
                sent = bytes
                val blob = JSONObject().put("path", "blobs/a1").put("sizeBytes", bytes.size)
                LiveAttachmentUpload.HttpResult(200, JSONObject(request.toString()).put("id", "a1").put("blob", blob).toString())
            },
        ).upload(ENV, "thr-1", attachment)
        Uploaded(request, sent)
    }

    private fun attachment(name: String, mime: String?, kind: AttachmentKind) =
        ComposerAttachment("local", name, kind, "", "content://picker/$name", mime)

    /** Noise barely compresses, so this is a photo over 10 MB. */
    private fun largePhoto(): ByteArray {
        val side = 3_000
        val random = Random(7)
        val pixels = IntArray(side * side) { random.nextInt() or (0xFF shl 24) }
        val bytes = encoded(Bitmap.createBitmap(pixels, side, side, Bitmap.Config.ARGB_8888), Bitmap.CompressFormat.JPEG)
        assertTrue("${bytes.size}", bytes.size > TEN_MB)
        return bytes
    }

    private fun encoded(bitmap: Bitmap, format: Bitmap.CompressFormat): ByteArray =
        ByteArrayOutputStream().also { bitmap.compress(format, 100, it) }.toByteArray()

    private fun sizeOf(jpeg: ByteArray): Pair<Int, Int> {
        assertEquals("a JPEG", 0xFFD8, ((jpeg[0].toInt() and 0xFF) shl 8) or (jpeg[1].toInt() and 0xFF))
        return BitmapFactory.decodeByteArray(jpeg, 0, jpeg.size).let { it.width to it.height }
    }

    private fun content(name: String, bytes: ByteArray): Uri = Uri.parse("content://picker/$name").also { uri ->
        shadowOf(context.contentResolver).registerInputStreamSupplier(uri) { ByteArrayInputStream(bytes) }
    }

    @Test
    fun nq03_aLargePictureChosenAsAFileIsSentAsAFile() = runBlocking {
        val photo = largePhoto()
        val candidate = readFileCandidateFromUri(context, content("big.jpg", photo), 50L * 1024 * 1024, Dispatchers.Unconfined)
        val picked = validatePickedFileCandidates(0, 50L * 1024 * 1024, listOf(candidate.copy(mimeType = "image/jpeg"))).accepted.single()
        val uploaded = upload(picked, photo)
        assertEquals("file", uploaded.request.getString("type"))
        assertEquals("image/jpeg", uploaded.request.getString("mimeType"))
        assertArrayEquals("the file is not changed", photo, uploaded.bytes)
    }

    @Test
    fun nq03_nq04_aPhotoThisPhoneCannotDecodeStillGoesOutAsAFile() {
        for ((name, mime) in listOf("IMG_1.HEIC" to "image/heic", "drawing.svg" to "image/svg+xml", "scan.tiff" to "image/tiff")) {
            val uploaded = upload(attachment(name, mime, AttachmentKind.IMAGE), byteArrayOf(1, 2, 3))
            assertEquals(name, "file", uploaded.request.getString("type"))
            assertEquals(name, uploaded.request.getString("name"))
            assertEquals(mime, uploaded.request.getString("mimeType"))
        }
    }

    /** Robolectric has no HEIC codec. The phone's decoder looks at the bytes, not the name, so a PNG stands in for the photo. */
    @Test
    fun nq04_aHeicPhotoReachesTheAgentAsAnImage() {
        val photo = encoded(Bitmap.createBitmap(3_000, 1_500, Bitmap.Config.ARGB_8888).apply { eraseColor(-0x10000) }, Bitmap.CompressFormat.PNG)
        for ((mime, kind) in listOf("image/heic" to AttachmentKind.IMAGE, "image/heif" to AttachmentKind.FILE, null to AttachmentKind.FILE)) {
            val uploaded = upload(attachment("IMG_1.HEIC", mime, kind), photo)
            assertEquals("image", uploaded.request.getString("type"))
            assertEquals("image/jpeg", uploaded.request.getString("mimeType"))
            assertEquals("IMG_1.jpg", uploaded.request.getString("name"))
            assertEquals(uploaded.bytes.size, uploaded.request.getInt("sizeBytes"))
            assertEquals(2_000 to 1_000, sizeOf(uploaded.bytes))
        }
    }

    @Test
    fun nq04_aPickedHeicPhotoIsAJpegInTheComposer() = runBlocking {
        val photo = encoded(Bitmap.createBitmap(300, 200, Bitmap.Config.ARGB_8888), Bitmap.CompressFormat.PNG)
        val uri = content("IMG_2.heic", photo)
        val media = readMediaCandidateFromUri(context, uri, null, Dispatchers.Unconfined)
        val file = readFileCandidateFromUri(context, uri, 50L * 1024 * 1024, Dispatchers.Unconfined)
        for (picked in listOf(validatePickedMediaCandidates(0, null, listOf(media)), validatePickedFileCandidates(0, TEN_MB, listOf(file)))) {
            val attachment = picked.accepted.single()
            assertEquals("IMG_2.jpg" to "image/jpeg", attachment.name to attachment.mimeType)
            assertEquals(AttachmentKind.IMAGE, attachment.kind)
            assertEquals(300 to 200, sizeOf(File(Uri.parse(attachment.uriString).path!!).readBytes()))
        }
    }

    @Test
    fun nq04_aPhotoTakenSidewaysArrivesUpright() {
        val file = File(context.cacheDir, "sideways.jpg")
        file.writeBytes(encoded(Bitmap.createBitmap(400, 200, Bitmap.Config.ARGB_8888), Bitmap.CompressFormat.JPEG))
        ExifInterface(file.path).apply {
            setAttribute(ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_ROTATE_90.toString())
            saveAttributes()
        }
        val uploaded = upload(attachment("IMG_3.heic", "image/heic", AttachmentKind.IMAGE), file.readBytes())
        assertEquals(200 to 400, sizeOf(uploaded.bytes))
    }

    @Test
    fun nq05_aPhotoOverTenMegabytesIsResizedInsteadOfRefused() = runBlocking {
        val uri = content("panorama.jpg", largePhoto())
        val library = readMediaCandidateFromUri(context, uri, null, Dispatchers.Unconfined)
        val camera = readCapturedPhotoCandidateFromUri(context, uri, Dispatchers.Unconfined)
        for (outcome in listOf(validatePickedMediaCandidates(0, null, listOf(library)), validateCapturedPhotoCandidate(0, camera))) {
            assertNull("${outcome.error}", outcome.error)
            val attachment = outcome.accepted.single()
            val jpeg = File(Uri.parse(attachment.uriString).path!!).readBytes()
            assertEquals(jpeg.size.toLong(), attachment.sizeBytes)
            assertTrue(jpeg.size <= TEN_MB)
            assertEquals(2_000 to 2_000, sizeOf(jpeg))
        }
    }

    @Test
    fun nq05_aLargeSharedPhotoIsResizedWhenItIsSent() {
        val uploaded = upload(attachment("shared.png", "image/png", AttachmentKind.IMAGE), largePhoto())
        assertEquals("image", uploaded.request.getString("type"))
        assertEquals("shared.jpg", uploaded.request.getString("name"))
        assertTrue(uploaded.bytes.size <= TEN_MB)
    }

    @Test
    fun nq05_aLargeAnimationIsSentWholeInsteadOfAsOnePicture() {
        val animation = "GIF89a".toByteArray() + ByteArray(TEN_MB.toInt())
        val uploaded = upload(attachment("dance.gif", "image/gif", AttachmentKind.IMAGE), animation)
        assertEquals("file", uploaded.request.getString("type"))
        assertArrayEquals(animation, uploaded.bytes)
    }

    // AP-11: files the share sheet cannot take ---------------------------------------------------------------------------

    private fun share(vararg files: Pair<String, Long>, text: String? = null): ShareIntentIntake.RouteDestination {
        val uris = ArrayList(files.map { Uri.parse("content://com.example.files/${it.first}") })
        val intent = Intent(Intent.ACTION_SEND_MULTIPLE).setType("*/*").putParcelableArrayListExtra(Intent.EXTRA_STREAM, uris)
        text?.let { intent.putExtra(Intent.EXTRA_TEXT, it) }
        return ShareIntentIntake.routeShareIntent(
            context, intent, activeThreadRef = null, threadKeyResolver = { env, id -> "$env::$id" }, draftStore = null,
            mimeResolver = { if (it.lastPathSegment!!.endsWith(".apk")) "application/vnd.android.package-archive" else "video/mp4" },
            metadataResolver = { uri -> files.first { it.first == uri.lastPathSegment } },
        )
    }

    @Test
    fun ap11_aShareWithNothingLeftSaysWhy() {
        assertEquals(ShareIntentIntake.RouteDestination.REJECTED, share("holiday.mp4" to 30L * 1024 * 1024, "app.apk" to 10L))
        val message = ShadowToast.getTextOfLatestToast().orEmpty()
        assertTrue(message, "'holiday.mp4' exceeds the 25 MB attachment limit." in message)
        assertTrue(message, "'app.apk'" in message)
        assertTrue(IncomingShareIntentInbox.pending().isEmpty())
    }

    /** An app that shares a file without naming its size. */
    class SilentProvider : android.content.ContentProvider() {
        override fun onCreate() = true
        override fun query(uri: Uri, columns: Array<out String>?, where: String?, args: Array<out String>?, order: String?) = null
        override fun getType(uri: Uri) = "video/mp4"
        override fun insert(uri: Uri, values: android.content.ContentValues?) = null
        override fun delete(uri: Uri, where: String?, args: Array<out String>?) = 0
        override fun update(uri: Uri, values: android.content.ContentValues?, where: String?, args: Array<out String>?) = 0
        override fun openFile(uri: Uri, mode: String): android.os.ParcelFileDescriptor = android.os.ParcelFileDescriptor.open(
            File(context!!.cacheDir, uri.lastPathSegment!!), android.os.ParcelFileDescriptor.MODE_READ_ONLY,
        )
    }

    @Test
    fun ap11_aFileWhoseAppDoesNotNameItsSizeIsMeasured() = runBlocking {
        java.io.RandomAccessFile(File(context.cacheDir, "silent.mp4"), "rw").use { it.setLength(30L * 1024 * 1024) }
        org.robolectric.Robolectric.setupContentProvider(SilentProvider::class.java, "com.example.silent")
        val intent = Intent(Intent.ACTION_SEND).setType("video/mp4").putExtra(Intent.EXTRA_STREAM, Uri.parse("content://com.example.silent/silent.mp4"))
        val destination = ShareIntentIntake.routeShareIntentAsync(context, intent, null, { env, id -> "$env::$id" }, null)
        assertEquals(ShareIntentIntake.RouteDestination.REJECTED, destination)
        assertEquals("'silent.mp4' exceeds the 25 MB attachment limit.", ShadowToast.getTextOfLatestToast())
    }

    @Test
    @Config(qualifiers = "ko")
    fun ap11_theReasonIsInThePersonsLanguage() {
        share("휴가.mp4" to 30L * 1024 * 1024)
        assertEquals("'휴가.mp4' 파일이 25 MB 첨부 한도를 초과해요.", ShadowToast.getTextOfLatestToast())
    }

    @Test
    fun ap11_aNewTaskFromAMixedShareSaysWhatWasLeftOut() {
        val destination = share("holiday.mp4" to 30L * 1024 * 1024, "clip.mp4" to 10L, text = "Look")
        assertEquals(ShareIntentIntake.RouteDestination.NEW_TASK_SHEET, destination)
        val share = IncomingShareIntentInbox.pending().single()
        assertEquals(listOf("clip.mp4"), share.attachments.map { it.name })
        assertEquals(listOf("'holiday.mp4' exceeds the 25 MB attachment limit."), share.warnings)
    }

    // Harness ----------------------------------------------------------------------------------------------------------

    private fun kindOf(params: String): String = JSONObject(params).optJSONObject("input")?.optString("kind").orEmpty()

    private fun sent(method: String): List<JSONObject> = bridge.sentRpcs.filter { it.method == method }.map { JSONObject(it.paramsJson) }

    /** The same keys with the same values; the computer refuses a key it does not expect. */
    private fun assertSame(expected: String, actual: JSONObject) = assertEquals(flat(JSONObject(expected)), flat(actual))

    private fun flat(value: Any?): Any? = when (value) {
        is JSONObject -> value.keys().asSequence().associateWith { flat(value.get(it)) }
        is JSONArray -> (0 until value.length()).map { flat(value.get(it)) }
        is Number -> value.toLong()
        else -> value
    }

    private fun mount(route: GoatRoute, verify: Screen.() -> Unit) {
        val registry = GoatDestinationRegistry().apply {
            registerPullRequestDestinations(client, ThreadDraftStore())
            GoatRouteName.entries.filterNot(::isRegistered).forEach { register(it) {} }
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry).apply { push(route) }
        val host = McpAppTestComposeHost()
        try {
            host.setContent {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) { GoatNativeTheme { registry.Content(route) } }
            }
            Screen(host).apply { settle() }.verify()
        } finally {
            host.dispose()
        }
    }

    /** Finds and clicks nodes in every window, sheets, menus and dialogs included (as Beta21IssuesGitPrWiringTest does). */
    private inner class Screen(private val host: McpAppTestComposeHost) {
        @OptIn(ExperimentalComposeUiApi::class)
        fun settle() = repeat(5) {
            host.pumpFrames(12)
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(60))
            windows().flatMap(::roots).forEach { (it as? ViewRootForTest)?.measureAndLayoutForTest() }
        }

        private fun roots(view: View): List<RootForTest> = when (view) {
            is RootForTest -> listOf(view)
            is ViewGroup -> (0 until view.childCount).flatMap { roots(view.getChildAt(it)) }
            else -> emptyList()
        }

        @Suppress("UNCHECKED_CAST")
        private fun windows(): List<View> {
            val global = Class.forName("android.view.WindowManagerGlobal")
            val instance = global.getMethod("getInstance").invoke(null)
            return (global.getDeclaredField("mViews").apply { isAccessible = true }.get(instance) as List<View>).toList()
        }

        /** The front-most window comes first. */
        private fun nodes(): List<SemanticsNode> {
            fun all(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::all)
            return windows().asReversed().flatMap(::roots).flatMap { all(it.semanticsOwner.unmergedRootSemanticsNode) }
        }

        private fun labels(node: SemanticsNode): List<String> =
            node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
                listOfNotNull(node.config.getOrNull(SemanticsProperties.EditableText)?.text) +
                node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

        fun find(label: String): SemanticsNode? = nodes().firstOrNull { label in labels(it) }

        fun clickable(label: String): SemanticsNode? =
            generateSequence(find(label)) { it.parent }.firstOrNull { it.config.getOrNull(SemanticsActions.OnClick) != null }

        fun click(label: String) = press(label, nodes().firstOrNull { label in labels(it) })

        /** The confirm button of a dialog whose title says the same. */
        fun clickLast(label: String) {
            val front = roots(windows().last()).toSet()
            press(label, nodes().last { label in labels(it) && it.root in front })
        }

        fun clickStarting(prefix: String) = press(prefix, nodes().firstOrNull { node -> labels(node).any { it.startsWith(prefix) } })

        private fun press(label: String, found: SemanticsNode?) {
            val node = generateSequence(found) { it.parent }.firstOrNull { it.config.getOrNull(SemanticsActions.OnClick) != null }
                ?: throw AssertionError("'$label' cannot be clicked. Visible: ${texts()}")
            if (SemanticsProperties.Disabled !in node.config) node.config[SemanticsActions.OnClick].action!!.invoke()
            settle()
        }

        fun openManage(page: String) {
            click("More actions")
            click("Manage")
            click(page)
        }

        fun type(label: String, text: String) {
            val field = generateSequence(find(label)) { it.parent }.firstOrNull { it.config.getOrNull(SemanticsActions.SetText) != null }
                ?: throw AssertionError("No field '$label'. Visible: ${texts()}")
            field.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(text))
            settle()
        }

        fun texts(): List<String> = nodes().flatMap(::labels).distinct()
    }

    private companion object {
        const val ENV = "env-hub"
        const val SOCKET = "sock-1"
        const val HEAD = "a1b2c3"
        const val TEN_MB = 10L * 1024 * 1024
        val READS = setOf("capabilities", "candidates")
        val FORGE_ACTIONS = listOf(
            "rerun-failed-checks", "rerun-all-checks", "cancel-workflow-run", "dispatch-workflow", "approve-deployment",
            "reject-deployment", "enqueue-merge-queue", "dequeue-merge-queue", "dismiss-review",
        )
    }
}
