package si.goat.mobile

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.auth.AndroidDpopSigner
import si.goat.mobile.core.auth.AndroidSecretStoreBridge
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.auth.ClientCacheSummary
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.FfiCloudAuthConfig
import si.goat.mobile.core.auth.FfiCloudSessionState
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.auth.RustCloudAuthManagerAdapter
import si.goat.mobile.core.auth.b64StandardDecode
import si.goat.mobile.core.auth.b64StandardEncode
import si.goat.mobile.core.auth.b64UrlDecode
import si.goat.mobile.core.auth.b64UrlEncode
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.ffi.dispatchPenProxyUnregisterAsync
import si.goat.mobile.core.ffi.handlePenProxyCompletionSuccess
import si.goat.mobile.core.media.LiveMediaHostCalls
import si.goat.mobile.core.media.MediaLibraryQuery
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientFrames
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.core.storage.AppPreferencesStore
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.artifacts.ArtifactInvalidationEpochStore
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import java.io.ByteArrayInputStream
import java.io.File
import java.util.Base64
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta9CoreFramesHttpFixesTest {

    private class InMemorySecretStore : SecureSecretStore {
        private val map = ConcurrentHashMap<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean { map[key] = value; return true }
        override fun remove(key: String): Boolean = map.remove(key) != null
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    private fun locateMainJavaRoot(): File = listOf(
        File("app/src/main/java/si/goat/mobile"),
        File("src/main/java/si/goat/mobile"),
        File("apps/mobile-android/app/src/main/java/si/goat/mobile"),
    ).first { it.isDirectory }

    private fun emptyWorkspace(): WorkspaceSnapshot = WorkspaceSnapshot(
        connectionState = CoreConnectionState.Disconnected,
        activeEnvironmentName = null,
        accountInitial = "G",
        needsYouCount = 0,
        bots = emptyList(),
        threads = emptyList(),
        inboxItems = emptyList(),
        librarySections = emptyList(),
        hosts = emptyList(),
        cacheSummary = ClientCacheSummary(),
    )

    private fun pairedHostStore(vararg envIds: String): InMemorySecretStore {
        val store = InMemorySecretStore()
        val arr = JSONArray()
        for (envId in envIds) {
            arr.put(
                JSONObject()
                    .put("environmentId", envId).put("label", "Mac $envId")
                    .put("nodeId", "node-$envId").put("remoteNoisePubB64", "remote-pub-$envId")
                    .put("relays", JSONArray().put("https://relay.example.test"))
                    .put("direct", JSONArray()).put("routeKind", ConnectionRouteKind.PEN_RELAY.name),
            )
        }
        store.putString(CutoverPairedMachineStore.KEY_PAIRED_HOSTS, arr.toString())
        store.putString(CutoverPairedMachineStore.KEY_ACTIVE_HOST_ID, envIds.first())
        store.putString(CutoverPairedMachineStore.KEY_PHONE_NOISE_KEY, "phone-noise-key")
        return store
    }

    @Before
    fun setUp() {
        ArtifactInvalidationEpochStore.resetForTesting()
        RustCloudAuthManagerAdapter.resetForTests()
    }

    @After
    fun tearDown() {
        ArtifactInvalidationEpochStore.resetForTesting()
        RustCloudAuthManagerAdapter.resetForTests()
    }

    // ---- P0-1: API 24-25 crash java.util.Base64 ----

    @Test
    fun p0_1_authBindingsDoNotUseApi26JavaUtilBase64AndRoundTripDpopKeys() {
        val root = locateMainJavaRoot()
        val cloudAuthSrc = File(root, "core/auth/RustCloudAuthBindings.kt").readText()
        val dpopSrc = File(root, "core/auth/RustDpopAndPairingBindings.kt").readText()

        assertFalse(
            "RustCloudAuthBindings.kt must not import or call java.util.Base64 (crashes API 24-25)",
            cloudAuthSrc.contains("java.util.Base64") || cloudAuthSrc.contains("Base64.getUrlDecoder"),
        )
        assertFalse(
            "RustDpopAndPairingBindings.kt must not import or call java.util.Base64 (crashes API 24-25)",
            dpopSrc.contains("java.util.Base64") || dpopSrc.contains("Base64.getEncoder") ||
                dpopSrc.contains("Base64.getDecoder") || dpopSrc.contains("Base64.getUrlEncoder"),
        )

        val store = InMemorySecretStore()
        val signer1 = AndroidDpopSigner(store)
        val jwk1 = signer1.publicKeyJwk()
        assertEquals("EC", jwk1.kty)
        assertEquals("P-256", jwk1.crv)
        assertFalse("DPoP JWK x must be unpadded base64url", jwk1.x.contains('='))
        assertFalse("DPoP JWK y must be unpadded base64url", jwk1.y.contains('='))

        val signer2 = AndroidDpopSigner(store)
        assertEquals(jwk1, signer2.publicKeyJwk())
        assertEquals(64, signer2.signEs256("header.payload".toByteArray(Charsets.UTF_8)).size)

        val mgr = RustCloudAuthManagerAdapter.open(
            AndroidSecretStoreBridge(store), signer2, FfiCloudAuthConfig(vaultNamespace = "goat.b9.p01"),
        )
        val thumbprint = mgr.publicKeyThumbprint()
        assertEquals(43, thumbprint.length)
        assertFalse(thumbprint.contains('='))

        for (len in listOf(0, 1, 2, 3, 4, 31, 32, 33, 64)) {
            val sample = ByteArray(len) { idx -> ((idx * 37 + 19) and 0xFF).toByte() }
            val std = b64StandardEncode(sample)
            val url = b64UrlEncode(sample)
            assertEquals(Base64.getEncoder().encodeToString(sample), std)
            assertEquals(Base64.getUrlEncoder().withoutPadding().encodeToString(sample), url)
            assertTrue(sample.contentEquals(b64StandardDecode(std)!!))
            assertTrue(sample.contentEquals(b64UrlDecode(url)!!))
        }
        assertNull("Unpadded base64url must reject '=' padding", b64UrlDecode("QQ=="))
        assertNull("Non-canonical trailing bits must be rejected", b64UrlDecode("QR"))
        assertNull("Invalid standard padding length must be rejected", b64StandardDecode("QQ="))
        assertNull("Invalid character must be rejected", b64StandardDecode("QQ*!"))
    }

    // ---- P0-2: New-Task attachment upload bypass ----

    @Test
    fun p0_2_startNewTaskAndPrepareFleetStartUploadLocalAttachments() = runTest {
        val bridge = FakeNativeClientBridge()
        val store = pairedHostStore("env-1")
        val uploadedHttpPaths = CopyOnWriteArrayList<String>()
        val uploadedPayloads = CopyOnWriteArrayList<ByteArray>()
        val seenRpcs = CopyOnWriteArrayList<Pair<String, JSONObject>>()

        bridge.rpcResponder = { sent ->
            val params = JSONObject(sent.paramsJson)
            seenRpcs.add(sent.method to params)
            when (sent.method) {
                "create_attachment_upload_url" -> true to JSONObject().put(
                    "attachmentUpload",
                    JSONObject().put("attachmentId", "att-host-99").put("relativeUrl", "/api/attachments/upload/tok-upload-99"),
                ).toString()
                LiveGoatCoreClient.METHOD_START_THREAD -> true to JSONObject().put("threadId", "thr-created-1").toString()
                else -> true to "{}"
            }
        }

        val fakeBytes = byteArrayOf(1, 2, 3, 4, 5, 6, 7, 8)
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            penHttpExecute = { req, body ->
                uploadedHttpPaths.add(req.optString("path"))
                val payload = body ?: req.optString("sourcePath").takeIf { it.isNotBlank() }?.let { java.io.File(it).readBytes() }
                if (payload != null) uploadedPayloads.add(payload)
                JSONObject().put("status", 200).put(
                    "body",
                    JSONObject()
                        .put("id", "att-host-99").put("type", "image").put("name", "shot.png")
                        .put("mimeType", "image/png").put("sizeBytes", fakeBytes.size)
                        .put("blob", JSONObject().put("path", "blobs/att-host-99.png").put("sizeBytes", fakeBytes.size))
                        .toString(),
                )
            },
            openAttachmentStream = { uri ->
                if (uri.toString() == "content://picker/shot.png") ByteArrayInputStream(fakeBytes) else null
            },
        )
        runCurrent()
        val socketId = bridge.openedManagedSockets.first().second.socketId
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-1", socketId = socketId, connected = true, revision = 1L,
            ),
        )
        runCurrent()

        val pickedAttachment = ComposerAttachment(
            id = "local-picker-1", name = "shot.png", sizeLabel = "8 B",
            kind = AttachmentKind.IMAGE, mimeType = "image/png", sizeBytes = null,
            uriString = "content://picker/shot.png",
        )

        // 1. startNewTask uploads local attachment instead of dropping it
        val startResult = client.startNewTask(
            NewTaskStartRequest(
                environmentId = "env-1", projectId = "proj-1", workspaceRoot = "/repo",
                workspaceMode = NewTaskWorkspaceMode.LOCAL, branch = null, worktreePath = null,
                startFromOrigin = false, text = "Check screenshot",
                attachments = listOf(pickedAttachment), selection = ComposerSelection(), requestId = "req-start-1",
            ),
        )
        assertTrue("startNewTask should succeed, got $startResult", startResult is CoreValueResult.Success)
        assertEquals(listOf("/api/attachments/upload/tok-upload-99"), uploadedHttpPaths.toList())
        assertTrue(fakeBytes.contentEquals(uploadedPayloads.first()))

        val signRpc = seenRpcs.firstOrNull { it.first == "create_attachment_upload_url" }
        assertNotNull("create_attachment_upload_url must be invoked", signRpc)
        assertFalse("New-task unbound draft upload must omit empty threadId", signRpc!!.second.has("threadId"))

        val startRpc = seenRpcs.last { it.first == LiveGoatCoreClient.METHOD_START_THREAD }
        val sentAttachments = startRpc.second.optJSONArray("attachments")
        assertNotNull("start_thread must carry uploaded attachments", sentAttachments)
        assertEquals(1, sentAttachments!!.length())
        assertEquals("att-host-99", sentAttachments.getJSONObject(0).getString("id"))
        assertEquals("blobs/att-host-99.png", sentAttachments.getJSONObject(0).getJSONObject("blob").getString("path"))

        // 2. prepareFleetStartAttachments uploads local attachments to transportEnvironmentId
        uploadedHttpPaths.clear()
        val fleetPrep = client.prepareFleetStartAttachments("env-1", "req-fleet-1", listOf(pickedAttachment))
        assertTrue("prepareFleetStartAttachments must succeed, got $fleetPrep", fleetPrep is CoreValueResult.Success)
        val uploadedList = (fleetPrep as CoreValueResult.Success).value
        assertEquals(1, uploadedList.size)
        assertEquals("att-host-99", uploadedList.first().attachmentId)
        val refJson = JSONObject(uploadedList.first().reference)
        assertEquals("att-host-99", refJson.getString("id"))
        assertEquals("image", refJson.getString("type"))
        assertEquals("blobs/att-host-99.png", refJson.getJSONObject("blob").getString("path"))
        assertEquals(listOf("/api/attachments/upload/tok-upload-99"), uploadedHttpPaths.toList())

        // 3. Negative case: disconnected host fails closed instead of silently dropping attachment
        client.disconnectHost("env-1")
        runCurrent()
        val offlineStart = client.startNewTask(
            NewTaskStartRequest(
                environmentId = "env-1", projectId = "proj-1", workspaceRoot = "/repo",
                workspaceMode = NewTaskWorkspaceMode.LOCAL, branch = null, worktreePath = null,
                startFromOrigin = false, text = "Offline with file",
                attachments = listOf(pickedAttachment), selection = ComposerSelection(), requestId = "req-start-offline",
            ),
        )
        assertTrue("Offline startNewTask with local attachment must fail closed", offlineStart is CoreValueResult.Failure)
    }

    // ---- P0-3: JSONObject.optString literal "null" on JSONObject.NULL ----

    @Test
    fun p0_3_jsonNullDoesNotProduceLiteralNullStringsInFramesAuthAndMedia() = runTest {
        val ws = MutableStateFlow(emptyWorkspace())
        val frames = LiveGoatCoreClientFrames(
            workspaceFlow = ws,
            threadFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>(),
            streamingDeltaFlows = ConcurrentHashMap(),
            latestSeqByThread = ConcurrentHashMap(),
            defaultThreadSnapshot = { error("unused") },
            isConnected = { true },
            clockMs = { 1_000L },
        )
        val helloWithNulls = JSONObject()
            .put("type", "phone_hello")
            .put("environmentId", JSONObject.NULL)
            .put("label", JSONObject.NULL)
            .put("phoneId", JSONObject.NULL)
            .put(
                "push",
                JSONObject()
                    .put("baseUrl", JSONObject.NULL)
                    .put("accountId", JSONObject.NULL)
                    .put("entitlement", JSONObject.NULL),
            ).toString()
        frames.handleInboundFrame("env-1", "sock-1", helloWithNulls)
        assertNull("phoneId must be null when phone_hello has JSON null", frames.phoneIdFor("env-1"))
        assertNull("pushTarget must not be recorded when baseUrl/accountId are JSON null", frames.pushTargetFor("env-1"))
        assertNotEquals("null", ws.value.activeEnvironmentName)

        val secretStore = InMemorySecretStore()
        val signer = AndroidDpopSigner(secretStore)
        val config = FfiCloudAuthConfig(vaultNamespace = "goat.b9.p03")
        secretStore.putString(
            RustCloudAuthManagerAdapter.vaultTokensKey(config.vaultNamespace),
            JSONObject()
                .put("v", 1).put("accountId", "acct-null-safe").put("accessToken", "access-tok-valid")
                .put("refreshToken", JSONObject.NULL).put("expiresAtMs", 9_000_000L)
                .put("dpopThumbprint", JSONObject.NULL).toString(),
        )
        val mgr = RustCloudAuthManagerAdapter.open(AndroidSecretStoreBridge(secretStore), signer, config)
        val restored = mgr.restoreSession(nowMs = 1_000_000L)
        assertNotNull("restoreSession must accept JSONObject.NULL for optional fields", restored)
        assertEquals("acct-null-safe", restored!!.accountId)
        assertEquals(FfiCloudSessionState.AUTHENTICATED, restored.state)

        val mediaHost = PersistedPairedHost(
            environmentId = "env-1", label = "Mac", nodeId = "node-1", remoteNoisePubB64 = "pub",
            deviceId = "dev-1", relays = listOf("https://relay.example.test"), direct = emptyList(),
            routeKind = ConnectionRouteKind.PEN_RELAY,
        )
        val mediaJson = JSONObject()
            .put("total", 1).put("nextCursor", JSONObject.NULL)
            .put(
                "items",
                JSONArray().put(
                    JSONObject()
                        .put("id", "item-1").put("kind", "image").put("operation", "generate_image")
                        .put("prompt", "sunset").put("provider", "google").put("model", "imagen-4")
                        .put("aspectRatio", JSONObject.NULL).put("width", JSONObject.NULL)
                        .put("height", JSONObject.NULL).put("durationMs", JSONObject.NULL)
                        .put("createdAtMs", 1234L).put("fileName", "sunset.png").put("mimeType", "image/png")
                        .put("inputPath", JSONObject.NULL).put("url", JSONObject.NULL)
                        .put("thumbUrl", JSONObject.NULL).put("saved", false)
                        .put("sourceItemId", JSONObject.NULL).put("urlsExpireAtMs", JSONObject.NULL),
                ),
            ).toString()
        val penHttp = LivePenHttp(
            channel = PenChannel.DEV,
            hostFor = { mediaHost },
            identityFor = { PenPhoneIdentityRecord("node-phone", "p", "s", "k") },
            socketFor = { "sock-1" },
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            execute = { req, _ ->
                File(req.getString("sinkPath")).writeText(mediaJson)
                JSONObject().put("status", 200)
            },
        )
        val pageRes = LiveMediaHostCalls(penHttp).fetchMediaLibrary("env-1", MediaLibraryQuery())
        assertTrue("fetchMediaLibrary should succeed, got $pageRes", pageRes is CoreValueResult.Success)
        val page = (pageRes as CoreValueResult.Success).value
        assertNull("nextCursor must be null on JSONObject.NULL", page.nextCursor)
        val item = page.items.single()
        assertNull(item.aspectRatio)
        assertNull(item.url)
        assertNull(item.thumbUrl)
        assertNull(item.sourceItemId)
        assertNull(item.width)
        assertNull(item.height)
        assertNull(item.durationMs)
        assertNull(item.urlsExpireAtMs)
        assertEquals("", item.inputPath)
    }

    // ---- P0-4: Live artifact_updated / artifact_changed dropped ----

    @Test
    fun p0_4_artifactUpdatedAndChangedFramesRouteToLiveInvalidationStream() {
        assertTrue("artifact_updated" in LiveGoatCoreClientFrames.HANDLED_FRAME_TYPES)
        assertTrue("artifact_changed" in LiveGoatCoreClientFrames.HANDLED_FRAME_TYPES)

        val frames = LiveGoatCoreClientFrames(
            workspaceFlow = MutableStateFlow(emptyWorkspace()),
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            latestSeqByThread = ConcurrentHashMap(),
            defaultThreadSnapshot = { error("unused") },
            isConnected = { true },
            clockMs = { 2_000L },
        )
        val artifactObj = JSONObject()
            .put("artifactId", "art-live-1").put("title", "Architecture Spec").put("kind", "markdown")
            .put("latestVersion", 2).put("latestVersionId", "v2")
            .put("createdAtMs", 1_000L).put("updatedAtMs", 2_000L).put("starred", true)

        val updatedFrame = JSONObject()
            .put("type", "artifact_updated").put("subId", "sub-art-1").put("deleted", false)
            .put("artifact", artifactObj).toString()
        assertEquals("artifact_updated", frames.handleInboundFrame("env-art", "sock-1", updatedFrame))
        assertEquals(1L, ArtifactInvalidationEpochStore.currentEpoch("env-art"))
        val ev1 = ArtifactInvalidationEpochStore.lastEvents.value["env-art"]!!
        assertEquals("art-live-1", ev1.artifact.artifactId)
        assertEquals(2, ev1.artifact.latestVersion)
        assertFalse(ev1.deleted)

        val changedDeletedFrame = JSONObject()
            .put("type", "artifact_changed").put("deleted", true).put("artifact", artifactObj).toString()
        assertEquals("artifact_changed", frames.handleInboundFrame("env-art", "sock-1", changedDeletedFrame))
        assertEquals(2L, ArtifactInvalidationEpochStore.currentEpoch("env-art"))
        assertTrue(ArtifactInvalidationEpochStore.lastEvents.value["env-art"]!!.deleted)
    }

    // ---- P0-5: Sync FFI on JNA callback thread ----

    @Test
    fun p0_5_livePenHttpOffloadsUnregisterOffJnaCallbackThread() {
        val src = File(locateMainJavaRoot(), "core/ffi/LivePenHttp.kt").readText()
        assertFalse(
            "LivePenHttp.kt must not invoke onCanceledLateUrl synchronously inside PenHttpCompletion.onSuccess",
            src.contains("runCatching { onCanceledLateUrl(rawUrl) }"),
        )
        assertTrue(src.contains("private class PenMediaService") && src.contains("ioDispatcher"))

        val workerExec = Executors.newSingleThreadExecutor { r -> Thread(r, "pen-proxy-async-worker") }
        val asyncScope = CoroutineScope(SupervisorJob() + workerExec.asCoroutineDispatcher())
        try {
            // Path A: cancelled during resume (onCancel fires while JNA callback thread is on stack)
            val pathAStarted = CountDownLatch(1)
            val pathARelease = CountDownLatch(1)
            val pathAThread = AtomicReference<String?>()
            val pathAUrl = AtomicReference<String?>()
            val jnaDoneA = CountDownLatch(1)
            Thread({
                handlePenProxyCompletionSuccess(
                    rawResultJson = JSONObject().put("url", "http://127.0.0.1:41901/m/a").toString(),
                    finished = AtomicBoolean(false),
                    asyncScope = asyncScope,
                    onResume = { _, onCancel -> onCancel() },
                    onMalformed = { error("unexpected malformed") },
                    onCanceledLateUrl = { url ->
                        pathAThread.set(Thread.currentThread().name)
                        pathAUrl.set(url)
                        pathAStarted.countDown()
                        pathARelease.await(5, TimeUnit.SECONDS)
                    },
                )
                jnaDoneA.countDown()
            }, "jna-callback-test-thread").start()

            assertTrue("JNA callback thread must return immediately", jnaDoneA.await(5, TimeUnit.SECONDS))
            assertTrue("Async worker must execute Path A cleanup", pathAStarted.await(5, TimeUnit.SECONDS))
            pathARelease.countDown()
            assertTrue(pathAThread.get().orEmpty().startsWith("pen-proxy-async-worker"))
            assertEquals("http://127.0.0.1:41901/m/a", pathAUrl.get())

            // Path B: already cancelled before onSuccess (finished == true)
            val pathBDone = CountDownLatch(1)
            val pathBThread = AtomicReference<String?>()
            val pathBUrl = AtomicReference<String?>()
            Thread({
                handlePenProxyCompletionSuccess(
                    rawResultJson = JSONObject().put("url", "http://127.0.0.1:41902/m/b").toString(),
                    finished = AtomicBoolean(true),
                    asyncScope = asyncScope,
                    onResume = { _, _ -> error("unexpected resume") },
                    onMalformed = { error("unexpected malformed") },
                    onCanceledLateUrl = { url ->
                        pathBThread.set(Thread.currentThread().name)
                        pathBUrl.set(url)
                        pathBDone.countDown()
                    },
                )
            }, "jna-callback-test-thread").start()
            assertTrue(pathBDone.await(5, TimeUnit.SECONDS))
            assertTrue(pathBThread.get().orEmpty().startsWith("pen-proxy-async-worker"))
            assertEquals("http://127.0.0.1:41902/m/b", pathBUrl.get())

            // Path C: JSONObject.NULL url is treated as malformed
            val malformed = AtomicBoolean(false)
            handlePenProxyCompletionSuccess(
                rawResultJson = JSONObject().put("url", JSONObject.NULL).toString(),
                finished = AtomicBoolean(false),
                asyncScope = asyncScope,
                onResume = { _, _ -> error("JSON null url must not resume") },
                onMalformed = { malformed.set(true) },
                onCanceledLateUrl = { error("JSON null url must not unregister") },
            )
            assertTrue(malformed.get())

            // Path D: direct unregister dispatch runs off caller/JNA thread
            val directDone = CountDownLatch(1)
            val directThread = AtomicReference<String?>()
            Thread({
                dispatchPenProxyUnregisterAsync(asyncScope) {
                    directThread.set(Thread.currentThread().name)
                    directDone.countDown()
                }
            }, "jna-callback-test-thread").start()
            assertTrue(directDone.await(5, TimeUnit.SECONDS))
            assertTrue(directThread.get().orEmpty().startsWith("pen-proxy-async-worker"))
        } finally {
            asyncScope.cancel()
            workerExec.shutdownNow()
        }
    }

    // ---- P0-9: Avoid Frame-0 blocking SharedPreferences read in CutoverGatedGoatCoreClient ----

    @Test
    fun p0_9_cutoverGatedClientDoesNotBlockFrame0WithSynchronousPreferencesLoad() = runTest {
        val loadCount = AtomicInteger(0)
        val savedPrefs = AppPreferences(
            themeMode = AppThemeMode.DARK, themeId = "ember",
            lightThemeId = "grove", darkThemeId = "ember",
            notificationPrivacy = NotificationPrivacyMode.FULL,
        )
        var currentStored = savedPrefs
        val trackingStore = object : AppPreferencesStore {
            override fun load(): AppPreferences { loadCount.incrementAndGet(); return currentStored }
            override fun save(preferences: AppPreferences) { currentStored = preferences }
        }
        val dispatcher = StandardTestDispatcher(testScheduler)
        val scope = CoroutineScope(SupervisorJob() + dispatcher)
        try {
            val gated = CutoverGatedGoatCoreClient(
                penChannel = PenChannel.DEV,
                cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Pending),
                underlyingProvider = { UnboundGoatCoreClient(preferencesStore = trackingStore) },
                scope = scope,
                ioDispatcher = dispatcher,
                preferencesStore = trackingStore,
            )
            assertEquals("Frame 0 must not call preferencesStore.load() synchronously", 0, loadCount.get())
            assertEquals(AppPreferences(), gated.preferences.value)

            testScheduler.advanceUntilIdle()
            assertEquals(1, loadCount.get())
            assertEquals(savedPrefs, gated.preferences.value)
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun p0_9_cutoverGatedClientPreservesSiblingPrefsWhenUpdatedBeforeHydration() = runTest {
        var stored = AppPreferences(
            themeMode = AppThemeMode.DARK, lightThemeId = "grove",
            darkThemeId = "ember", notificationPrivacy = NotificationPrivacyMode.FULL,
        )
        val store = object : AppPreferencesStore {
            override fun load(): AppPreferences = stored
            override fun save(preferences: AppPreferences) { stored = preferences }
        }
        val dispatcher = StandardTestDispatcher(testScheduler)
        val scope = CoroutineScope(SupervisorJob() + dispatcher)
        try {
            val gated = CutoverGatedGoatCoreClient(
                penChannel = PenChannel.DEV,
                cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Pending),
                underlyingProvider = { UnboundGoatCoreClient(preferencesStore = store) },
                scope = scope,
                ioDispatcher = dispatcher,
                preferencesStore = store,
            )
            gated.updateAppTheme(AppThemeMode.LIGHT)
            testScheduler.advanceUntilIdle()
            assertEquals(AppThemeMode.LIGHT, stored.themeMode)
            assertEquals("grove", stored.lightThemeId)
            assertEquals("ember", stored.darkThemeId)
            assertEquals(NotificationPrivacyMode.FULL, stored.notificationPrivacy)
            assertEquals(stored, gated.preferences.value)
        } finally {
            scope.cancel()
        }
    }

    // ---- P1: onNetworkAvailable must not cancel active healthy pending dials ----

    @Test
    fun p1_onNetworkAvailableDoesNotCancelActiveHealthyPendingDial() = runTest {
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = pairedHostStore("env-1"),
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
        )
        runCurrent()

        assertEquals(1, bridge.openedManagedSockets.size)
        val initialSocketId = bridge.openedManagedSockets.first().second.socketId

        client.onNetworkAvailable()
        runCurrent()
        assertEquals("onNetworkAvailable must not supersede an active healthy pending dial", 1, bridge.openedManagedSockets.size)
        assertFalse(bridge.closedSocketIds.any { it.first == initialSocketId })

        // Once the pending dial closes, onNetworkAvailable retries the now-offline host immediately
        bridge.emitCloseDetail("env-1", initialSocketId, 1006, "network_drop", null)
        runCurrent()
        client.onNetworkAvailable()
        runCurrent()
        assertEquals(2, bridge.openedManagedSockets.size)

        // TOCTOU dialLock guard: if a host becomes pending before dialLock is acquired, do not supersede
        val dialHost = PersistedPairedHost("env-race", "Mac", "node-r", "pub", "dev", emptyList(), emptyList(), ConnectionRouteKind.PEN_RELAY)
        var pending = false
        var lockFlipArmed = true
        var raceDials = 0
        val lock = Any()
        val unitScope = CoroutineScope(SupervisorJob() + UnconfinedTestDispatcher(testScheduler))
        try {
            val reconnect = LiveGoatCoreClientReconnect(
                scope = unitScope,
                hostLookup = { dialHost },
                allHostsProvider = { listOf(dialHost) },
                isConnected = { false },
                hasPendingSocket = { pending },
                reconnectHost = { raceDials++ },
                dialLock = {
                    if (lockFlipArmed) { lockFlipArmed = false; pending = true }
                    lock
                },
            )
            reconnect.retryOfflineHostsImmediately("network", supersedePending = false)
            assertEquals("Host becoming pending before dialLock must not be superseded", 0, raceDials)
        } finally {
            unitScope.cancel()
        }
    }
}
