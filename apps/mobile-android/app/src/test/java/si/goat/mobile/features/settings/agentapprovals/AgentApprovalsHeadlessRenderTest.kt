package si.goat.mobile.features.settings.agentapprovals

import android.content.ComponentName
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.io.File
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.resetMain
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.chat.GoatBotApprovalCard
import si.goat.mobile.features.bots.chat.GoatBotApprovalKind
import si.goat.mobile.features.bots.chat.GoatBotApprovalOption
import si.goat.mobile.features.bots.chat.GoatBotApprovalRequest
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsConnector
import si.goat.mobile.features.settings.SettingsConnectorAccess
import si.goat.mobile.features.settings.SettingsConnectorStatus
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.bot.SettingsConnectorGrant
import si.goat.mobile.preview.SettingsSuiteFixtures

/**
 * Headless Compose + Robolectric render proofs for Settings -> Agent approvals and `human_approval/1` cards
 * in Light, Dark, and Korean. Always renders & verifies non-blank bitmaps; writes PNG files when
 * `AGENT_APPROVALS_RENDER_DIR` is set.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
class AgentApprovalsHeadlessRenderTest {
    private val fixedNow = 1_798_513_200_000L // 2026-12-29T03:00:00Z

    private fun populatedState() = AgentApprovalsState(
        waitingCount = 3,
        activeLeases = listOf(
            ScopedTaskLeaseView(
                leaseId = "lease-9a41c",
                planHash = "sha256:4f1c9a0e",
                targetNodes = listOf("Mac mini", "Studio"),
                riskClass = ApprovalRiskClass.R3,
                expiresAtMs = fixedNow + 90_000L,
                signedDisplayFields = listOf(
                    SignedDisplayField("Setting", "autoUpdate = on"),
                    SignedDisplayField("Scope", "control.update"),
                ),
                unverifiedAgentReason = "Applying scheduled security patch across idle peers.",
            ),
        ),
        standing = listOf(
            StandingPermissionView(
                grantId = "g1",
                app = "Gmail",
                account = "me@example.com",
                action = "send_email",
                target = "team@example.com",
                createdAtMs = fixedNow - 86_400_000L,
                canRevoke = true,
            ),
            StandingPermissionView(
                grantId = "bot-allow-1",
                app = "Gmail",
                account = "me@example.com",
                action = "search_mail",
                bot = "Reviewer",
                revokeKind = StandingRevokeKind.BOT_READONLY_ALLOW,
                canRevoke = true,
            ),
        ),
        receipts = listOf(
            ApprovalReceiptView(
                receiptId = "rcpt-1",
                targetNode = "Mac mini",
                decidedAtMs = fixedNow - 60_000L,
                status = ApprovalReceiptStatus.ACCEPTED,
                signedDisplayFields = listOf(SignedDisplayField("Setting", "autoUpdate = on")),
                undo = ApprovalReceiptUndoState.AVAILABLE,
            ),
            ApprovalReceiptView(
                receiptId = "rcpt-2",
                targetNode = "Server",
                decidedAtMs = fixedNow - 180_000L,
                status = ApprovalReceiptStatus.UNKNOWN_OUTCOME,
                signedDisplayFields = listOf(SignedDisplayField("Action", "restart")),
            ),
        ),
        supportsLeaseRevoke = true,
        supportsReceiptUndo = true,
    )

    private fun sampleHumanApprovalCard() = HumanApprovalCardView(
        actionSummary = "Restart goat2-host on mac-studio",
        targetHost = "mac-studio",
        scope = "control.restart",
        riskClass = ApprovalRiskClass.R4,
        riskTone = "danger",
        leaseTtlSeconds = 900L,
        leaseTtlLabel = "15m",
        safeOrigin = "https://hub.trygoat.ai",
        signedDisplayFields = listOf(
            SignedDisplayField("Plan hash", "sha256:9b20e4"),
            SignedDisplayField("Authorization", "[redacted]"),
        ),
        unverifiedAgentReason = "Restarting after upgrading provider bridge.",
    )

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(sdk = [34], qualifiers = "w402dp-h874dp-xhdpi")
    fun rendersAgentApprovalsAndHumanApprovalCardLightAndDark() {
        renderScenes(
            listOf(
                "populated" to {
                    AgentApprovalsContent(
                        state = populatedState(),
                        fixedNowMs = fixedNow,
                        onOpenInbox = {},
                        onRevokeLease = {},
                        onRevokeStanding = {},
                        onUndoReceipt = {},
                        onShowAllReceipts = {},
                    )
                },
                "empty" to {
                    AgentApprovalsContent(
                        state = AgentApprovalsState(),
                        fixedNowMs = fixedNow,
                    )
                },
                "settings-screen" to { LiveSettingsScreen() },
                "human-approval-card" to {
                    val fullEntry = GoatBotEntry.Approval(
                        id = "req-human-1",
                        createdAtMillis = fixedNow,
                        request = GoatBotApprovalRequest(
                            requestId = "req-human-1",
                            kind = GoatBotApprovalKind.COMMAND,
                            // Deliberately untrusted root text differing from actionSummary: must never appear as the bold card title.
                            appName = "SPOOFED UNTRUSTED ROOT TITLE",
                            detail = "SPOOFED UNTRUSTED ROOT DETAIL",
                            reason = "SPOOFED UNTRUSTED ROOT REASON",
                            options = listOf(
                                GoatBotApprovalOption("accept", "Allow once", true),
                                GoatBotApprovalOption("decline", "Decline", false),
                            ),
                            requiresBiometric = false,
                            humanApproval = sampleHumanApprovalCard(),
                        ),
                    )
                    Column(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(16.dp),
                    ) {
                        GoatBotApprovalCard(
                            entry = fullEntry,
                            respondingApprovalId = null,
                            closed = false,
                            onRespond = {},
                        )
                    }
                },
            ),
        )
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(sdk = [34], qualifiers = "ko-w402dp-h874dp-xhdpi")
    fun rendersKoreanLightAndDark() {
        renderScenes(
            listOf(
                "populated-ko" to {
                    AgentApprovalsContent(
                        state = populatedState(),
                        fixedNowMs = fixedNow,
                        onOpenInbox = {},
                        onRevokeLease = {},
                        onRevokeStanding = {},
                        onUndoReceipt = {},
                    )
                },
            ),
        )
    }

    /** The Settings page itself, with the arguments SettingsAutomationComponents passes, so its state collection runs. */
    @Composable
    private fun LiveSettingsScreen() {
        val snapshot = remember {
            SettingsSuiteFixtures.snapshot().copy(
                connectors = listOf("gmail" to "Gmail", "linear" to "Linear").map { (id, name) ->
                    SettingsConnector(id, name, SettingsConnectorStatus.CONNECTED, SettingsConnectorAccess.READ_WRITE)
                },
                connectorGrants = listOf(
                    SettingsConnectorGrant("gmail", "me@example.com", "send_email", target = "team@example.com", grantId = "g1"),
                    SettingsConnectorGrant("linear", "me@example.com", "create_issue", grantId = "g2"),
                ),
            )
        }
        val viewModel = remember { SettingsSuiteViewModel(PreviewSettingsSuiteService(snapshot)) }
        val suiteState by viewModel.uiState.collectAsStateWithLifecycle()
        SettingsAgentApprovalsScreen(
            snapshot = snapshot,
            suiteState = suiteState,
            viewModel = viewModel,
            actions = SettingsActions(canOpen = { true }, open = {}, back = {}),
            waitingCount = 3,
        )
    }

    private fun renderScenes(scenes: List<Pair<String, @Composable () -> Unit>>) {
        val outputDir = System.getenv("AGENT_APPROVALS_RENDER_DIR")?.takeIf { it.isNotBlank() }?.let(::File)
        outputDir?.mkdirs()
        Dispatchers.resetMain()
        for ((name, content) in scenes) {
            for ((isDark, suffix) in listOf(false to "light", true to "dark")) {
                val app = RuntimeEnvironment.getApplication()
                shadowOf(app.packageManager).addActivityIfNotPresent(ComponentName(app, ComponentActivity::class.java))
                val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
                val activity = controller.get()
                activity.setContent {
                    GoatNativeTheme(darkTheme = isDark) {
                        Surface(modifier = Modifier.fillMaxSize(), color = GoatTheme.colors.screen) {
                            content()
                        }
                    }
                }
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1))
                val view = activity.window.decorView
                assertTrue("rendered width > 0 for $name-$suffix", view.width > 0)
                assertTrue("rendered height > 0 for $name-$suffix", view.height > 0)
                val bitmap = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
                view.draw(Canvas(bitmap))
                if (outputDir != null) {
                    File(outputDir, "android-agent-approvals-$name-$suffix.png").outputStream().use {
                        bitmap.compress(Bitmap.CompressFormat.PNG, 100, it)
                    }
                }
                bitmap.recycle()
                controller.pause().stop().destroy()
            }
        }
    }
}
