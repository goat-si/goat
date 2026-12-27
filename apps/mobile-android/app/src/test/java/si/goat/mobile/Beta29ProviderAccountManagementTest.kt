package si.goat.mobile

import android.app.Application
import android.content.Context
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.provideraccounts.LiveProviderAuthClient
import si.goat.mobile.features.settings.provideraccounts.PreviewProviderAuthClient
import si.goat.mobile.features.settings.provideraccounts.ProviderAccountDialogs
import si.goat.mobile.features.settings.provideraccounts.ProviderAccountRecord
import si.goat.mobile.features.settings.provideraccounts.ProviderAccountsController
import si.goat.mobile.features.settings.provideraccounts.ProviderAuthClient
import si.goat.mobile.features.settings.provideraccounts.ProviderAuthClientRegistry
import si.goat.mobile.features.settings.provideraccounts.ProviderAuthController
import si.goat.mobile.features.settings.provideraccounts.ProviderInstanceWrite
import si.goat.mobile.features.settings.provideraccounts.SettingsProviderAccountsScreen
import si.goat.mobile.features.settings.provideraccounts.groupedProviderAccounts
import si.goat.mobile.features.settings.provideraccounts.nextProviderInstanceId
import si.goat.mobile.features.settings.provideraccounts.providerAuthClient
import si.goat.mobile.features.threads.PROVIDER_ACCOUNT_COLORS
import si.goat.mobile.features.threads.SEPARATE_ACCOUNT_DRIVERS

