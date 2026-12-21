package si.goat.mobile.ui.features

import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import java.util.Calendar
import java.util.TimeZone
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.resetMain
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.features.pairing.pairing.ConnectionPhase
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.features.pairing.pairing.PullRequestRouting
import si.goat.mobile.features.pairing.pairing.SavedEnvironment
import si.goat.mobile.features.pairing.fleet.FleetMachineStatus
import si.goat.mobile.features.pairing.fleet.FleetMachineSummary
import si.goat.mobile.features.pairing.fleet.FleetSwitcherSheetContent
import si.goat.mobile.features.pairing.flow.IncomingPenLinkCard
import si.goat.mobile.features.pairing.flow.PairingViewCard
import si.goat.mobile.features.pairing.flow.PullRequestRoutingSection
import si.goat.mobile.features.inbox.snooze.CustomSnoozeCard
import si.goat.mobile.designsystem.theme.GoatNativeTheme

@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi")
class Wave2BSheetsComposeTest {
    private lateinit var root: RootForTest

    @Before
    fun useAndroidMain() {
        Dispatchers.resetMain()
    }

    private fun idle(measure: Boolean = true) {
        val main = shadowOf(Looper.getMainLooper())
        main.idleFor(Duration.ofMillis(300))
        // LazyColumn subcomposes newly keyed items during Compose's measure/layout pass,
        // which Robolectric's looper idle alone does not flush after a state recomposition.
        if (measure && ::root.isInitialized) {
            root.measureAndLayoutForTest()
            main.idle()
        }
    }

    private fun nodes(): List<SemanticsNode> {
        fun collect(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::collect)
        return collect(root.semanticsOwner.rootSemanticsNode)
    }

