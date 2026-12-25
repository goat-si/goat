package si.goat.mobile.gallery

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Bitmap
import android.text.InputType
import android.view.WindowManager
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.dp
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.Base64
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowLog
import si.goat.mobile.contactsheet.ComposeWindowDriver
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.MachineKeys
import si.goat.mobile.core.transport.MachinePinStore
import si.goat.mobile.designsystem.components.GoatCard
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretProvider
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.library.projects.BindApprovalKeyRequest
import si.goat.mobile.features.secrets.ComposerAddSecretSheet
import si.goat.mobile.features.secrets.ComposerPasteRoute
import si.goat.mobile.features.secrets.ComposerSecretChipDetails
import si.goat.mobile.features.secrets.ComposerSecretChipStrip
import si.goat.mobile.features.secrets.ComposerSecretReferences
import si.goat.mobile.features.secrets.DirectHostSasPinSheet
import si.goat.mobile.features.secrets.FakeKeystore
import si.goat.mobile.features.secrets.FakeSeal
import si.goat.mobile.features.secrets.FakeSigner
import si.goat.mobile.features.secrets.InboxSecretRequest
import si.goat.mobile.features.secrets.KeyBindAnswer
import si.goat.mobile.features.secrets.LocalComposerSecretPaste
import si.goat.mobile.features.secrets.LocalPendingSecretsStore
import si.goat.mobile.features.secrets.MachineCheckAnswer
import si.goat.mobile.features.secrets.MachineCheckCalls
import si.goat.mobile.features.secrets.MachineCheckSession
import si.goat.mobile.features.secrets.MachineChecks
import si.goat.mobile.features.secrets.PendingComposerSecretsStore
import si.goat.mobile.features.secrets.SealedSendResult
import si.goat.mobile.features.secrets.SealingSetupCalls
import si.goat.mobile.features.secrets.SealingState
import si.goat.mobile.features.secrets.SecretAnswerPath
import si.goat.mobile.features.secrets.SecretCardConnections
import si.goat.mobile.features.secrets.SecretEnvelopeSender
import si.goat.mobile.features.secrets.SecretHub
import si.goat.mobile.features.secrets.SecretIntakeOffer
import si.goat.mobile.features.secrets.SecretIntakeResult
import si.goat.mobile.features.secrets.SecretOfferBinding
import si.goat.mobile.features.secrets.SecretPairedHost
import si.goat.mobile.features.secrets.SecretRouteTrust
import si.goat.mobile.features.secrets.SecretRouteTrustTier
import si.goat.mobile.features.secrets.SecretSaveResult
import si.goat.mobile.features.secrets.SecretVaultCalls
import si.goat.mobile.features.secrets.SecretVaultContext
import si.goat.mobile.features.secrets.SecretVaultSkipReason
import si.goat.mobile.features.secrets.SessionKeys
import si.goat.mobile.features.secrets.VaultChoiceItem
import si.goat.mobile.features.secrets.rememberHeldSecretRequest
import si.goat.mobile.features.settings.secretproviders.OnePasswordAccount
import si.goat.mobile.features.settings.secretproviders.ProviderTestResult
import si.goat.mobile.features.settings.secretproviders.ProviderUse
import si.goat.mobile.features.settings.secretproviders.ProviderUseKind
import si.goat.mobile.features.settings.secretproviders.ProvidersAnswer
import si.goat.mobile.features.settings.secretproviders.SecretProvidersClient
import si.goat.mobile.features.settings.secretproviders.SecretProvidersController
import si.goat.mobile.features.settings.secretproviders.SecretProvidersPage
import si.goat.mobile.features.settings.secretproviders.SecretProvidersReply
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.composer.ThreadComposerInlineField
import si.goat.mobile.features.threads.detail.ThreadPendingSecretRequest
import si.goat.mobile.features.threads.detail.ThreadQueueStrip
import si.goat.mobile.features.threads.detail.ThreadSecretRequestCard
import si.goat.mobile.features.threads.detail.ThreadUserMessageFooter
import si.goat.mobile.features.threads.detail.ThreadUserMessageRow
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Light and Dark renders of every secret surface, plus what only a real window can show: the secure flag, the keyboard type and
 * that a typed value stays out of semantics and logs. PNGs go to build/outputs/secret-vault.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class SecretVaultGalleryTest {
    private val host = ComponentHost()
    private val ui = ComposeWindowDriver()
    private val store = PendingComposerSecretsStore({ 0L }) { _, _ -> }
    private val sent = mutableListOf<InboxSecretReply>()
    private val typed = "correct-horse-battery"
    private val thread = "env::thr"
    private val directory = File("build/outputs/secret-vault")

    @After
    fun tearDown() = host.close()

    private class Calls(val tier: SecretRouteTrustTier, val offer: SecretIntakeOffer? = null) : SecretVaultCalls {
        override suspend fun answer(path: SecretAnswerPath, requestId: String, reply: InboxSecretReply) = CoreActionResult.Accepted
        override suspend fun openIntake(path: SecretAnswerPath, requestId: String) =
            SecretIntakeResult.Reported(SecretRouteTrust(tier, targetMachine = "Studio", hubName = "Mini"), phoneVaultCreate = true, offer = offer)
        override suspend fun saveSecret(path: SecretAnswerPath, name: String, value: String, domain: String?, clientRequestId: String) = SecretSaveResult.Failed
    }

    private fun show(dark: Boolean, content: @Composable () -> Unit) = host.show(dark) {
        CompositionLocalProvider(LocalPendingSecretsStore provides store) {
            Column(Modifier.fillMaxSize().padding(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) { content() }
        }
    }

    private fun capture(name: String, dark: Boolean) {
        val root = host.activity.window.decorView
        ComponentHost.writePng(ui.render(root.width, root.height), File(directory, "$name-${if (dark) "dark" else "light"}.png"))
    }

    private fun secureWindows(): List<Boolean> = ui.rootViews().map {
        (it.layoutParams as WindowManager.LayoutParams).flags and WindowManager.LayoutParams.FLAG_SECURE != 0
    }

    private fun assertAllSecure(windows: Int) = assertEquals(List(windows) { true }, secureWindows())

    private fun shownText(): String = host.windowNodes().joinToString("\n") { it.config.toString() }

    /** Nothing an accessibility service can read holds [value]. */
    private fun assertReadsNowhere(value: String) {
        val leaks = host.windowNodes().flatMap { node -> node.config.filter { (_, content) -> value in content.toString() }.map { it.key.name to node.config.contains(SemanticsProperties.Password) } }
        assertTrue("$value is readable in $leaks", leaks.isEmpty())
    }

    private fun request(id: String, kind: InboxSecretKind = InboxSecretKind.SECRET) = ThreadPendingSecretRequest(
        requestId = id, threadId = "thr", environmentId = "env", kind = kind,
        label = if (kind == InboxSecretKind.LOGIN) "GitHub sign-in" else "Deploy token",
        reason = "I need this to push the release build.", providers = listOf(InboxSecretProvider("op", "1Password")),
    )

    private fun preview(): String {
        val bytes = ByteArrayOutputStream()
        Bitmap.createBitmap(640, 280, Bitmap.Config.ARGB_8888).apply { eraseColor(0xFFDDE3EA.toInt()) }.compress(Bitmap.CompressFormat.PNG, 100, bytes)
        return "data:image/png;base64," + Base64.getEncoder().encodeToString(bytes.toByteArray())
    }

    private fun card(dark: Boolean, request: ThreadPendingSecretRequest, tier: SecretRouteTrustTier, context: SecretVaultContext) {
        val connections = SecretCardConnections(context, Calls(tier), path = { SecretAnswerPath(target = SecretPairedHost("node", "Studio")) })
        show(dark) { ThreadSecretRequestCard(request, canOperateThread = true, responding = false, onSubmit = { reply, _ -> sent += reply }, onDecline = {}, connections = connections) }
        ui.settle()
    }

    @Test
    fun everySurfaceInLightAndDark() {
        for (dark in listOf(false, true)) {
            sentMessage(dark)
            requestSheet(dark)
            loginSheetWithSavedItems(dark)
            sandboxOff(dark)
            lockedRoute(dark)
            aRequestThatGoesAway(dark)
            chipsAndPopover(dark)
            inboxRequest(dark)
            addSecretSheet(dark)
            safetyNumber(dark)
            sealedRoute(dark)
            onePasswordPage(dark)
        }
        aPastedKeyStaysOutOfTheField()
        aQueuedMessageIsEditedWithoutMarkup()
        assertFalse(ShadowLog.getLogs().any { log -> log.msg?.contains(typed) == true })
    }

    private fun requestSheet(dark: Boolean) {
        val context = SecretVaultContext(canonicalOrigin = "https://deploy.example.com", previewImageDataUrl = preview())
        card(dark, request("req-$dark"), SecretRouteTrustTier.PEN_RELAY_SEALED, context)
        assertEquals(listOf(false), secureWindows())
        capture("1-card", dark)
        ui.click("Enter securely")
        assertAllSecure(windows = 2)
        ui.assertShows("https://deploy.example.com")
        assertEquals(listOf(false), ui.clickableEnabledStates("Send once"))

        val clipboard = host.activity.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        clipboard.setPrimaryClip(ClipData.newPlainText("", typed))
        assertFalse(store.draft(si.goat.mobile.features.secrets.SecretRequestKey(thread, "req-$dark"), InboxSecretKind.SECRET).hasValue)
        ui.click("Paste, Secret value")
        assertEquals(listOf(true), ui.clickableEnabledStates("Send once"))
        assertReadsNowhere(typed)
        assertTrue("a paste sent the answer", sent.isEmpty())
        capture("2-request-sheet", dark)
        ui.click("Send once")
        assertEquals(typed, sent.single().fields["secret"])
        sent.clear()
        ui.dismissTopmost()
        assertEquals("the thread stays secured after the sheet", listOf(false), secureWindows())
    }

    private fun loginSheetWithSavedItems(dark: Boolean) {
        val choices = listOf(VaultChoiceItem("v1", "GitHub work", username = "jun"), VaultChoiceItem("v2", "GitHub personal"))
        val context = SecretVaultContext(canonicalOrigin = "https://example.com", choices = choices, skip = SecretVaultSkipReason.ACCOUNT_CHOICE)
        card(dark, request("login-$dark", InboxSecretKind.LOGIN), SecretRouteTrustTier.DIRECT_ENCRYPTED, context)
        ui.click("Enter securely")
        ui.assertShows("Username")
        capture("3-login-sheet", dark)
        ui.click("GitHub work · jun")
        assertEquals(mapOf("provider" to "local_vault", "reference" to "v1"), sent.single().fields)
        sent.clear()
    }

    private fun sandboxOff(dark: Boolean) {
        val context = SecretVaultContext(canonicalOrigin = "https://example.com", skip = SecretVaultSkipReason.SANDBOX_BYPASS)
        card(dark, request("sandbox-$dark"), SecretRouteTrustTier.LOCAL, context)
        ui.click("Enter securely")
        ui.assertShows("Saved Vault items are unavailable while sandbox protection is off")
        ui.assertAbsent("Also save to the host vault")
        capture("4-sandbox-off", dark)
    }

    private fun lockedRoute(dark: Boolean) {
        card(dark, request("locked-$dark"), SecretRouteTrustTier.UNVERIFIED, SecretVaultContext(canonicalOrigin = "https://example.com"))
        ui.click("Enter securely")
        assertFalse(ui.textFieldEnabled())
        assertEquals(listOf(false), ui.clickableEnabledStates("Send once"))
        capture("5-locked", dark)
    }

    private fun aRequestThatGoesAway(dark: Boolean) {
        val mine = request("mine-$dark")
        var current by mutableStateOf<ThreadPendingSecretRequest?>(mine)
        var offline by mutableStateOf(false)
        val connections = SecretCardConnections(SecretVaultContext(canonicalOrigin = "https://example.com"), Calls(SecretRouteTrustTier.LOCAL))
        show(dark) {
            val held = rememberHeldSecretRequest(current, 0, if (current == null) 0 else 1, offline) {}
            held.request?.let {
                ThreadSecretRequestCard(it, canOperateThread = true, responding = false, onSubmit = { _, _ -> }, onDecline = {}, connections = connections, gone = held.gone)
            }
        }
        ui.settle()
        ui.click("Enter securely")
        ui.click("Paste, Secret value")
        assertEquals(listOf(true), ui.clickableEnabledStates("Send once"))
        offline = true
        current = null
        ui.settle()
        ui.assertShows("Connection lost. Your entry is still here")
        assertEquals(listOf(false), ui.clickableEnabledStates("Send once"))
        capture("11-connection-lost", dark)
        offline = false
        ui.settle()
        ui.assertShows("This request was closed")
        current = mine
        ui.settle()
        assertEquals(listOf(true), ui.clickableEnabledStates("Send once"))
        ui.dismissTopmost()
        current = null
        ui.settle()
        ui.assertAbsent("Deploy token")
    }

    private fun inboxRequest(dark: Boolean) {
        val item = InboxQueueItem(
            id = "i1", kind = InboxQueueKind.SECRET, machineId = "env", machineLabel = "Studio", threadTitle = "Release", title = "Deploy token",
            environmentId = "env", requestId = "req", threadId = "thr", detail = "I need this to push the release build.",
        )
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        var declined = 0
        show(dark) {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                GoatCard { InboxSecretRequest(item, canDecline = true, declineLabel = "Decline", onDecline = { declined++ }) }
            }
        }
        ui.assertShows("Open in thread")
        assertTrue("the Inbox takes a secret", host.nodes().none { it.config.getOrNull(SemanticsActions.SetText) != null })
        ui.click("Decline")
        assertEquals(1, declined)
        capture("13-inbox", dark)
    }

    private fun chipsAndPopover(dark: Boolean) {
        store.clearThread(thread)
        val chip = checkNotNull(store.add(thread, "OPENAI_API_KEY", typed, secured = false))
        store.add(thread, "DEPLOY_TOKEN", "another-value")
        show(dark) { ComposerSecretChipStrip(thread, onPasteAsText = {}) }
        assertEquals(listOf(false), secureWindows())
        capture("6-chips", dark)
        ui.clickContaining(chip.name)
        assertAllSecure(windows = 2)
        assertReadsNowhere(typed)
        ui.click("Show value")
        ui.assertShows(typed)
        // The popup window draws nothing on a software canvas, so its content is rendered in place.
        show(dark) { GoatCard { ComposerSecretChipDetails(store, thread, chip, onPasteAsText = {}, onClose = {}) } }
        capture("7-chip-popover-content", dark)
    }

    private fun addSecretSheet(dark: Boolean) {
        store.clearThread(thread)
        var open by mutableStateOf(true)
        show(dark) { if (open) ComposerAddSecretSheet(thread, listOf(InboxSecretProvider("op", "1Password")), onDismiss = { open = false }) }
        ui.settle()
        assertAllSecure(windows = 2)
        ui.typeInto("Name", "DEPLOY_TOKEN")
        ui.typeInto("Secret value", typed)
        capture("8-add-secret", dark)
        ui.click("Add")
        assertEquals(listOf("DEPLOY_TOKEN"), store.unsentNames(thread))
        assertEquals(listOf(false), secureWindows())
    }

    private fun safetyNumber(dark: Boolean) {
        val key = "A".repeat(43)
        val calls = object : MachineCheckCalls {
            override suspend fun connect(environmentId: String) = SessionKeys("noise-studio", "phone")
            override suspend fun send(environmentId: String, request: JSONObject): MachineCheckAnswer = MachineCheckAnswer.Reply(
                when (request.getString("op")) {
                    "start" -> JSONObject().put("step", "opened").put("runId", "run_1").put("hostSignPub", key).put("hostNoisePub", key).put("commit", key)
                    "reveal" -> JSONObject().put("step", "revealed").put("nonce", key)
                    else -> JSONObject().put("step", "ended")
                },
            )
        }
        fun newSession() = MachineCheckSession("Studio", MachineKeys("env", "node", "noise-studio"), calls, FakeSeal(), MachinePinStore(FakeKeystore()))
        var session by mutableStateOf<MachineCheckSession?>(newSession())
        show(dark) { session?.let { DirectHostSasPinSheet(it, onDismiss = { session = null }) } }
        ui.settle()
        assertAllSecure(windows = 2)
        ui.assertShows("482 910")
        capture("9-safety-number", dark)
        ui.click("The numbers differ")
        ui.assertShows("it stays unconfirmed")
        assertEquals(listOf(false), ui.clickableEnabledStates("The numbers match"))
        capture("9b-safety-number-differs", dark)
        ui.click("Close")
        assertEquals(listOf(false), secureWindows())
        session = newSession()
        ui.settle()
        ui.click("The numbers match")
        ui.click("Done")
        assertEquals(listOf(false), secureWindows())
    }

    /** The states of a card behind a hub: what is missing, the setup step, and the sealed form without saved items. */
    private fun sealedRoute(dark: Boolean) {
        val choices = listOf(VaultChoiceItem("v1", "GitHub work", username = "jun"))
        val context = SecretVaultContext(canonicalOrigin = "https://example.com", choices = choices)
        val states = listOf(
            "14-not-confirmed" to SealingState.NOT_CONFIRMED, "15-setup" to SealingState.NO_OFFER,
            "16-pair-again" to SealingState.NO_KEY, "17-sealed" to SealingState.READY,
        )
        for ((name, state) in states) {
            val id = "$name-$dark"
            val sender = object : SecretEnvelopeSender {
                override fun state(path: SecretAnswerPath, request: SecretOfferBinding?, offer: SecretIntakeOffer?) = state
                override suspend fun send(
                    path: SecretAnswerPath, request: SecretOfferBinding, offer: SecretIntakeOffer, reply: InboxSecretReply, reason: String, mayLeave: () -> Boolean,
                ) = SealedSendResult.Sent
            }
            val setup = object : SealingSetupCalls {
                override suspend fun phoneContext(hubEnvironmentId: String) = null
                override suspend fun bind(hubEnvironmentId: String, request: BindApprovalKeyRequest) = KeyBindAnswer.Waits
            }
            val checks = object : MachineChecks {
                override fun isOffered(path: SecretAnswerPath) = true
                override fun isConfirmed(path: SecretAnswerPath) = false
                override fun session(path: SecretAnswerPath): MachineCheckSession? = null
            }
            val offer = SecretIntakeOffer("node", "thr", id, "secret", null, "https://example.com", Long.MAX_VALUE, "{}")
            val connections = SecretCardConnections(
                context, Calls(SecretRouteTrustTier.HUB_FORWARDED_SEALED, offer),
                binding = SecretOfferBinding("thr", id, "secret", null, "https://example.com"),
                path = { SecretAnswerPath(SecretHub("mini", "Mini"), SecretPairedHost("node", "Studio"), "mini", "{}") },
                envelopeSender = sender, machineChecks = checks, sealingSetup = setup, approvalSigner = FakeSigner(), onScanMachine = {},
            )
            show(dark) { ThreadSecretRequestCard(request(id), canOperateThread = true, responding = false, onSubmit = { reply, _ -> sent += reply }, onDecline = {}, connections = connections) }
            ui.settle()
            if (state == SealingState.READY) capture("17a-sealed-card", dark)
            ui.click("Enter securely")
            assertAllSecure(windows = 2)
            capture(name, dark)
            assertEquals(state == SealingState.READY, ui.textFieldEnabled())
            if (state == SealingState.READY) for (hidden in listOf("GitHub work · jun", "Also save to the host vault", "Source")) ui.assertAbsent(hidden)
            ui.dismissTopmost()
        }
        assertTrue(sent.isEmpty())
    }

    private fun onePasswordPage(dark: Boolean) {
        val work = OnePasswordAccount("work", "Team", "team.1password.com", "Shared")
        val home = OnePasswordAccount("home", account = "my.1password.com")
        val uses = listOf(ProviderUse(ProviderUseKind.PROJECT, "Shop"), ProviderUse(ProviderUseKind.MCP_SERVER, "files"), ProviderUse(ProviderUseKind.OTHER, "Rover"))
        var accounts = listOf(work, home)
        val client = object : SecretProvidersClient {
            private fun ok(uses: List<ProviderUse>? = null, test: ProviderTestResult? = null) = ProvidersAnswer.Ok(SecretProvidersReply("r", accounts, uses, test))
            override suspend fun list() = ok()
            override suspend fun set(account: OnePasswordAccount, revision: String) = ok()
            override suspend fun remove(id: String, revision: String, inUseConfirmed: Boolean): ProvidersAnswer {
                if (!inUseConfirmed) return ok(uses)
                accounts = accounts.filter { it.id != id }
                return ok()
            }
            override suspend fun test(id: String) = ok(test = ProviderTestResult.SIGNED_OUT)
            override suspend fun whereUsed(id: String) = ok(uses)
        }
        val controller = SecretProvidersController(client)
        host.show(dark) {
            LaunchedEffect(Unit) { controller.load() }
            SecretProvidersPage("Studio", controller, onBack = {})
        }
        ui.settle()
        capture("18-accounts", dark)
        ui.clickContaining("Team")
        ui.settle()
        ui.click("Test connection")
        ui.assertShows("1Password is signed out")
        ui.assertShows("Rover")
        capture("19-account-editor", dark)
        ui.click("Remove account")
        ui.click("Remove account")
        ui.assertShows("It is still used here")
        assertEquals(listOf(work, home), accounts)
        capture("20-account-in-use", dark)
        ui.click("Remove anyway")
        ui.settle()
        assertEquals(listOf(home), controller.accounts)
    }

    private fun sentMessage(dark: Boolean) {
        val item = ThreadFeedItem("m1", ThreadMessageKind.USER, "You", "Deploy it with the new token [secret:DEPLOY_TOKEN]", "10:24")
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        show(dark) {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                ThreadUserMessageRow(item, ThreadUserMessageFooter(intentBadge = null, pending = false), onCopy = {}, onOpenThreadLink = null)
            }
        }
        ui.assertShows("DEPLOY_TOKEN")
        assertFalse("[secret:" in shownText())
        capture("10-sent-message", dark)
    }

    private fun aPastedKeyStaysOutOfTheField() {
        val key = "sk-" + "a1B2".repeat(10)
        store.clearThread(thread)
        var draft by mutableStateOf("")
        show(dark = true) {
            CompositionLocalProvider(LocalComposerSecretPaste provides { text: String -> store.routePaste(thread, text) }) {
                Box(Modifier.background(GoatTheme.colors.card)) { ThreadComposerInlineField(draft, { draft = it }, "Message") }
            }
        }
        val field = host.nodes().first { it.config.getOrNull(SemanticsActions.InsertTextAtCursor) != null }
        field.config[SemanticsActions.RequestFocus].action!!.invoke()
        host.settle()
        field.config[SemanticsActions.InsertTextAtCursor].action!!.invoke(AnnotatedString("Deploy with $key"))
        host.settle()
        assertEquals("Deploy with", draft.trim())
        assertFalse(key in shownText())
        assertEquals(1, store.unsentNames(thread).size)
    }

    private fun aQueuedMessageIsEditedWithoutMarkup() {
        val key = "sk-" + "c3D4".repeat(10)
        val saved = mutableListOf<String>()
        val queued = OutboxMessageItem("inp-1", "thr", "Deploy it [secret:DEPLOY_TOKEN]", status = OutboxStatus.QUEUED)
        show(dark = true) {
            ThreadQueueStrip(
                queuedItems = listOf(queued), threadKey = thread, initialExpanded = true,
                onEdit = { _, text -> saved += text }, onMoveUp = {}, onMoveDown = {}, onPromoteToSteer = {}, onCancel = {},
            )
        }
        ui.settle()
        ui.click("Edit queued message")
        assertEquals("Deploy it", ui.editableText())
        ui.assertShows("DEPLOY_TOKEN")
        ui.typeInto("Deploy it", "Deploy it $key")
        assertEquals("Deploy it", ui.editableText().trim())
        assertFalse(key in shownText() || "[secret:" in shownText())
        ui.click("Save")
        val message = ComposerSecretReferences.strip(saved.single())
        assertEquals("Deploy it", message.text)
        assertEquals(2, message.names.size)
        assertTrue("DEPLOY_TOKEN" in message.names && key !in saved.single())
    }
}