/** AND-B29-L3 layer 4: adding, editing and removing provider accounts over the desktop's wire frames. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [32], application = Application::class)
class Beta29ProviderAccountManagementTest {

    private val context = ApplicationProvider.getApplicationContext<Context>()

    @After
    fun tearDown() = ProviderAuthClientRegistry.resetForTesting()

    private fun entry(id: String, driver: String, name: String? = null, enabled: Boolean = true, signedIn: Boolean = false) =
        JSONObject().put("instanceId", id).put("driver", driver).put("enabled", enabled)
            .apply { name?.let { put("displayName", it) } }
            .put("setup", JSONObject().put("canAuthenticate", true))
            .put("probe", JSONObject().put("installed", true).put("status", "ready").put("auth", JSONObject().put("status", if (signedIn) "authenticated" else "unauthenticated")))

    private inner class Host(test: TestScope, capable: Boolean = true, scope: CoroutineScope = test.backgroundScope) {
        val bridge = FakeNativeClientBridge()
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE, bridge = bridge, ioDispatcher = UnconfinedTestDispatcher(test.testScheduler), alertContext = context,
        )
        var refuse: String? = null
        val client: ProviderAuthClient
        val auth: ProviderAuthController
        val accounts get() = auth.accounts

        init {
            bridge.rpcResponder = { sent ->
                val id = JSONObject(sent.paramsJson).optString("instanceId")
                when {
                    sent.method == refuse -> false to """{"code":"refused","message":"The computer said no."}"""
                    sent.method == "provider_auth_start" ->
                        true to """{"authState":{"instanceId":"$id","phase":"waiting","flowId":"flow-1"}}"""
                    else -> true to "{}"
                }
            }
            val caps = if (capable) "\"provider_auth\"" else ""
            bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1","label":"Mac","hello":{"capabilities":[$caps]}}""")
            client = checkNotNull(live.providerAuthClient())
            auth = ProviderAuthController(client, scope)
        }

        fun list(vararg entries: JSONObject) =
            bridge.emitInboundFrame("env-1", "sock-1", JSONObject().put("type", "providers").put("providers", JSONArray(entries.toList())).toString())

        fun record(id: String): ProviderAccountRecord = client.snapshot("env-1")!!.providers.first { it.instanceId == id }

        fun sent(method: String) = bridge.sentRpcs.filter { it.method == method }.map { JSONObject(it.paramsJson) }
    }

    private fun JSONObject.body(): Map<String, Any> =
        keys().asSequence().filterNot { it == "clientRequestId" || it == "reqId" }.associateWith { get(it) }

    @Test
    fun explicitCreateRequestIdReachesTheFrameButEditOmitsCreateOnly() = runTest {
        val host = Host(this)
        host.list(entry("codex", "codex"))
        runCurrent()
        host.client.setProviderInstance("env-1", ProviderInstanceWrite("codex-2", "codex", true, "Work", createOnly = true, clientRequestId = "crq-explicit"))
        host.client.setProviderInstance("env-1", ProviderInstanceWrite("codex", "codex", true, "Office"))
        val writes = host.bridge.sentRpcs.filter { it.method == "set_provider_instance" }
        assertEquals("crq-explicit", writes[0].clientRequestId)
        assertTrue(JSONObject(writes[0].paramsJson).getBoolean("createOnly"))
        assertFalse(JSONObject(writes[1].paramsJson).has("createOnly"))
    }

    @Test
    fun unnamedAccountIsAddedAndStartsSignIn() = runTest {
        val host = Host(this)
        host.list(entry("codex", "codex", signedIn = true))
        runCurrent()
        host.accounts.openAdd("env-1", "Mac", "codex")
        host.accounts.save()
        runCurrent()
        assertEquals(mapOf("instanceId" to "codex-2", "driver" to "codex", "enabled" to true, "createOnly" to true), host.sent("set_provider_instance").single().body())
        assertFalse(host.bridge.sentRpcs.single { it.method == "set_provider_instance" }.clientRequestId.isNullOrBlank())
        host.list(entry("codex", "codex", signedIn = true), entry("codex-2", "codex"))
        runCurrent()
        assertEquals("codex-2", host.sent("provider_auth_start").single().getString("instanceId"))
    }

    @Test
    fun automaticNameIsNotWrittenWhenOnlyTheColourChanges() = runTest {
        val host = Host(this)
        host.list(entry("codex", "codex"), entry("codex-2", "codex", signedIn = true).put("accountName", "jun@example.com"))
        runCurrent()
        val account = host.record("codex-2")
        assertEquals("j•••@example.com", account.displayName)
        host.accounts.openEdit("env-1", "Mac", account)
        assertEquals("", host.accounts.uiState.value.editor?.name)
        host.accounts.changeAccent(PROVIDER_ACCOUNT_COLORS[1])
        host.accounts.save()
        runCurrent()
        assertTrue(host.sent("set_provider_instance").isEmpty())
    }

    @Test
    fun clearingTypedNameSendsNoNameAndRestoresAutomaticName() = runTest {
        val host = Host(this)
        host.list(entry("codex", "codex"), entry("codex-2", "codex", "Work", signedIn = true).put("accountName", "jun@example.com"))
        runCurrent()
        host.accounts.openEdit("env-1", "Mac", host.record("codex-2"))
        host.accounts.changeName("")
        host.accounts.save()
        runCurrent()
        assertEquals(mapOf("instanceId" to "codex-2", "driver" to "codex", "enabled" to true), host.sent("set_provider_instance").single().body())
        host.list(entry("codex", "codex"), entry("codex-2", "codex", signedIn = true).put("accountName", "jun@example.com"))
        runCurrent()
        assertEquals("j•••@example.com", host.record("codex-2").displayName)
    }

    @Test
    fun lostAnswerRepeatsTheIdenticalCreateAndStartsSignIn() = runTest {
        val host = Host(this)
        host.list(entry("codex", "codex"))
        runCurrent()
        val writes = mutableListOf<ProviderInstanceWrite>()
        val client = object : ProviderAuthClient by host.client {
            override suspend fun setProviderInstance(environmentId: String, write: ProviderInstanceWrite): CoreValueResult<Unit> {
                writes += write
                return if (writes.size == 1) CoreValueResult.Failure("Lost answer", isUnavailable = true, errorCode = "outcome_unknown")
                else CoreValueResult.Success(Unit)
            }
        }
        val accounts = ProviderAuthController(client, backgroundScope).accounts
        accounts.openAdd("env-1", "Mac", "codex")
        accounts.save()
        runCurrent()
        host.list(entry("codex", "codex"), entry("codex-2", "codex"))
        accounts.save()
        runCurrent()
        assertEquals(2, writes.size)
        assertEquals(writes.first(), writes.last())
        assertTrue(writes.first().createOnly)
        assertFalse(writes.first().clientRequestId.isNullOrBlank())
        assertEquals("codex-2", host.sent("provider_auth_start").single().getString("instanceId"))
    }

    @Test
    fun everyDriverAddsAnAccountWithTheDesktopBodyAndGoesOnToSignIn() = runTest {
        assertEquals(setOf("codex", "claudeAgent", "antigravity", "grok", "cursor"), SEPARATE_ACCOUNT_DRIVERS)
        for (driver in SEPARATE_ACCOUNT_DRIVERS) {
            val host = Host(this)
            host.list(entry(driver, driver, signedIn = true))
            runCurrent()
            host.accounts.openAdd("env-1", "Mac", driver)
            host.accounts.changeName("  Work ")
            host.accounts.changeAccent(PROVIDER_ACCOUNT_COLORS[2])
            host.accounts.save()
            runCurrent()
            assertEquals(mapOf("instanceId" to "$driver-2", "driver" to driver, "enabled" to true, "displayName" to "Work", "createOnly" to true), host.sent("set_provider_instance").single().body())
            assertNull("the dialog closes", host.accounts.uiState.value.editor)
            assertTrue("sign-in waits for the account to be listed", host.sent("provider_auth_start").isEmpty())
            host.list(entry(driver, driver, signedIn = true), entry("$driver-2", driver, "Work"))
            runCurrent()
            assertEquals("$driver-2", host.sent("provider_auth_start").single().getString("instanceId"))
            assertEquals(PROVIDER_ACCOUNT_COLORS[2], host.record("$driver-2").accentColor)
            host.client.pickAccent("env-1", "$driver-2", null)
        }
    }

    @Test
    fun takenIdIsSkippedWithoutChangingTheOtherAccount() = runTest {
        val host = Host(this)
        host.list(entry("codex", "codex"))
        runCurrent()
        val writes = mutableListOf<ProviderInstanceWrite>()
        val client = object : ProviderAuthClient by host.client {
            override suspend fun setProviderInstance(environmentId: String, write: ProviderInstanceWrite): CoreValueResult<Unit> {
                writes += write
                return if (writes.size == 1) {
                    host.list(entry("codex", "codex"), entry("codex-2", "codex", "Other"))
                    CoreValueResult.Failure("Taken", errorCode = "instance_exists")
                } else CoreValueResult.Success(Unit)
            }
        }
        val accounts = ProviderAuthController(client, backgroundScope).accounts
        accounts.openAdd("env-1", "Mac", "codex")
        accounts.changeName("Work")
        accounts.save()
        runCurrent()
        assertEquals(listOf("codex-2", "codex-3"), writes.map { it.instanceId })
        assertTrue(writes.all { it.createOnly })
        assertEquals(2, writes.map { it.clientRequestId }.distinct().size)
        assertEquals("Other", host.record("codex-2").wireDisplayName)
    }

    /** The refusal as the native bridge hands it over: its code and message, without the reason. */
    @Test
    fun aConflictFromTheComputerMovesACreateOnButStopsAnEdit() = runTest {
        val host = Host(this)
        host.list(entry("codex", "codex"))
        runCurrent()
        host.bridge.rpcResponder = null
        fun writes() = host.bridge.sentRpcs.filter { it.method == "set_provider_instance" }
        fun answer(ok: Boolean) = host.bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = "env-1", requestId = writes().last().requestId,
                method = "set_provider_instance", ok = ok, resultJson = if (ok) "{}" else null,
                errorCodeText = if (ok) null else "conflict", errorMessage = if (ok) null else "There is already an account with this id.",
            ),
        )
        host.accounts.openAdd("env-1", "Mac", "codex")
        host.accounts.save()
        runCurrent()
        answer(ok = false)
        runCurrent()
        answer(ok = true)
        runCurrent()
        assertEquals(listOf("codex-2", "codex-3"), writes().map { JSONObject(it.paramsJson).getString("instanceId") })
        assertEquals(2, writes().map { it.clientRequestId }.toSet().size)
        assertNull(host.accounts.uiState.value.editor)

        val edit = async { host.client.setProviderInstance("env-1", ProviderInstanceWrite("codex", "codex", true, "Office")) }
        runCurrent()
        answer(ok = false)
        assertEquals("conflict", (edit.await() as CoreValueResult.Failure).errorCode)
    }

    @Test
    fun lostAnswerForSomebodyElsesAccountIsNotAdopted() = runTest {
        val host = Host(this)
        host.list(entry("codex", "codex"))
        runCurrent()
        val writes = mutableListOf<ProviderInstanceWrite>()
        val client = object : ProviderAuthClient by host.client {
            override suspend fun setProviderInstance(environmentId: String, write: ProviderInstanceWrite): CoreValueResult<Unit> {
                writes += write
                return when (writes.size) {
                    1 -> CoreValueResult.Failure("Lost answer", isUnavailable = true, errorCode = "outcome_unknown")
                    2 -> CoreValueResult.Failure("Taken", errorCode = "instance_exists")
                    else -> CoreValueResult.Success(Unit)
                }
            }
        }
        val accounts = ProviderAuthController(client, backgroundScope).accounts
        accounts.openAdd("env-1", "Mac", "codex")
        accounts.changeName("Work")
        accounts.save()
        runCurrent()
        host.list(entry("codex", "codex"), entry("codex-2", "codex", "Work"))
        accounts.save()
        runCurrent()
        assertEquals(listOf("codex-2", "codex-2", "codex-3"), writes.map { it.instanceId })
        assertEquals(writes[0], writes[1])
        assertTrue(writes[1].clientRequestId != writes[2].clientRequestId)
        assertEquals("Work", host.record("codex-2").wireDisplayName)
        assertTrue(host.sent("provider_auth_start").isEmpty())
    }

    @Test
    fun aSecondAddBeforeTheFirstIsListedGetsItsOwnId() = runTest {
        val host = Host(this)
        host.accounts.openAdd("env-1", "Mac", "codex")
        assertNull("no list yet, so no free id is known", host.accounts.uiState.value.editor)
        host.list(entry("codex", "codex"))
        runCurrent()
        for (name in listOf("Work", "Lab")) {
            host.accounts.openAdd("env-1", "Mac", "codex")
            host.accounts.changeName(name)
            host.accounts.save()
            runCurrent()
        }
        assertEquals(listOf("codex-2" to "Work", "codex-3" to "Lab"), host.sent("set_provider_instance").map { it.getString("instanceId") to it.getString("displayName") })
    }

    @Test
    fun aNewAccountDoesNotInheritTheColourOfARemovedOneWithItsId() = runTest {
        val host = Host(this)
        host.client.pickAccent("env-1", "codex-2", PROVIDER_ACCOUNT_COLORS[5])
        host.list(entry("codex", "codex"))
        runCurrent()
        host.accounts.openAdd("env-1", "Mac", "codex")
        host.accounts.changeName("Work")
        host.accounts.save()
        runCurrent()
        assertNull(host.client.pickedAccent("env-1", "codex-2"))
    }

    @Test
    fun anAccountThatIsNeverListedLeavesAMessageInsteadOfWaitingForever() = runTest {
        val host = Host(this)
        host.list(entry("grok", "grok"))
        runCurrent()
        host.accounts.openAdd("env-1", "Mac", "grok")
        host.accounts.changeName("Work")
        host.accounts.save()
        runCurrent()
        assertNull(host.auth.uiState.value.envErrorById["env-1"])
        advanceTimeBy(ProviderAccountsController.SIGN_IN_WAIT_MS + 1)
        runCurrent()
        assertEquals(ProviderAccountsController.MSG_SIGN_IN_LATER, host.auth.uiState.value.envErrorById["env-1"])
        assertTrue(host.sent("provider_auth_start").isEmpty())
    }

    @Test
    fun aNameInUseByTheSameProviderIsRefusedAndAnEmptyOneIsNotSent() = runTest {
        val host = Host(this)
        host.list(entry("codex", "codex"), entry("codex-2", "codex", "Work"), entry("grok", "grok", "Lab"))
        runCurrent()
        host.accounts.openAdd("env-1", "Mac", "codex")
        host.accounts.changeName("work")
        host.accounts.save()
        runCurrent()
        assertEquals(ProviderAccountsController.MSG_NAME_TAKEN, host.accounts.uiState.value.editor?.error)
        assertTrue(host.sent("set_provider_instance").isEmpty())
        host.accounts.changeName("Lab")
        host.accounts.save()
        runCurrent()
        assertEquals("another provider may use the name", "Lab", host.sent("set_provider_instance").single().getString("displayName"))
    }

    @Test
    fun anEditKeepsTheOnOffStateAndAColourAloneSendsNothing() = runTest {
        val host = Host(this)
        host.list(entry("codex", "codex"), entry("codex-2", "codex", "Work", enabled = false))
        runCurrent()
        host.accounts.openEdit("env-1", "Mac", host.record("codex-2"))
        host.accounts.changeAccent(PROVIDER_ACCOUNT_COLORS[4])
        host.accounts.save()
        runCurrent()
        assertTrue(host.sent("set_provider_instance").isEmpty())
        assertEquals(PROVIDER_ACCOUNT_COLORS[4], host.record("codex-2").accentColor)
        host.accounts.openEdit("env-1", "Mac", host.record("codex-2"))
        assertEquals("the dialog opens with the picked colour", PROVIDER_ACCOUNT_COLORS[4], host.accounts.uiState.value.editor?.accent)
        host.accounts.changeName("Office")
        host.accounts.save()
        runCurrent()
        assertEquals(mapOf("instanceId" to "codex-2", "driver" to "codex", "enabled" to false, "displayName" to "Office"), host.sent("set_provider_instance").single().body())
        host.client.pickAccent("env-1", "codex-2", null)
    }

    @Test
    fun removingAsksFirstAndNeverTouchesTheFirstAccountOrARegistryAgent() = runTest {
        val host = Host(this)
        host.list(entry("codex", "codex"), entry("codex-2", "codex", "Work"), entry("acpRegistry_kiro", "acpRegistry", "Kiro"))
        runCurrent()
        for (kept in listOf("codex", "acpRegistry_kiro")) {
            host.accounts.requestRemove("env-1", "Mac", host.record(kept))
            assertNull(host.accounts.uiState.value.removal)
            assertTrue(host.client.deleteProviderInstance("env-1", kept) is CoreValueResult.Failure)
        }
        host.accounts.requestRemove("env-1", "Mac", host.record("codex-2"))
        assertTrue("nothing goes out before the person confirms", host.sent("delete_provider_instance").isEmpty())
        host.accounts.confirmRemove()
        runCurrent()
        assertEquals(mapOf<String, Any>("instanceId" to "codex-2"), host.sent("delete_provider_instance").single().body())
        assertEquals(listOf("codex", "acpRegistry_kiro"), host.client.snapshot("env-1")!!.providers.map { it.instanceId })
    }

    @Test
    fun aFailedRemovalKeepsTheAccountAndSaysWhy() = runTest {
        val host = Host(this)
        host.list(entry("codex", "codex"), entry("codex-2", "codex", "Work"))
        runCurrent()
        host.refuse = "delete_provider_instance"
        host.accounts.requestRemove("env-1", "Mac", host.record("codex-2"))
        host.accounts.confirmRemove()
        runCurrent()
        val key = ProviderAuthController.accountKey("env-1", "codex-2")
        assertNotNull(host.auth.uiState.value.errorByKey[key])
        assertFalse(key in host.auth.uiState.value.busyKeys)
        assertEquals("codex-2", host.record("codex-2").instanceId)
    }

    @Test
    fun aComputerThatDoesNotAdvertiseTheCapabilityGetsNoFrame() = runTest {
        val host = Host(this, capable = false)
        host.list(entry("codex", "codex"), entry("codex-2", "codex", "Work"))
        runCurrent()
        assertFalse(host.client.snapshot("env-1")!!.canManageProviders)
        host.accounts.openAdd("env-1", "Mac", "codex")
        host.accounts.openEdit("env-1", "Mac", host.record("codex-2"))
        host.accounts.requestRemove("env-1", "Mac", host.record("codex-2"))
        assertNull(host.accounts.uiState.value.editor)
        assertNull(host.accounts.uiState.value.removal)
        val set = host.client.setProviderInstance("env-1", ProviderInstanceWrite("codex-3", "codex", true, "X"))
        val delete = host.client.deleteProviderInstance("env-1", "codex-2")
        for (result in listOf(set, delete)) assertEquals(LiveProviderAuthClient.MSG_DESKTOP_ONLY, (result as CoreValueResult.Failure).message)
        assertTrue(host.bridge.sentRpcs.isEmpty())
    }

    private fun settingsScreen(host: Host, check: Beta25TestScreen.() -> Unit) {
        val viewModel = SettingsSuiteViewModel(host.live.settingsSuite)
        val screen = Beta25TestScreen { GoatNativeTheme { SettingsProviderAccountsScreen(viewModel, SettingsSuiteUiState()) } }
        try { screen.check() } finally { screen.close() }
    }

    @Test
    fun settingsOffersTheAccountActionsOnlyWhereTheComputerAllowsThem() = runTest(UnconfinedTestDispatcher()) {
        val listed = arrayOf(entry("codex", "codex", signedIn = true), entry("grok", "grok"), entry("codex-2", "codex", "Work", signedIn = true), entry("pi", "pi"))
        listed[2].getJSONObject("probe").getJSONObject("auth").put("email", "work@goat.si")
        settingsScreen(Host(this).apply { list(*listed); runCurrent() }) {
            assertTrue(texts().toString(), has("Add another account, Codex"))
            assertTrue(has("Add another account, Grok"))
            assertFalse("Pi keeps one sign-in", has("Add another account, Pi"))
            assertTrue(has("Remove, Work"))
            assertFalse(has("Remove, Codex"))
            assertTrue(has("w•••@goat.si"))
            assertFalse(texts().any { "work@goat.si" in it })
            assertEquals("accounts of one provider stand together", listOf("Codex", "Work", "Grok"), texts().filter { it in setOf("Codex", "Work", "Grok") })
            click("Remove, Work")
            assertTrue(texts().toString(), has("Remove Work?"))
        }
        settingsScreen(Host(this, capable = false).apply { list(*listed); runCurrent() }) {
            assertTrue(texts().toString(), has("Limited permissions"))
            assertTrue("the accounts are still listed", has("Work"))
            assertTrue(texts().none { it in setOf("Add another account", "Edit", "Remove") })
        }
    }

    @Test
    fun idsAndOrderFollowTheDriver() = runTest {
        val host = Host(this)
        host.list(entry("CODEX-2", "codex", "A"), entry("grok", "grok"), entry("codex", "codex"), entry("codex-3", "codex", "B"))
        runCurrent()
        val records = host.client.snapshot("env-1")!!.providers
        assertEquals("codex-4", nextProviderInstanceId(records, "codex"))
        assertEquals("grok-2", nextProviderInstanceId(records, "grok"))
        assertEquals(listOf(listOf("codex", "CODEX-2", "codex-3"), listOf("grok")), groupedProviderAccounts(records).map { group -> group.map { it.instanceId } })
    }

    @Test
    fun theDialogsAddRenameAndRemoveAnAccount() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewProviderAuthClient()
        val auth = ProviderAuthController(client, backgroundScope)
        val accounts = auth.accounts
        fun codex() = client.snapshot("preview-mac")!!.providers.filter { it.driver == "codex" }
        val screen = Beta25TestScreen {
            GoatNativeTheme {
                val state by accounts.uiState.collectAsState()
                ProviderAccountDialogs(state, accounts)
            }
        }
        try {
            accounts.openAdd("preview-mac", "Mac Studio", "codex")
            screen.settle()
            assertTrue(screen.texts().toString(), screen.has("Codex · Mac Studio"))
            assertTrue("a name is optional", screen.isEnabled("Add account"))
            screen.type("Work")
            screen.click("Color ${PROVIDER_ACCOUNT_COLORS[1]}")
            screen.click("Add account")
            runCurrent()
            assertEquals(listOf("Codex", "Work"), codex().map { it.displayName })
            assertEquals(PROVIDER_ACCOUNT_COLORS[1], codex().last().accentColor)
            assertTrue("sign-in started", codex().last().effectiveAuthState.isActive)

            accounts.openEdit("preview-mac", "Mac Studio", codex().last())
            screen.settle()
            screen.type("Office")
            screen.click("Save")
            runCurrent()
            assertEquals("Office", codex().last().displayName)

            accounts.requestRemove("preview-mac", "Mac Studio", codex().last())
            screen.settle()
            assertTrue(screen.texts().toString(), screen.has("Remove Office?"))
            screen.click("Remove")
            runCurrent()
            assertEquals(listOf("codex"), codex().map { it.instanceId })
        } finally {
            screen.close()
        }
    }
}
