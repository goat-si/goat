package si.goat.mobile

import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.push.GoatFcmMessagingService
import si.goat.mobile.core.push.PlatformFirebaseTokenProvider
import si.goat.mobile.core.push.GoatPushMessageHandler
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.push.PhoneAlertPoster
import si.goat.mobile.core.push.PushRegistrationClient
import si.goat.mobile.core.push.PushRegistrationState
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.library.projects.IncomingShareIntentInbox
import si.goat.mobile.core.i18n.AndroidSettingsAppLocaleStore
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.threads.detail.detectActiveComposerTrigger
import si.goat.mobile.features.threads.list.ThreadsTabFilter
import si.goat.mobile.navigation.WorkspaceTabViewModelsHolder
import java.util.concurrent.atomic.AtomicInteger
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.app.MainActivity

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AndroidTF5AShellPushResilienceTest {

    @Before
    fun setUp() {
        IncomingShareIntentInbox.clear()
    }

    // ---- AND-P0-2: GoatNativeApplication init failure MUST be retryable ----

    @Test
    fun and_p0_2_applicationTransientCoreInitFailureIsRetryableAndRecovers() {
        val app = RuntimeEnvironment.getApplication() as GoatNativeApplication
        val bridge = FakeNativeClientBridge()
        val attempts = AtomicInteger(0)
        val expectedClient = LiveGoatCoreClient(PenChannel.RELEASE, bridge)
        app.liveClientOpenerForTest = {
            if (attempts.incrementAndGet() == 1) {
                throw IllegalStateException("Transient keystore lock")
            }
            expectedClient
        }
        try {
            val first = app.resolveOrOpenLiveCoreClient()
            assertNull("First transient init attempt should return null", first)
            assertTrue(app.lastCoreStartupStatus.contains("IllegalStateException"))

            val second = app.resolveOrOpenLiveCoreClient()
            assertSame("Second retry attempt MUST recover and return LiveGoatCoreClient", expectedClient, second)
            assertEquals(2, attempts.get())
        } finally {
            app.liveClientOpenerForTest = null
        }
    }

    // ---- P0-16 / S4-01 / S4-07 / S10-12: Manifest registrations, FCM token sync, push deep-link & channels ----

    @Test
    fun p0_16_and_s4_01_manifestDeclaresFcmServiceShareIntentsAndLocalesConfig() {
        val ctx = RuntimeEnvironment.getApplication()
        val pm = ctx.packageManager

        val fcmIntent = Intent("com.google.firebase.MESSAGING_EVENT").setPackage(ctx.packageName)
        val services = pm.queryIntentServices(fcmIntent, 0)
        // AS-01: a build without Firebase cannot receive a push, so its manifest must not say it can.
        assertEquals(
            "The messaging service is on exactly when the build links Firebase",
            PlatformFirebaseTokenProvider.IS_FIREBASE_COMPILED,
            services.any { it.serviceInfo.name == GoatFcmMessagingService::class.java.name },
        )

        val sendText = Intent(Intent.ACTION_SEND).setType("text/plain").setPackage(ctx.packageName)
        val sendActivities = pm.queryIntentActivities(sendText, 0)
        assertTrue(
            "AndroidManifest must register ACTION_SEND on MainActivity",
            sendActivities.any { it.activityInfo.name == MainActivity::class.java.name },
        )

        val sendMulti = Intent(Intent.ACTION_SEND_MULTIPLE).setType("image/*").setPackage(ctx.packageName)
        val multiActivities = pm.queryIntentActivities(sendMulti, 0)
        assertTrue(
            "AndroidManifest must register ACTION_SEND_MULTIPLE on MainActivity",
            multiActivities.any { it.activityInfo.name == MainActivity::class.java.name },
        )

        val localesXmlId = ctx.resources.getIdentifier("locales_config", "xml", ctx.packageName)
        assertTrue("res/xml/locales_config.xml must exist", localesXmlId != 0)
    }

    @Test
    fun p0_16_and_s4_07_fcmNewTokenSyncsAndNotificationChannelsCreateBotsGroup() = runTest {
        val ctx = RuntimeEnvironment.getApplication()
        PhoneAlertPoster.ensureNotificationChannels(ctx)
        val nm = ctx.getSystemService(NotificationManager::class.java)!!
        assertTrue(
            "goat_bots channel group must be created",
            nm.notificationChannelGroups.any { it.id == PhoneAlertPoster.GROUP_BOTS },
        )
        assertNotNull(nm.getNotificationChannel(PhoneAlertPoster.CHANNEL_NEEDS_YOU))
        assertNotNull(nm.getNotificationChannel(PhoneAlertPoster.CHANNEL_BOT_REPLIES))
        assertNotNull(nm.getNotificationChannel(PhoneAlertPoster.CHANNEL_TURN_UPDATES))

        val registeredTokens = mutableListOf<String>()
        val fakePushClient = object : PushRegistrationClient {
            override val pushRegistrationState = MutableStateFlow(PushRegistrationState())
            override suspend fun registerFcmPushToken(token: String, environmentId: String?): CoreActionResult {
                registeredTokens.add(token)
                return CoreActionResult.Accepted
            }
            override suspend fun unregisterFcmPushToken(environmentId: String?): CoreActionResult =
                CoreActionResult.Accepted
        }
        GoatPushMessageHandler.onNewToken(ctx, "fcm-tok-abc123", clientOverride = fakePushClient)
        assertEquals("fcm-tok-abc123", GoatPushMessageHandler.readPersistedToken(ctx))

        val botDeepLink = GoatPushMessageHandler.extractDeepLinkFromPushExtras(
            Bundle().apply {
                putString("kind", "bot_reply")
                putString("environmentId", "env-1")
                putString("botId", "goat")
            },
        )
        assertEquals("${BuildConfig.APP_SCHEME}://bot?botId=goat&rosterEnvironmentId=env-1", botDeepLink)

        val threadDeepLink = GoatPushMessageHandler.extractDeepLinkFromPushExtras(
            Bundle().apply {
                putString("kind", "needs_you")
                putString("environmentId", "env-1")
                putString("threadId", "thr-77")
            },
        )
        assertEquals("${BuildConfig.APP_SCHEME}://threads/env-1/thr-77", threadDeepLink)

        // P1-4: Delimiter-containing raw threadIds (e.g. `slack::C123::ts`) must NOT be mangled
        val delimiterDeepLink = GoatPushMessageHandler.extractDeepLinkFromPushExtras(
            Bundle().apply {
                putString("kind", "needs_you")
                putString("environmentId", "env-1")
                putString("threadId", "slack::C123::ts")
            },
        )
        assertEquals("${BuildConfig.APP_SCHEME}://threads/env-1/slack%3A%3AC123%3A%3Ats", delimiterDeepLink)

        val dismissLink = GoatPushMessageHandler.extractDeepLinkFromPushExtras(
            Bundle().apply {
                putString("kind", "dismiss")
                putString("environmentId", "env-1")
                putString("threadId", "thr-77")
            },
        )
        assertNull("Silent dismiss payload must not produce a navigation link", dismissLink)
    }

    // ---- S1-03: Incoming share ACTION_SEND / ACTION_SEND_MULTIPLE merges into LiveGoatCoreClient ----

    @Test
    fun s1_03_incomingShareIntentsIngestAndMergeIntoClient() = runTest {
        val ctx = RuntimeEnvironment.getApplication()
        val intent = Intent(Intent.ACTION_SEND).apply {
            type = "text/plain"
            putExtra(Intent.EXTRA_SUBJECT, "Bug report")
            putExtra(Intent.EXTRA_TEXT, "Steps to reproduce")
        }
        val ingested = IncomingShareIntentInbox.ingestIntent(ctx, intent, nowMs = 1234L)
        assertNotNull(ingested)
        assertEquals("Bug report\nSteps to reproduce", ingested!!.text)

        val multiIntent = Intent(Intent.ACTION_SEND_MULTIPLE).apply {
            type = "image/png"
            putParcelableArrayListExtra(
                Intent.EXTRA_STREAM,
                arrayListOf(
                    Uri.parse("content://com.android.providers.media.documents/1.png"),
                    Uri.parse("content://com.android.providers.media.documents/2.png"),
                    // P1-2 Security: file:// and self FileProvider URIs MUST be rejected
                    Uri.parse("file:///data/user/0/${ctx.packageName}/databases/shell-store.sqlite"),
                    Uri.parse("content://${ctx.packageName}.fileprovider/internal/secrets.db"),
                ),
            )
        }
        val ingestedMulti = IncomingShareIntentInbox.ingestIntent(ctx, multiIntent, nowMs = 1235L)
        assertNotNull(ingestedMulti)
        assertEquals(
            "Only external content:// URIs may be ingested; file:// and self FileProvider must be rejected",
            2,
            ingestedMulti!!.attachments.size,
        )
        assertTrue(ingestedMulti.attachments.all { it.uri.startsWith("content://com.android.providers.media.documents/") })

        val client = LiveGoatCoreClient(PenChannel.RELEASE, FakeNativeClientBridge(), ioDispatcher = UnconfinedTestDispatcher(testScheduler))
        val loaded = client.loadPendingIncomingShares(ingestNative = true)
        assertTrue(loaded is CoreValueResult.Success)
        assertEquals(2, (loaded as CoreValueResult.Success).value.size)

        client.consumeIncomingShare(ingested.id)
        val afterConsume = client.loadPendingIncomingShares(ingestNative = true) as CoreValueResult.Success
        assertEquals(1, afterConsume.value.size)
    }

    // ---- S1-02: WorkspaceTabViewModelsHolder shares FleetSelectionStore & ThreadsTabFilterState with ThreadsViewModel ----

    @Test
    fun s1_02_workspaceHolderSharesFleetAndPersistentFiltersWithThreadsViewModel() = runTest {
        val storage = InMemoryFleetKeyValueStore()
        val sharedFleet = FleetSelectionStore(storage)
        val client = LiveGoatCoreClient(PenChannel.RELEASE, FakeNativeClientBridge(), ioDispatcher = UnconfinedTestDispatcher(testScheduler))
        val holder = WorkspaceTabViewModelsHolder()
        val nav = holder.navigator(GoatNavigationState(), client, demo = false)
        val cutover = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        val models = holder.models(client, cutover, false, nav, storage, sharedFleet)

        val threadsVm = models.threads
        threadsVm.selectMachine("env-shared-machine")
        assertEquals("env-shared-machine", sharedFleet.state.selectedMachineId)

        threadsVm.toggleTerminals()
        assertEquals(ThreadsTabFilter.TERMINALS, holder.threadsTabFilterState.current)
    }

    // ---- S2-04 / S2-05 / S2-09: Slash /fork /clear /side, extended thread RPCs, and @/$/# triggers ----

    @Test
    fun s2_04_s2_05_s2_09_extendedThreadActionsAndComposerTriggersWorkEndToEnd() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "fork_thread" -> true to JSONObject().put("threadId", "thr-forked-1").toString()
                "create_side_chat" -> true to JSONObject().put("threadId", "thr-side-1").toString()
                "pre_compact_fork" -> true to JSONObject().put("threadId", "thr-prefork-1").toString()
                "workspace_search_entries" -> true to JSONObject()
                    .put(
                        "entries",
                        org.json.JSONArray().put(
                            JSONObject().put("path", "src/app/MainActivity.kt").put("score", 1.0),
                        ),
                    )
                    .toString()
                else -> true to "{}"
            }
        }
        val client = LiveGoatCoreClient(PenChannel.RELEASE, bridge, ioDispatcher = dispatcher)
        val envId = "env-ext-1"
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = envId,
                socketId = "sock-$envId",
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        val scoped = HostScopedThreadId.format(envId, "thr-main-1")
        val workerScoped = HostScopedThreadId.format(envId, "thr-worker-1")

        // S2-09 / P1-1 extended RPCs strictly matching Rust ClientFrame schemas
        assertEquals(CoreActionResult.Accepted, client.clearThreadSession(scoped))
        assertEquals(CoreActionResult.Accepted, client.rewindThreadBranch(scoped, targetRunId = "run-15", newText = "retry this"))
        assertEquals(CoreActionResult.Accepted, client.switchThreadBranch(scoped, targetRunId = "run-12"))
        assertEquals(
            CoreActionResult.Accepted,
            client.sendChatApproval(
                threadId = scoped,
                text = "yes",
                binding = si.goat.mobile.features.threads.ChatApprovalBinding(
                    requestId = "req-chat-1",
                    approvalContentHash = "sha256-abc",
                    cardRevision = 7L,
                    expiresAtMs = 1_900_000_000_000L,
                ),
            ),
        )
        assertEquals(CoreActionResult.Accepted, client.stopStalledWork(workerScoped, runId = "run-1", lastActivityAt = "2026-12-20T00:00:00Z"))
        assertEquals(CoreActionResult.Accepted, client.waitOnStalledWork(workerScoped, runId = "run-1", lastActivityAt = "2026-12-20T00:00:00Z"))
        assertEquals(CoreActionResult.Accepted, client.promoteQueuedToSteer(scoped, "inp-q1"))
        val (sideRes, sideId) = client.createSideChat(scoped, "Quick question")
        assertEquals(CoreActionResult.Accepted, sideRes)
        assertEquals(HostScopedThreadId.format(envId, "thr-side-1"), sideId)

        val byMethod = bridge.sentRpcs.associateBy { it.method }
        val rewindParams = JSONObject(byMethod.getValue("rewind_branch").paramsJson)
        assertEquals("run-15", rewindParams.getString("targetRunId"))
        assertFalse("rewind_branch must NOT send invalid toSeq", rewindParams.has("toSeq"))

        val switchParams = JSONObject(byMethod.getValue("switch_branch").paramsJson)
        assertEquals("run-12", switchParams.getString("targetRunId"))
        assertFalse("switch_branch must NOT send invalid branchId", switchParams.has("branchId"))

        val chatApprovalParams = JSONObject(byMethod.getValue("send_chat_approval").paramsJson)
        assertEquals("yes", chatApprovalParams.getString("text"))
        assertEquals("req-chat-1", chatApprovalParams.getJSONObject("chatApprovalBinding").getString("requestId"))
        assertEquals("sha256-abc", chatApprovalParams.getJSONObject("chatApprovalBinding").getString("approvalContentHash"))

        val stallStopParams = JSONObject(byMethod.getValue("work_stall_stop").paramsJson)
        assertEquals("thr-worker-1", stallStopParams.getString("threadId"))
        assertEquals("run-1", stallStopParams.getString("runId"))
        assertEquals("2026-12-20T00:00:00Z", stallStopParams.getString("lastActivityAt"))
        assertFalse("work_stall_stop must NOT send workerThreadId", stallStopParams.has("workerThreadId"))

        val stallWaitParams = JSONObject(byMethod.getValue("work_stall_wait").paramsJson)
        assertEquals("thr-worker-1", stallWaitParams.getString("threadId"))
        assertEquals("run-1", stallWaitParams.getString("runId"))
        assertEquals("2026-12-20T00:00:00Z", stallWaitParams.getString("lastActivityAt"))
        assertFalse("work_stall_wait must NOT send workerThreadId", stallWaitParams.has("workerThreadId"))

        // S2-04 ThreadViewModel /side + S2-05 trigger detection + P1-6 live @mention reactivity
        assertEquals(SuggestionTrigger.MENTION, detectActiveComposerTrigger("check @src")?.trigger)
        assertEquals(SuggestionTrigger.SLASH, detectActiveComposerTrigger("/fork")?.trigger)
        assertEquals(SuggestionTrigger.SKILL, detectActiveComposerTrigger("run \$goat2")?.trigger)
        assertEquals(SuggestionTrigger.PULL_REQUEST, detectActiveComposerTrigger("see #123")?.trigger)

        val vm = ThreadViewModel(scoped, client, backgroundScope)
        val collectJob = launch(dispatcher) { vm.uiState.collect { } }
        vm.updateDraftText("check @Main")
        advanceUntilIdle()
        assertTrue(
            "P1-6: live @mention searchFiles result must re-emit ThreadViewModel.uiState",
            vm.uiState.value.autocompleteSuggestions.any { it.id == "file:src/app/MainActivity.kt" },
        )
        collectJob.cancel()

        var openedSide: String? = null
        vm.prepareSideChat(onOpenThread = { openedSide = it })
        runCurrent()
        assertEquals(HostScopedThreadId.format(envId, "thr-side-1"), openedSide)
    }

    // ---- S10-07: < API 33 locale wrapping in MainActivity ----

    @Test
    fun s10_07_mainActivityWrapLegacyLocaleContextAppliesStoredLocaleBelowApi33() {
        val ctx = RuntimeEnvironment.getApplication()
        ctx.getSharedPreferences(AndroidSettingsAppLocaleStore.PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putString(AndroidSettingsAppLocaleStore.KEY_LOCALE, "ko")
            .commit()

        val wrappedBelow33 = MainActivity.wrapLegacyLocaleContext(ctx, sdkInt = Build.VERSION_CODES.S)
        assertEquals("ko", wrappedBelow33.resources.configuration.locales[0].language)

        val untouchedApi33 = MainActivity.wrapLegacyLocaleContext(ctx, sdkInt = Build.VERSION_CODES.TIRAMISU)
        assertSame("API 33+ must leave context unchanged for OS LocaleManager", ctx, untouchedApi33)
    }
}
