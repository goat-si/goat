package si.goat.mobile

import android.content.Intent
import android.net.Uri
import java.io.File
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.ffi.RustRemoteCommandGateFlags
import si.goat.mobile.core.rpc.LiveGoatCoreClientFrames
import si.goat.mobile.core.rpc.MobileWireFfi
import si.goat.mobile.features.settings.bot.ConnectorOAuthOutcome
import si.goat.mobile.features.settings.bot.ConnectorOAuthReturns

/** What the Beta .24 lanes only do together, and what the app keeps in step with the Rust client on goat2 (#7061, #7062). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta24integration"])
class Beta24IntegrationWiringTest {
    @Before
    fun setUp() = ConnectorOAuthReturns.resetForTests()

    @After
    fun tearDown() = ConnectorOAuthReturns.resetForTests()

    private val repoRoot: File by lazy {
        generateSequence(File(System.getProperty("user.dir") ?: ".").canonicalFile) { it.parentFile }
            .first { File(it, "apps/mobile-android/app/build.gradle.kts").isFile }
    }

    private fun source(path: String) = File(repoRoot, path).readText()

    // ---- GP-05: a connector sign-in that comes back from the browser ----

    @Test
    fun aConnectorSignInThatReturnsFromTheBrowserReachesTheConnectorsPage() {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        try {
            for (scheme in listOf("goat2-preview", "goat2-native")) {
                ConnectorOAuthReturns.expect("https://accounts.example.com/authorize?client_id=c&state=st-$scheme")
                controller.newIntent(
                    Intent(Intent.ACTION_VIEW, Uri.parse("$scheme://oauth/connector-callback?state=st-$scheme&result=cancelled")),
                )
                val returned = ConnectorOAuthReturns.result.value
                assertEquals("$scheme: the page can say how the sign-in ended", ConnectorOAuthOutcome.CANCELLED, returned?.outcome)
                assertEquals("st-$scheme", returned?.state)
                ConnectorOAuthReturns.resetForTests()
            }
            controller.newIntent(Intent(Intent.ACTION_VIEW, Uri.parse("goat2-preview://oauth/connector-callback?state=someone-else&result=error")))
            assertNull("A sign-in this phone did not start says nothing", ConnectorOAuthReturns.result.value)
        } finally {
            controller.pause().stop().destroy()
        }
    }

    // ---- #7061 and #7062: the Kotlin copies of the Rust tables ----

    @Test
    fun everyRemoteGateFlagCrossesTheRustBoundaryInBothDirections() {
        val mappers = source(
            "apps/mobile-android/app/src/uniffiDirect/java/si/goat/mobile/core/ffi/DirectWave19RoutingAndDeliveryMappers.kt",
        )
        val rustRecord = source("crates/goat2-client-ffi/src/rpc_ffi.rs")
            .substringAfter("pub struct FfiRemoteCommandGateFlags {").substringBefore("\n}")
        val rustFields = Regex("pub (\\w+):").findAll(rustRecord)
            .map { field -> field.groupValues[1].replace(Regex("_(\\w)")) { it.groupValues[1].uppercase() } }.toSet()
        val kotlinFields = RustRemoteCommandGateFlags::class.java.declaredFields
            .map { it.name }.filter { it.startsWith("remote") }.toSet()
        assertEquals("The Kotlin record has the fields of the Rust one", rustFields, kotlinFields)
        for ((direction, body) in listOf(
            "to Rust" to mappers.substringAfter("fun toFfiGateFlags(").substringBefore("\n    )"),
            "from Rust" to mappers.substringAfter("fun mapGateFlags(").substringBefore("\n    )"),
        )) {
            // The generated record gives a new flag a default, so a forgotten one compiles and is silently off.
            assertEquals("Flags lost on the way $direction", emptySet<String>(), rustFields.filterNot { "$it = v.$it," in body }.toSet())
        }
    }

    @Test
    fun theKnownHostFramesAreTheOnesOfTheRustClient() {
        val rust = source("crates/goat2-client-core/src/ingest/types.rs")
            .substringAfter("pub const fn wire_type(self)").substringBefore("\n    }")
        val wireTypes = Regex("Self::\\w+ => \"(\\w+)\"").findAll(rust).map { it.groupValues[1] }.toList()
        assertTrue("The table was found: ${wireTypes.size}", wireTypes.size > 80)
        assertEquals(wireTypes, LiveGoatCoreClientFrames.knownHostFrameWireTypes())
    }

    @Test
    fun theBranchingFramesAreTheOnesRustGates() {
        val gated = source("crates/goat2-client-core/src/rpc/remote_gates_tables.rs")
            .substringAfter("pub const CLIENT_FRAME_MACHINE_SCOPED_REFUSED: &[&str] = &[").substringBefore("];")
            .let { table -> Regex("\"(\\w+)\"").findAll(table).map { it.groupValues[1] }.toSet() }
        val open = RustRemoteCommandGateFlags(remoteConversationBranching = true)
        val closed = RustRemoteCommandGateFlags()
        assertEquals(
            "A phone may never send checkpoint_redo (phone_policy.rs), and every other gated frame opens with the flag",
            gated - "checkpoint_redo",
            gated.filter { MobileWireFfi.methodSupportsRemoteMachineWithGates(it, open) }.toSet(),
        )
        assertEquals(emptyList<String>(), gated.filter { MobileWireFfi.methodSupportsRemoteMachineWithGates(it, closed) })
    }
}
