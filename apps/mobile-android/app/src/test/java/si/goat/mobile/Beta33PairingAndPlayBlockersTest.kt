package si.goat.mobile

import android.app.NotificationManager
import android.app.RemoteInput
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.content.res.XmlResourceParser
import android.os.Bundle
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import java.io.File
import java.util.Locale
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowChoreographer
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.ffi.InboxPhase
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.push.NotificationQuickActionBuilder
import si.goat.mobile.core.push.NotificationReplyActionReceiver
import si.goat.mobile.core.push.NotificationRequestKind
import si.goat.mobile.core.push.PhoneAlertAction
import si.goat.mobile.core.push.PhoneAlertGroups
import si.goat.mobile.core.push.PhoneAlertPoster
import si.goat.mobile.core.push.notificationRequestKind
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.transport.HostDialFailure
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.designsystem.l10n.CopyTranslator
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.inbox.InboxApprovalOption
import si.goat.mobile.features.inbox.InboxQuestion
import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.library.projects.CloudAccount
import si.goat.mobile.features.library.projects.CloudAccountSnapshot
import si.goat.mobile.features.library.projects.CloudAccountStatus
import si.goat.mobile.features.library.projects.GoatAccountCallbacks
import si.goat.mobile.features.library.projects.GoatAccountCard
import si.goat.mobile.features.pairing.flow.ConnectionDiagnosisDetails
import si.goat.mobile.features.pairing.flow.MobileAccountSignInCard
import si.goat.mobile.features.pairing.flow.PairingDialog
import si.goat.mobile.features.pairing.flow.PairingDialogs
import si.goat.mobile.features.pairing.flow.connectionHelpCopy
import si.goat.mobile.features.pairing.pairing.AccountSessionSnapshot
import si.goat.mobile.features.pairing.pairing.HostConnectionFailure
import si.goat.mobile.features.pairing.pairing.diagnoseHostConnection
import si.goat.mobile.features.settings.SettingsAccountPlan
import si.goat.mobile.features.settings.account.AccountPlanBillingCard
import si.goat.mobile.features.threads.AiOutputReport
import si.goat.mobile.features.threads.AiReportReason
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ReportAiOutputSheet
import si.goat.mobile.features.threads.UserInputQuestion
import si.goat.mobile.navigation.AccountMenuRow
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.WorkspaceFleet
import si.goat.mobile.navigation.WorkspaceFleetSheet
import si.goat.mobile.navigation.openAccountMenuRow
import si.goat.mobile.navigation.pairingEntry
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.preview.SettingsSuiteFixtures