    private fun SemanticsNode.texts(): List<String> =
        config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }

    private fun SemanticsNode.descriptions(): List<String> =
        config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

    private fun allTexts(): List<String> = nodes().flatMap { it.texts() }

    private fun clickTextOrDesc(label: String) {
        val target = nodes().first { node ->
            (label in node.texts() || label in node.descriptions()) &&
                node.config.getOrNull(SemanticsActions.OnClick) != null
        }
        assertTrue("Expected click action for $label", target.config[SemanticsActions.OnClick].action!!.invoke())
        idle()
    }

    private fun mount(dark: Boolean = false, content: @Composable () -> Unit, verify: () -> Unit) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme(darkTheme = dark) { content() }
            }
            idle()
            verify()
        } finally {
            controller.pause().stop().destroy()
            idle(measure = false)
        }
    }

    @Test
    fun fleetSwitcherMatchesAllAndNeedsYouScreenshotsAndCallbacks() {
        val demoMac = FleetMachineSummary(
            environmentId = "env-demo",
            label = "Demo Mac",
            status = FleetMachineStatus.ONLINE,
            waitingCount = 2,
        )
        var pinnedId: String? = null
        var pairedCount = 0

        mount(
            content = {
                FleetSwitcherSheetContent(
                    machines = listOf(demoMac),
                    selectedEnvironmentId = null,
                    recentIds = listOf("env-demo"),
                    onClose = {},
                    onSelectMachine = {},
                    onPairMachine = { pairedCount++ },
                    onTogglePin = { pinnedId = it },
                )
            },
        ) {
            val texts = allTexts()
            assertTrue(texts.toString(), "Machines" in texts)
            assertTrue(texts.toString(), "1/1" in texts)
            assertTrue(texts.toString(), "All machines" in texts)
            assertTrue(texts.toString(), "1 of 1 online" in texts)
            assertTrue(texts.toString(), "Recent" in texts)
            assertTrue(texts.toString(), "Demo Mac" in texts)
            assertTrue(texts.toString(), "Needs you \u00b7 2" in texts)
            assertTrue(texts.toString(), "Pair machine" in texts)

            clickTextOrDesc("Needs you 1")
            val filteredTexts = allTexts()
            assertFalse(filteredTexts.toString(), "Recent" in filteredTexts)
            assertFalse(filteredTexts.toString(), "1 of 1 online" in filteredTexts)
            assertTrue(filteredTexts.toString(), "Demo Mac" in filteredTexts)

            clickTextOrDesc("Pin Demo Mac")
            assertEquals("env-demo", pinnedId)

            clickTextOrDesc("Pair machine")
            assertEquals(1, pairedCount)
        }
    }

    @Test
    fun customSnoozeCardDefaultsToOneHourAndSupportsDurationStepper() {
        val fixedNow = Calendar.getInstance(TimeZone.getTimeZone("UTC")).apply {
            clear()
            set(2026, Calendar.DECEMBER, 19, 11, 0, 0)
        }.timeInMillis
        val snoozedValues = mutableListOf<String>()
        var closedCount = 0

        mount(
            content = {
                CustomSnoozeCard(
                    onClose = { closedCount++ },
                    onSnooze = { snoozedValues += it },
                    nowProvider = { fixedNow },
                    is24HourOverride = false,
                )
            },
        ) {
            val texts = allTexts()
            assertTrue(texts.toString(), "Custom snooze" in texts)
            assertTrue(texts.toString(), "Date and time" in texts)
            assertTrue(texts.toString(), "Duration" in texts)
            assertTrue(texts.toString(), "Today" in texts)

            clickTextOrDesc("Duration")
            assertTrue(allTexts().toString(), "2" in allTexts())
            assertTrue(allTexts().toString(), "Hours" in allTexts())

            clickTextOrDesc("Increase duration")
            assertTrue(allTexts().toString(), "3" in allTexts())

            clickTextOrDesc("Minutes")
            clickTextOrDesc("Snooze")
            assertEquals(1, snoozedValues.size)
            assertEquals("2026-12-19T11:03:00Z", snoozedValues.single())
            assertEquals(1, closedCount)
        }
    }

    @Test
    fun pairUnverifiedInviteAndVerificationCodeMatchScreenshots() {
        var confirmed = 0
        var cancelled = 0
        mount(
            content = {
                IncomingPenLinkCard(
                    machine = "e67wk2tivgq2fit45pnlc5px6i",
                    inspecting = false,
                    valid = true,
                    disabled = false,
                    onConfirm = { confirmed++ },
                    onCancel = { cancelled++ },
                )
            },
        ) {
            val texts = allTexts()
            assertTrue(texts.toString(), "Pair with this machine?" in texts)
            assertTrue(texts.toString(), "Unverified machine \u00b7 e67wk2tivgq2fit45pnlc5px6i" in texts)
            assertTrue(texts.toString(), "Continue pairing" in texts)
            assertTrue(texts.toString(), "Cancel" in texts)
            clickTextOrDesc("Continue pairing")
            assertEquals(1, confirmed)
            clickTextOrDesc("Cancel")
            assertEquals(1, cancelled)
        }

        mount(
            content = {
                PairingViewCard(
                    view = PenPairingView.Code("066687"),
                    error = null,
                    confirmedMachine = "4olsy7yp6z2mwbd6kgm4zo7pki",
                    onChangeCodeInput = {},
                    onScanAgain = {},
                    onCancelPairing = {},
                    onDiscardPending = {},
                    onResume = null,
                    onOpenSettings = {},
                    onEnableNotifications = {},
                    onDone = null,
                )
            },
        ) {
            val texts = allTexts()
            assertTrue(texts.toString(), "Verification code" in texts)
            assertTrue(texts.toString(), "066 687" in texts)
            assertTrue(
                texts.toString(),
                "Confirm this 6-digit code matches machine 4olsy7yp6z2mwbd6kgm4zo7pki, then approve in GOAT Desktop." in texts,
            )
            assertTrue(texts.toString(), "Cancel" in texts)
        }
    }

    @Test
    fun pullRequestRoutingSectionRendersSavedEnvironmentAndExpandsOptions() {
        val env = SavedEnvironment(
            environmentId = "env-demo",
            label = "Demo Mac",
            displayUrl = "",
            statusText = "Connected",
            phase = ConnectionPhase.CONNECTED,
            pullRequestRouting = PullRequestRouting.OFF,
            pullRequestRoutingConfigurable = true,
        )
        var selectedRouting: PullRequestRouting? = null
        mount(
            content = {
                PullRequestRoutingSection(
                    environments = listOf(env),
                    expandedEnvironmentId = "env-demo",
                    onToggleEnvironment = {},
                    isReady = true,
                    saving = false,
                    onSelectRouting = { _, routing -> selectedRouting = routing },
                )
            },
        ) {
            val texts = allTexts()
            assertTrue(texts.toString(), "Pull request routing" in texts)
            assertTrue(texts.toString(), "Demo Mac" in texts)
            assertTrue(texts.toString(), "Saved environment" in texts)
            assertTrue(texts.toString(), "Read PRs" in texts)
            assertTrue(texts.toString(), "Read and act" in texts)
            clickTextOrDesc("Read PRs")
            assertEquals(PullRequestRouting.READ, selectedRouting)
        }
    }
}
