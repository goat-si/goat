package si.goat.mobile.features.usage

import android.os.Looper
import androidx.activity.compose.setContent
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import java.time.ZoneId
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
import si.goat.mobile.MainActivity
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.UnboundGoatCoreClient
import si.goat.mobile.core.UsageLimitAccount
import si.goat.mobile.core.UsageLimitGroup
import si.goat.mobile.core.UsageLimitOriginKind
import si.goat.mobile.core.UsageProviderKind
import si.goat.mobile.ui.theme.GoatNativeTheme

/**
 * Pass-5 N6-107 verification: UsageAccountScreen surfaces not-attached and load error states
 * explicitly (with Retry on transient load failures) instead of misreporting them as
 * "This account is no longer reporting limits on the selected environments.".
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class UsageAccountScreenTest {

    @Before
    fun resetMainDispatcher() {
        Dispatchers.resetMain()
    }

    private val missingCopy = "This account is no longer reporting limits on the selected environments."

    @Test
    fun resolveUsageAccountDisplayStateDistinguishesNotAttachedErrorAndMissing() {
        val sampleAccount = UsageLimitAccount(
            key = "codex:alex",
            accountId = "acct-1",
            environmentId = "env-1",
            provider = UsageProviderKind.CODEX,
            displayName = "Alex",
        )
        val sampleDetail = ResolvedUsageAccountDetail(
            group = UsageLimitGroup(
                id = "group-codex",
                provider = UsageProviderKind.CODEX,
                origin = UsageLimitOriginKind.LOGIN,
                title = "Codex",
                accounts = listOf(sampleAccount),
            ),
            account = sampleAccount,
            selectedWindow = null,
        )

        assertEquals(
            UsageAccountDisplayState.Loading,
            resolveUsageAccountDisplayState(detail = null, isLoading = true, isNotAttached = false, errorMessage = null),
        )
        assertEquals(
            UsageAccountDisplayState.Ready(sampleDetail),
            resolveUsageAccountDisplayState(detail = sampleDetail, isLoading = false, isNotAttached = false, errorMessage = "stale"),
        )
        assertEquals(
            UsageAccountDisplayState.NotAttached(GoatCoreClient.USAGE_NOT_ATTACHED_REASON),
            resolveUsageAccountDisplayState(detail = null, isLoading = false, isNotAttached = true, errorMessage = null),
        )
        assertEquals(
            UsageAccountDisplayState.Error("Host unreachable"),
            resolveUsageAccountDisplayState(detail = null, isLoading = false, isNotAttached = false, errorMessage = "Host unreachable"),
        )
        assertEquals(
            UsageAccountDisplayState.MissingAccount,
            resolveUsageAccountDisplayState(detail = null, isLoading = false, isNotAttached = false, errorMessage = null),
        )
    }

    @OptIn(ExperimentalComposeUiApi::class)
    @Test
    fun accountContentRendersNotAttachedErrorWithRetryAndMissingStateAccurately() {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        try {
            val activity = controller.get()
            lateinit var root: RootForTest

            var useScreenMode by mutableStateOf(false)
            var currentNotAttached by mutableStateOf(true)
            var currentError by mutableStateOf<String?>(GoatCoreClient.USAGE_NOT_ATTACHED_REASON)
            var currentRetry by mutableStateOf<(() -> Unit)?>(null)
            var retryClicks = 0

            activity.setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                    if (useScreenMode) {
                        UsageAccountScreen(
                            coreClient = UnboundGoatCoreClient(),
                            accountKey = "codex:alex",
                            windowId = null,
                            windowKind = null,
                            environmentIds = null,
                            onNavigateBack = {},
                            clock = { 1_797_645_300_000L },
                            zoneId = ZoneId.of("UTC"),
                        )
                    } else {
                        UsageAccountContent(
                            detail = null,
                            nowEpochMs = 1_797_645_300_000L,
                            zoneId = ZoneId.of("UTC"),
                            isLoading = false,
                            isNotAttached = currentNotAttached,
                            errorMessage = currentError,
                            onNavigateBack = {},
                            onRetry = currentRetry,
                        )
                    }
                }
            }
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(500))

            // 1. Not-attached state shows unavailable reason, not missing-account copy or Retry.
            currentRetry = { retryClicks += 1 }
            val notAttachedNodes = collectSemanticsNodes { root }
            assertTrue(hasText(notAttachedNodes, GoatCoreClient.USAGE_NOT_ATTACHED_REASON))
            assertFalse(hasText(notAttachedNodes, missingCopy))
            assertFalse(hasText(notAttachedNodes, "Retry"))

            // 2. Load error shows errorMessage + clickable Retry button, not missing-account copy.
            currentNotAttached = false
            currentError = "Could not load usage telemetry."
            currentRetry = { retryClicks += 1 }
            val errorNodes = collectSemanticsNodes { root }
            assertTrue(hasText(errorNodes, "Could not load usage telemetry."))
            assertFalse(hasText(errorNodes, missingCopy))
            clickNodeWithText(errorNodes, "Retry")
            assertEquals(1, retryClicks)

            // 3. Cleanly loaded with no matching account shows missing-account copy.
            currentError = null
            currentRetry = null
            val missingNodes = collectSemanticsNodes { root }
            assertTrue(hasText(missingNodes, missingCopy))

            // 4. End-to-end UsageAccountScreen with UnboundGoatCoreClient shows not-attached reason.
            useScreenMode = true
            val unboundNodes = collectSemanticsNodes { root }
            assertTrue(hasText(unboundNodes, GoatCoreClient.USAGE_NOT_ATTACHED_REASON))
            assertFalse(hasText(unboundNodes, missingCopy))
        } finally {
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(500))
        }
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun collectSemanticsNodes(rootProvider: () -> RootForTest): List<SemanticsNode> {
        Snapshot.sendApplyNotifications()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(500))
        val root = rootProvider()
        root.measureAndLayoutForTest()
        fun walk(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::walk)
        return walk(root.semanticsOwner.rootSemanticsNode)
    }

    private fun labelsOf(node: SemanticsNode): List<String> {
        val text = node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
        val desc = node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
        return text + desc
    }

    private fun hasText(nodes: List<SemanticsNode>, text: String): Boolean =
        nodes.any { node -> labelsOf(node).any { it == text } }

    private fun clickNodeWithText(nodes: List<SemanticsNode>, text: String) {
        val node = nodes.first { n ->
            n.config.getOrNull(SemanticsActions.OnClick)?.action != null &&
                labelsOf(n).any { it == text }
        }
        assertTrue(node.config[SemanticsActions.OnClick].action!!.invoke())
    }
}
