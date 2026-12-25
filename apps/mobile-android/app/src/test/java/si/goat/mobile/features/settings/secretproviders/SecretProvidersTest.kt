package si.goat.mobile.features.settings.secretproviders

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import java.io.File
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.SettingsSuiteRoutes
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.navigation.GoatRouteName

/** The 1Password accounts of a computer: the frames, and what a removal asks first. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SecretProvidersTest {
    private val work = OnePasswordAccount("work", account = "team.1password.com")
    private val sent = mutableListOf<JSONObject>()
    private val replies = ArrayDeque<CoreValueResult<String>>()
    private var advertised: Boolean? = true
    private var route: Pair<String, JSONObject?>? = "env-mini" to null

    @After
    fun tearDown() = OnePasswordAccounts.clearForTests()

    private fun client() = LiveSecretProvidersClient("env-studio", { route }, { advertised }) { _, params, _, _ -> sent += params; replies.removeFirst() }
    private fun request(index: Int = sent.lastIndex) = sent[index].getJSONObject("request")

    private fun reply(vararg accounts: OnePasswordAccount, revision: String = "r1", extra: String = ""): CoreValueResult<String> {
        val list = accounts.joinToString { it.toJson().toString() }
        return CoreValueResult.Success("""{"secretProviders":{"revision":"$revision","accounts":[$list]$extra}}""")
    }

    private fun fixture(path: String): JSONObject {
        val fixtures = "crates/goat2-contracts/tests/fixtures"
        val root = generateSequence(File("").absoluteFile) { it.parentFile }.first { File(it, fixtures).isDirectory }
        return JSONObject(File(root, "$fixtures/$path").readText())
    }

    private fun values(json: JSONObject): Map<String, Any> = json.keys().asSequence().associateWith { key -> json.get(key).let { if (it is JSONObject) values(it) else it } }

    @Test
    fun theFramesAreThoseOfTheContract() = runTest {
        repeat(5) { replies += reply(work) }
        val client = client()
        client.list()
        client.remove("work", "abc", inUseConfirmed = true)
        client.test("work")
        client.whereUsed("work")
        listOf("list", "remove", "test", "where_used").forEachIndexed { index, name ->
            assertEquals(values(fixture("secret_providers_request/$name.json")), values(request(index)))
        }
        client.set(work.copy(label = "Team"), "abc")
        assertEquals(
            mapOf("op" to "set", "revision" to "abc", "account" to mapOf("id" to "work", "account" to "team.1password.com", "label" to "Team")),
            values(request()),
        )
        val basic = parseSecretProvidersReply(fixture("secret_providers_reply/basic.json"))!!
        assertEquals(SecretProvidersReply("abc", listOf(work), listOf(ProviderUse(ProviderUseKind.PROJECT, "Shop")), ProviderTestResult.OK), basic)
    }

    @Test
    fun anUnknownKindOfUseAndAnUnknownResultAreShownPlainly() {
        val json = JSONObject("""{"revision":"a","accounts":[{"id":"x"},{"id":"work","account":"a.com"}],"uses":[{"kind":"robot","name":"Rover"},{"kind":"mcp_server","name":"files"}],"test":"later"}""")
        val reply = parseSecretProvidersReply(json)!!
        assertEquals(listOf("work"), reply.accounts.map { it.id })
        assertEquals(ProviderTestResult.FAILED, reply.test)
        for ((locale, server) in mapOf("ko" to "MCP 서버 · files", "en" to "MCP server · files", "ja" to "MCP サーバー · files")) {
            RuntimeEnvironment.setQualifiers(locale)
            val text = SecretProvidersText(ApplicationProvider.getApplicationContext<Context>().resources)
            assertEquals(listOf("Rover", server), reply.uses!!.map(text::use))
        }
        assertNull(parseSecretProvidersReply(JSONObject("{}")))
    }

    @Test
    fun anAccountInUseIsRemovedOnlyAfterASecondYes() = runTest {
        val controller = SecretProvidersController(client())
        replies += reply(work)
        controller.load()
        controller.askToRemove(work)
        assertEquals("asking sent something", 1, sent.size)
        replies += reply(work, revision = "r2", extra = ""","uses":[{"kind":"project","name":"Shop"}]""")
        assertFalse(controller.confirmRemoval())
        assertEquals(listOf(work), controller.accounts)
        assertEquals(listOf(ProviderUse(ProviderUseKind.PROJECT, "Shop")), controller.removal!!.uses)
        replies += reply(revision = "r3")
        assertTrue(controller.confirmRemoval())
        assertEquals(listOf(false, true), listOf(request(1), request(2)).map { it.getBoolean("inUseConfirmed") })
        assertEquals("r2", request().getString("revision"))
        assertTrue(controller.accounts!!.isEmpty() && controller.removal == null && controller.problem == null)
    }

    @Test
    fun sayingNoToThePlacesRemovesNothing() = runTest {
        val controller = SecretProvidersController(client())
        replies += reply(work)
        controller.load()
        controller.askToRemove(work)
        replies += reply(work, extra = ""","uses":[{"kind":"project","name":"Shop"}]""")
        controller.confirmRemoval()
        controller.cancelRemoval()
        assertFalse(controller.confirmRemoval())
        assertEquals(2, sent.size)
    }

    @Test
    fun aChangeMadeElsewhereShowsTheNewListFirst() = runTest {
        val controller = SecretProvidersController(client())
        replies += reply(work)
        controller.load()
        replies += CoreValueResult.Failure("changed", errorCode = "conflict")
        replies += reply(work, work.copy(id = "home"), revision = "r9")
        assertFalse(controller.save(work.copy(vault = "Shared"), isNew = false))
        assertEquals(ProvidersProblem.CHANGED, controller.problem)
        assertEquals(listOf("work", "home"), controller.accounts!!.map { it.id })
        replies += reply(work)
        assertTrue(controller.save(work.copy(vault = "Shared"), isNew = false))
        assertEquals("r9", request().getString("revision"))
    }

    @Test
    fun mistakesAreFoundBeforeAnythingIsSent() = runTest {
        val controller = SecretProvidersController(client())
        replies += reply(work)
        controller.load()
        val mistakes = mapOf(
            work to ProvidersProblem.INVALID_ID, work.copy(id = "has space") to ProvidersProblem.INVALID_ID,
            work.copy(id = "a", account = "a b") to ProvidersProblem.INVALID_ACCOUNT,
            work.copy(id = "a", label = "x".repeat(65)) to ProvidersProblem.INVALID_LABEL,
            work.copy(id = "a", vault = "--flag") to ProvidersProblem.INVALID_VAULT,
        )
        for ((account, problem) in mistakes) {
            assertFalse(controller.save(account, isNew = true))
            assertEquals(problem, controller.problem)
        }
        assertEquals(1, sent.size)
    }

    @Test
    fun aComputerThatCannotAnswerSaysWhy() = runTest {
        val controller = SecretProvidersController(client())
        val codes = mapOf(
            "permission_denied" to ProvidersProblem.NOT_ALLOWED, "unavailable" to ProvidersProblem.DAMAGED_FILE,
            "remote_unsupported" to ProvidersProblem.NOT_SUPPORTED, "invalid_request" to ProvidersProblem.NOT_ACCEPTED, "x" to ProvidersProblem.FAILED,
        )
        for ((code, problem) in codes) {
            replies += CoreValueResult.Failure("no", errorCode = code)
            controller.load()
            assertEquals(problem, controller.problem)
        }
        replies += CoreValueResult.Failure("timeout", isUnavailable = true, errorCode = "rpc_outcome_unknown")
        controller.load()
        assertEquals(ProvidersProblem.OFFLINE, controller.problem)
        sent.clear()
        advertised = false
        controller.load()
        assertEquals(ProvidersProblem.NOT_SUPPORTED, controller.problem)
        route = null
        controller.load()
        assertEquals(ProvidersProblem.OFFLINE, controller.problem)
        assertTrue(sent.isEmpty() && controller.accounts == null)
    }

    @Test
    fun theAccountsBecomeSourcesOfThatComputerOnly() = runTest {
        replies += reply(work)
        client().list()
        assertEquals(listOf(work), OnePasswordAccounts.of("env-studio"))
        assertTrue(OnePasswordAccounts.of("env-mini").isEmpty())
    }

    @Test
    fun thePageHasARouteForOneComputer() {
        val route = SettingsSuiteRoutes.goatRoute(SettingsTarget.SecretProviders("env-studio"))!!
        assertEquals(GoatRouteName.SettingsSecretProviders to "env-studio", route.name to SettingsSuiteRoutes.environmentIdOf(route))
    }
}
