package si.goat.mobile.features.settings.bot.connectapps

import java.util.Locale
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.SettingsSubScreen

/** The Connectors page in Settings: the sign-in client goes to the slot the computer reads (N4), and Connect apps opens from here. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h5000dp")
class ConnectorsPageGoogleClientTest {
    private var screen: TestScreen? = null
    private val language = Locale.getDefault()

    @Before fun english() = Locale.setDefault(Locale.ENGLISH)

    @After fun close() {
        screen?.close()
        Locale.setDefault(language)
    }

    private fun TestScope.page(computer: LiveComputer): TestScreen {
        computer.attach(this)
        return TestScreen {
            SettingsSubScreen(viewModel = computer.viewModel, route = SettingsRoute.CONNECTORS, actions = SettingsActions({ true }, {}, {}))
        }.also { screen = it }
    }

    @Test
    fun aGoogleAppIsSetUpWithItsClientAndNeverWithAnUnreadSlot() = runTest {
        val computer = LiveComputer(listOf("env-1" to "Mac Studio"))
        computer.snapshot = Wire.snapshot(Wire.connector("gmail", "needs_auth", "needs_auth")) { googleOpen() }
        val ui = page(computer)
        ui.await("the connector") { ui.has("INSTALLED CONNECTORS (1)") }
        assertFalse("A free text slot is offered: ${ui.texts()}", ui.canClick("Set secret"))
        ui.click("Set up Google client")
        ui.agreeToGoogle()
        ui.type("Client ID", " 123.apps.googleusercontent.com ")
        ui.click("Save and sign in")
        val sent = computer.posts("/api/connectors/vault-secret").single()
        assertEquals("oauth_client_id", sent.getString("slotName"))
        assertEquals("123.apps.googleusercontent.com", sent.getString("value"))
        assertEquals("The sign-in follows the saved client", "gmail", computer.posts("/api/connectors/oauth/login").single().getString("server"))
    }

    @Test
    fun theSecretIsOptionalAndGoesToItsOwnSlot() = runTest {
        val computer = LiveComputer(listOf("env-1" to "Mac Studio"))
        computer.snapshot = Wire.snapshot(Wire.connector("google-drive", "needs_auth", "needs_auth")) { googleOpen() }
        val ui = page(computer)
        ui.await("the connector") { ui.has("INSTALLED CONNECTORS (1)") }
        ui.click("Set up Google client")
        ui.agreeToGoogle()
        ui.type("Client ID", "123.apps.googleusercontent.com")
        ui.type("Client secret (if shown)", "GOCSPX-1")
        ui.click("Save and sign in")
        assertEquals(
            "The secret is there before the ID that needs it",
            listOf("oauth_client_secret", "oauth_client_id"),
            computer.posts("/api/connectors/vault-secret").map { it.getString("slotName") },
        )
    }

    @Test
    fun theSecretLeavesTheScreenEvenWhenTheComputerRefusesIt() = runTest {
        val computer = LiveComputer(listOf("env-1" to "Mac Studio"))
        computer.snapshot = Wire.snapshot(Wire.connector("google-drive", "needs_auth", "needs_auth")) { googleOpen() }
        computer.answers["/api/connectors/vault-secret"] = { 500 to "{}" }
        val ui = page(computer)
        ui.await("the connector") { ui.has("INSTALLED CONNECTORS (1)") }
        ui.click("Set up Google client")
        ui.agreeToGoogle()
        ui.type("Client ID", "123.apps.googleusercontent.com")
        ui.type("Client secret (if shown)", "GOCSPX-1")
        assertEquals(8, ui.fieldText("Client secret (if shown)")?.length)
        ui.click("Save and sign in")
        ui.await("the refusal") { ui.has("The computer didn't accept this for Google Drive.") }
        assertEquals("", ui.fieldText("Client secret (if shown)"))
        assertTrue(computer.posts("/api/connectors/oauth/login").isEmpty())
    }

    @Test
    fun anAppNobodyCanConnectOffersNoSignInHereEither() = runTest {
        val computer = LiveComputer(listOf("env-1" to "Mac Studio"))
        computer.snapshot = Wire.snapshot(Wire.connector("figma", "needs_auth", "needs_auth"))
        val ui = page(computer)
        ui.await("the connector") { ui.has("INSTALLED CONNECTORS (1)") }
        for (label in listOf("Sign in", "Use my own sign-in client", "Re-authenticate")) assertFalse(label, ui.canClick(label))
    }

    /** The question in front of every Google sign-in. */
    private fun TestScreen.agreeToGoogle() {
        await("the question") { has("Agree and connect") }
        assertFalse("Nothing goes on without the tick", canClick("Agree and connect"))
        clickContaining("I turned off the training setting")
        click("Agree and connect")
    }

    @Test
    fun thePagesOwnSignInButtonAsksFirstToo() = runTest {
        val computer = LiveComputer(listOf("env-1" to "Mac Studio"))
        computer.snapshot = Wire.snapshot(Wire.connector("gmail", "connected"), Wire.connector("linear", "needs_auth", "needs_auth")) { googleOpen() }
        val ui = page(computer)
        ui.await("the connectors") { ui.has("INSTALLED CONNECTORS (2)") }
        ui.click("Re-authenticate")
        ui.await("the question") { ui.has("Send Google data to") }
        assertTrue(computer.posts("/api/connectors/oauth/login").isEmpty())
        ui.click("Cancel")
        assertTrue(computer.posts("/api/connectors/oauth/login").isEmpty())
        ui.click("Back")
        ui.click("Close")
        ui.click("Sign in")
        ui.await("Linear's sign-in") { computer.posts("/api/connectors/oauth/login").isNotEmpty() }
        assertEquals("linear", computer.posts("/api/connectors/oauth/login").single().getString("server"))
    }

    @Test
    fun theServiceItselfRefusesAGoogleSignInWithoutTheQuestion() = runTest {
        val computer = LiveComputer(listOf("env-1" to "Mac Studio"))
        computer.snapshot = Wire.snapshot(Wire.connector("gmail", "needs_auth", "needs_auth")) { googleOpen() }
        computer.attach(this)
        computer.client.settingsSuite.loadSnapshot()
        val answer = computer.client.settingsSuite.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_OAUTH_LOGIN_PREFIX + "gmail"))
        assertTrue("$answer", answer is M4CResult.Failure)
        val sideways = computer.client.settingsSuite.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_RECONSENT_PREFIX + "gmail"))
        assertTrue("$sideways", sideways is M4CResult.Failure)
        assertTrue(computer.posts("/api/connectors/oauth/login").isEmpty())
    }

    @Test
    fun connectAppsOpensFromThePage() = runTest {
        val computer = LiveComputer(listOf("env-1" to "Mac Studio"))
        computer.snapshot = Wire.snapshot(Wire.connector("linear", "connected"))
        val ui = page(computer)
        ui.await("the page") { ui.has("Connect apps, ") }
        ui.clickContaining("Connect apps, ")
        ui.await("the apps") { ui.has("1 connected") && ui.has("Recommended") }
        ui.click("Close")
        assertFalse(ui.has("Recommended"))
    }
}