/** Android Beta .33, fourth slice: no computer is removed by accident, what Google Play refuses is gone, and no secret goes through a notification. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "ko-rKR-w411dp-h891dp-xhdpi")
class Beta33PairingAndPlayBlockersTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val opened = mutableListOf<String>()
    private lateinit var originalLocale: Locale

    @Before
    fun setUp() {
        originalLocale = Locale.getDefault()
        Locale.setDefault(Locale.KOREA)
        Dispatchers.setMain(UnconfinedTestDispatcher())
        ShadowChoreographer.setPaused(false)
        PhoneAlertGroups.forgetForTests()
    }

    @After
    fun tearDown() {
        NotificationReplyActionReceiver.clearTestOverrides()
        Dispatchers.resetMain()
        Locale.setDefault(originalLocale)
    }

    private fun screen(navigator: GoatNavigator = navigator(), content: @Composable () -> Unit, verify: Beta22TestScreen.() -> Unit) {
        val browser = object : UriHandler { override fun openUri(uri: String) { opened += uri } }
        val shown = Beta22TestScreen {
            CompositionLocalProvider(LocalUriHandler provides browser, LocalGoatNavigator provides navigator) { GoatNativeTheme { content() } }
        }
        try {
            shown.settle()
            shown.verify()
        } finally {
            shown.close()
        }
    }

    private fun appFile(path: String): File =
        listOf(File(path), File("app/$path"), File("apps/mobile-android/app/$path")).firstOrNull { it.exists() } ?: error("Missing $path")

    // ---- Pairing: a saved computer stays ----

    private fun navigator() = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry().apply { register(GoatRouteName.SettingsEnvironmentNew) {} })

    private fun GoatNavigator.pairingIntent(): String? = (stack.last().route as GoatRoute.SettingsPage).also {
        assertEquals(GoatRouteName.SettingsEnvironmentNew, it.page)
    }.params["intent"]

    private val host = HostConnectionSummary("env-a", "Mini", ConnectionRouteKind.entries.first(), "", isActive = true, isOnline = true)

    @Test
    fun everyGeneralPairingButtonAddsAComputerOnceOneIsSaved() {
        navigator().let { openAccountMenuRow(it, AccountMenuRow.PAIR_MACHINE, null, hasSavedMachine = true); assertEquals("add-server", it.pairingIntent()) }
        navigator().let { openAccountMenuRow(it, AccountMenuRow.PAIR_MACHINE, null, hasSavedMachine = false); assertNull(it.pairingIntent()) }
        navigator().let { checkNotNull(pairingEntry(it, hasSavedMachine = true))(); assertEquals("add-server", it.pairingIntent()) }
        navigator().let { checkNotNull(pairingEntry(it))(); assertNull("The page chooses", it.pairingIntent()) }
    }

    @Test
    fun theComputerSheetAddsAComputer() {
        val navigator = navigator()
        val store = FleetSelectionStore(InMemoryFleetKeyValueStore())
        val snapshot = PreviewGoatCoreClient().workspace.value.copy(hosts = listOf(host))
        screen(navigator, { WorkspaceFleetSheet(true, {}, snapshot, WorkspaceFleet(store, store.stateFlow.value), navigator) }) {
            click("기기 연결")
        }
        assertEquals("add-server", navigator.pairingIntent())
    }

    @Test
    fun changeMachineMeansTheComputerInUse() {
        fun storedHub(active: String?): String? {
            val store = object : SecureSecretStore {
                override fun contains(key: String) = getString(key) != null
                override fun remove(key: String) = true
                override fun putString(key: String, value: String) = true
                override fun getString(key: String): String? = when (key) {
                    CutoverPairedMachineStore.KEY_PAIRED_HOSTS ->
                        listOf("a", "b").joinToString(",", "[", "]") { """{"environmentId":"$it","label":"Mac $it","nodeId":"$it","remoteNoisePubB64":"A"}""" }
                    CutoverPairedMachineStore.KEY_ACTIVE_HOST_ID -> active
                    else -> "native"
                }
            }
            val client = LiveGoatCoreClient(
                penChannel = PenChannel.DEV, bridge = FakeNativeClientBridge().apply { rpcResponder = { true to "{}" } }, secretStore = store,
                ioDispatcher = Dispatchers.Unconfined,
            )
            return client.pairingHost.connections.value.also { assertEquals(listOf("a", "b"), it.environments.map { saved -> saved.environmentId }.sorted()) }.storedHubId
        }
        assertEquals("b", storedHub("b"))
        assertEquals("a", storedHub("a"))
    }

    @Test
    fun theQuestionSaysWhatIsDeleted() {
        val answers = mutableListOf<Boolean>()
        val dependents = "Mini is reached only through Studio, so it goes too, with its drafts and unsent messages."
        for (notice in listOf(null, dependents)) {
            screen(content = { PairingDialogs(PairingDialog.RemoveOldHub("Studio", notice), {}, { answers += it }, {}, {}) }) {
                assertTrue("${texts()}", has("Studio을(를) 제거할까요?"))
                val message = texts().single { "보내지 않은 메시지, 작업도 삭제" in it }
                assertEquals(notice != null, "Mini" in message)
                assertFalse(message, "reached" in message)
                click("Studio 유지")
            }
        }
        assertEquals(listOf(false, false), answers)
    }

    // ---- Google Play: no unused foreground service, one live App Link host, private backups ----

    @Test
    fun theAppDeclaresNoForegroundService() {
        val info = context.packageManager.getPackageInfo(context.packageName, PackageManager.GET_PERMISSIONS or PackageManager.GET_SERVICES)
        assertEquals(emptyList<String>(), info.requestedPermissions.orEmpty().filter { "FOREGROUND_SERVICE" in it })
        assertTrue("Dictation still records", "android.permission.RECORD_AUDIO" in info.requestedPermissions.orEmpty())
        assertEquals(emptyList<String>(), info.services.orEmpty().filter { it.foregroundServiceType != 0 }.map { it.name })
        val callers = appFile("src/main/java").walkTopDown().filter { it.extension == "kt" && "startForeground" in it.readText() }.map { it.name }.toList()
        assertEquals(emptyList<String>(), callers)
    }

    @Test
    fun draftsAndThePushTokenStayOnThisPhone() {
        fun excluded(id: Int): List<String> = buildList {
            context.resources.getXml(id).use { xml ->
                while (xml.next() != XmlResourceParser.END_DOCUMENT) {
                    if (xml.eventType == XmlResourceParser.START_TAG && xml.name == "exclude") {
                        add(xml.getAttributeValue(null, "domain") + ":" + xml.getAttributeValue(null, "path"))
                    }
                }
            }
        }
        val old = excluded(R.xml.backup_rules)
        val new = excluded(R.xml.data_extraction_rules)
        for (entry in listOf(
            "sharedpref:goat_new_task_drafts.xml", "sharedpref:goat_outbox_unsent.xml", "sharedpref:goat_fcm_push_state.xml", "file:pull-request-drafts",
        )) {
            assertEquals("$entry before Android 12", 1, old.count { it == entry })
            assertEquals("$entry in the cloud and to a new phone", 2, new.count { it == entry })
        }
    }

    @Test
    fun noPlanNoteSendsThePersonToAPurchase() {
        val signedIn = SettingsSuiteFixtures.snapshot().account.copy(signedIn = true, deletionPending = false, deletionInFlight = false)
        for (plan in SettingsAccountPlan.entries) {
            screen(content = { AccountPlanBillingCard(signedIn.copy(plan = plan)) }) {
                assertTrue("${texts()}", texts().isNotEmpty())
                for (word in listOf("업그레이드", "결제 수단", "영수증", "데스크톱", "웹")) assertFalse("$plan: ${texts()}", texts().any { word in it })
            }
        }
        val resources = appFile("src/main/res").walkTopDown().filter { it.extension == "xml" }.joinToString("\n") { it.readText() }
        for (name in listOf("b23_acct_billing_paid", "b23_acct_billing_free")) assertFalse(name, name in resources)
    }

    // ---- Google Play: reporting what an AI wrote, inside the app ----

    /** Beta33IntegrationTest has the report itself, its retry and the email. */
    @Test
    fun aReportIsSentWithoutLeavingTheApp() {
        var closed = 0
        val sent = mutableListOf<AiOutputReport>()
        screen(content = { ReportAiOutputSheet(null, { closed += 1 }) { sent += it; true } }) {
            assertTrue("${texts()}", has("유해하거나 위험함") && has("이 신고 내용을 GOAT 팀과 공유하는 데 동의해요."))
            click("신고 보내기")
            click("거짓이거나 오해를 일으킴")
            click("신고 보내기")
            assertEquals("A reason and consent come first", emptyList<AiOutputReport>(), sent)
            click("이 신고 내용을 GOAT 팀과 공유하는 데 동의해요.")
            click("신고 보내기")
            assertTrue("${texts()}", has("고마워요. GOAT가 신고를 받았어요."))
            assertEquals(0, closed)
            click("완료")
        }
        assertEquals(1, closed)
        assertEquals(AiReportReason.MISLEADING, sent.single().reason)
        assertEquals("ko-KR", sent.single().locale)
        assertEquals("Nothing opens a browser or a mail app", emptyList<String>(), opened)
    }

    // ---- Notifications: a secret is never typed into one ----

    private class Client(items: List<InboxQueueItem>, private val base: GoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base, InboxQueueClient {
        override val inboxQueue = MutableStateFlow(InboxQueueSnapshot(items))
        val sent = mutableListOf<String>()
        override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String): CoreActionResult = record("${ref.requestId}=$decision")
        override suspend fun answerInboxQuestions(ref: InboxRequestRef, answers: Map<String, InboxQuestionAnswer>): CoreActionResult = record("answers")
        override suspend fun answerInlineAsk(threadId: String, askId: String, answer: String, attachments: List<ComposerAttachment>) = record("$askId=$answer")
        override suspend fun answerQuestionInWords(threadId: String, askId: String, answer: String, listed: UserInputQuestion?) = record("$askId=$answer")
        override suspend fun sendMessage(threadId: String, text: String) = record("message=$text")
        private fun record(what: String): CoreActionResult { sent += what; return CoreActionResult.Accepted }
    }

    private fun item(kind: InboxQueueKind, questions: List<InboxQuestion> = emptyList()) = InboxQueueItem(
        "i", kind, "env", "Mac", "Thread", "Title", environmentId = "env", requestId = "req", threadId = "thr", questions = questions,
        canOperate = true, responseCapability = InboxResponseCapability.LIVE,
    )

    private fun buttons(item: InboxQueueItem?, requestId: String? = "req", alertKind: String = "needs_you"): List<String> {
        NotificationReplyActionReceiver.clientOverrideForTests = { Client(listOfNotNull(item)) }
        return NotificationQuickActionBuilder.buildActions(context, "env", "thr", requestId, alertKind, PhoneAlertAction.entries, "env/ev").map { it.title.toString() }
    }

    @Test
    fun onlyAKnownRequestThatFitsHasButtons() {
        val approval = item(InboxQueueKind.APPROVAL)
        val question = item(InboxQueueKind.QUESTION, listOf(InboxQuestion("q", "Which one?")))
        assertEquals(listOf("승인", "거부"), buttons(approval))
        assertEquals(listOf("답장"), buttons(question))
        assertEquals(listOf("답장"), buttons(null, requestId = null, alertKind = "bot_reply"))

        val none = mapOf(
            "secret" to item(InboxQueueKind.SECRET),
            "decision" to item(InboxQueueKind.DECISION),
            "handoff" to item(InboxQueueKind.HANDOFF),
            "unknown" to null,
            "two questions" to question.copy(questions = List(2) { InboxQuestion("q$it", "?") }),
            "choices only" to question.copy(questions = listOf(InboxQuestion("q", "?", allowCustomAnswer = false))),
            "unread question" to question.copy(questions = emptyList()),
            "summary only" to question.copy(requestState = InboxPhase.NEEDS_LOADING),
            "fingerprint" to approval.copy(requiresBiometricApproval = true),
            "other choices" to approval.copy(approvalOptions = listOf(InboxApprovalOption("cancel", "Cancel"))),
            "read-only phone" to approval.copy(canOperate = false),
            "on another computer" to approval.copy(environmentId = "env-2", machineId = "env-2"),
        )
        for ((name, request) in none) assertEquals(name, emptyList<String>(), buttons(request))
        assertEquals("A request without an id", emptyList<String>(), buttons(null, requestId = null))
        assertEquals("An unusable id is no chat message", emptyList<String>(), buttons(null, requestId = "a b", alertKind = "bot_reply"))
        assertEquals("A bot reply about a secret", emptyList<String>(), buttons(item(InboxQueueKind.SECRET), alertKind = "bot_reply"))
        for (waiting in listOf(InboxQueueKind.SECRET, InboxQueueKind.HANDOFF)) {
            assertEquals("The thread waits for a $waiting", emptyList<String>(), buttons(item(waiting), requestId = null, alertKind = "bot_reply"))
        }
        assertEquals("Another thread waits", listOf("답장"), buttons(item(InboxQueueKind.SECRET).copy(threadId = "other"), requestId = null, alertKind = "bot_reply"))
    }

    @Test
    fun theInboxKnowsBetterThanTheAlert() {
        NotificationReplyActionReceiver.clientOverrideForTests = { Client(listOf(item(InboxQueueKind.SECRET))) }
        assertNull(notificationRequestKind(context, "env", "req", NotificationRequestKind.APPROVAL))
        assertEquals(NotificationRequestKind.APPROVAL, notificationRequestKind(context, "env", "later", NotificationRequestKind.APPROVAL))
        assertNull(notificationRequestKind(context, "env", "later"))
    }

    @Test
    fun textTypedIntoAnOldNotificationOfASecretGoesNowhere() {
        val manager = context.getSystemService(NotificationManager::class.java)
        NotificationReplyActionReceiver.runSynchronouslyForTests = true
        fun reply(client: Client, kind: String?, requestId: String? = "req", alertKind: String = "needs_you"): String? {
            NotificationReplyActionReceiver.clientOverrideForTests = { client }
            manager.cancelAll()
            org.robolectric.Shadows.shadowOf(RuntimeEnvironment.getApplication()).grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
            val intent = Intent(NotificationReplyActionReceiver.ACTION_DIRECT_REPLY)
                .putExtra(NotificationReplyActionReceiver.EXTRA_ENVIRONMENT_ID, "env")
                .putExtra(NotificationReplyActionReceiver.EXTRA_THREAD_ID, "thr")
                .putExtra(NotificationReplyActionReceiver.EXTRA_ALERT_KIND, alertKind)
                .putExtra(NotificationReplyActionReceiver.EXTRA_NOTIFICATION_TAG, "env/ev")
            requestId?.let { intent.putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_ID, it) }
            kind?.let { intent.putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_KIND, it) }
            RemoteInput.addResultsToIntent(
                arrayOf(RemoteInput.Builder(NotificationReplyActionReceiver.KEY_DIRECT_REPLY_TEXT).build()), intent,
                Bundle().apply { putCharSequence(NotificationReplyActionReceiver.KEY_DIRECT_REPLY_TEXT, "hunter2") },
            )
            NotificationReplyActionReceiver().onReceive(context, intent)
            return manager.activeNotifications.singleOrNull()?.notification?.also {
                assertTrue(it.actions.isNullOrEmpty())
                assertNotNull(it.contentIntent)
            }?.extras?.getString("android.text")
        }
        val refused = "아무것도 보내지 않았어요. 눌러서 GOAT에서 답하세요."
        val unknown = Client(emptyList())
        assertEquals("From an older version", refused, reply(unknown, kind = null))
        assertEquals("An ask without its request", refused, reply(unknown, kind = null, requestId = null))
        assertEquals("An unusable request id", refused, reply(unknown, kind = "question", requestId = "a b"))
        assertEquals("An approval takes no words", refused, reply(unknown, kind = "approval"))
        assertEquals("An alert of an unknown kind", refused, reply(unknown, kind = null, requestId = null, alertKind = ""))
        assertEquals(emptyList<String>(), unknown.sent)
        val secret = Client(listOf(item(InboxQueueKind.SECRET)))
        assertEquals("A bot reply in the thread that waits for the secret", refused, reply(secret, kind = null, requestId = null, alertKind = "bot_reply"))
        assertEquals("The inbox says that it is a secret", refused, reply(secret, kind = "question"))
        assertEquals(emptyList<String>(), secret.sent)

        val question = Client(listOf(item(InboxQueueKind.QUESTION, listOf(InboxQuestion("q", "Which one?")))))
        assertNull(reply(question, kind = "question"))
        assertEquals(listOf("req=hunter2"), question.sent)
        assertNull(reply(unknown, kind = null, requestId = null, alertKind = "bot_reply"))
        assertEquals(listOf("message=hunter2"), unknown.sent)
    }

    @Test
    fun anAlertWithAnUnusableRequestIdHasNoReply() {
        val manager = context.getSystemService(NotificationManager::class.java)
        org.robolectric.Shadows.shadowOf(RuntimeEnvironment.getApplication()).grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        NotificationReplyActionReceiver.clientOverrideForTests = { Client(emptyList()) }
        fun buttonsOf(event: String, request: String): List<String> {
            PhoneAlertPoster(context, foreground = { false }).onFrame(
                "env", """{"type":"phone_alert","eventId":"$event","kind":"bot_reply","threadId":"thr","viaPush":false$request}""", NotificationPrivacyMode.SAFE_GENERIC,
            )
            return manager.alertOf(event).notification.actions.orEmpty().map { it.title.toString() }
        }
        assertEquals(listOf("답장"), buttonsOf("e1", ""))
        assertEquals(listOf("답장"), buttonsOf("e2", ""","requestId":null"""))
        assertEquals(emptyList<String>(), buttonsOf("e3", ""","requestId":"a b""""))
        assertEquals(emptyList<String>(), buttonsOf("e4", ""","requestId":7"""))
    }

    // ---- Signing out removes the computers of the account ----

    @Test
    fun signingOutOfTheAccountAsksFirst() {
        var signedOut = 0
        val session = AccountSessionSnapshot(accountId = "acc-1", email = "a@example.com")
        screen(content = { MobileAccountSignInCard(session, false, {}, {}, {}, {}, onSignOut = { signedOut += 1 }) }) {
            click("로그아웃")
            assertTrue("${texts()}", texts().any { "보내지 않은 메시지, 작업" in it })
            assertEquals("Not before the person says so", 0, signedOut)
            click("취소")
            assertEquals(0, signedOut)
            clickTag("mobile-account-signout")
            click("로그아웃하고 제거")
            assertEquals(1, signedOut)
            assertFalse(texts().any { "보내지 않은 메시지, 작업" in it })
        }
    }

    @Test
    fun signingOutInCloudProjectsAsksFirst() {
        var signedOut = 0
        val callbacks = GoatAccountCallbacks({}, { signedOut += 1 }, {}, {}, {}, {})
        screen(content = { GoatAccountCard(CloudAccountSnapshot(CloudAccountStatus.SIGNED_IN, CloudAccount("acc-1", "a@example.com", emptyList())), callbacks) }) {
            click("로그아웃")
            assertEquals(0, signedOut)
            click("로그아웃하고 제거")
            assertEquals(1, signedOut)
        }
    }

    // ---- Connection help in the language of the phone ----

    private val diagnoses = listOf(
        diagnose(dial = HostDialFailure("c", phoneKeyMissing = true)), diagnose(dial = HostDialFailure("c", phoneKeyMissing = false)), diagnose(refused = true),
        diagnose("ERR_PEN_OVER_CAP"), diagnose("closed 4404"), diagnose("pending_dial_timeout"),
    )

    private fun diagnose(reason: String = "x", refused: Boolean = false, dial: HostDialFailure? = null) = checkNotNull(
        diagnoseHostConnection("Studio", ConnectionRouteKind.PEN_RELAY, refused, HostConnectionFailure(reason, attempts = 2, retryAtMs = 1_000L), dial),
    )

    @Test
    fun everyConnectionSentenceIsTranslated() {
        val sentences = diagnoses.flatMap { d -> listOf(d.headline) + d.hops.map { it.label } + d.steps + d.facts.map { it.first } } +
            listOf("Failed", "Not checked", "Off", "Offline", "Connecting…", "Reconnecting…", "Pairing refused — re-pair required") +
            ConnectionRouteKind.entries.map { "Connected · ${it.label}" }
        lateinit var translated: List<String>
        screen(content = { val help = connectionHelpCopy(); translated = sentences.map(help) }) {}
        sentences.zip(translated).forEach { (english, korean) ->
            assertTrue("$english -> $korean", korean.any { it in '가'..'힣' })
            assertEquals(english, "Studio" in english, "Studio" in korean)
        }
        assertEquals("연결됨 · Pen 릴레이", translated[sentences.indexOf("Connected · Pen Relay")])
    }

    /** A list of another length stops the connection pages, so every language is read. */
    @Test
    fun connectionHelpFitsInEveryLanguage() {
        val sentences = diagnoses.flatMap { d -> listOf(d.headline) + d.hops.map { it.label } + d.steps }.toSet()
        for (tag in listOf("en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh")) {
            val local = context.createConfigurationContext(Configuration(context.resources.configuration).apply { setLocale(Locale.forLanguageTag(tag)) }).resources
            val help = CopyTranslator(local.getStringArray(R.array.b33_connection_source).asList(), local.getStringArray(R.array.b33_connection_text).asList())
            for (sentence in sentences) {
                val shown = help(sentence)
                assertEquals("$tag $sentence", tag == "en", shown == sentence)
                assertEquals("$tag $shown", "Studio" in sentence, "Studio" in shown)
                assertFalse("$tag $shown", "{" in shown)
            }
        }
    }

    @Test
    fun theDetailsAreInKoreanAndTheCopyForSupportStaysEnglish() {
        for (diagnosis in diagnoses) {
            screen(content = { ConnectionDiagnosisDetails("Studio", diagnosis) }) {
                for (word in listOf("This device", "GOAT on", "Failed", "Not checked", "Make sure", "Cause:", "Attempts:")) {
                    assertFalse("$word in ${texts()}", texts().any { word in it })
                }
            }
            assertTrue(diagnosis.copyText, "GOAT connection to Studio: ${diagnosis.headline}" in diagnosis.copyText)
        }
    }
}
