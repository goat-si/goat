package si.goat.mobile.features.usage

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import java.time.ZoneId
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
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
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class UsageAccountScreenTest {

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

    @Test
    fun accountContentRendersNotAttachedErrorWithRetryAndMissingStateAccurately() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()

        // 1. Not-attached state shows unavailable reason, not missing-account copy or Retry.
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                UsageAccountContent(
                    detail = null,
                    nowEpochMs = 1_797_645_300_000L,
                    zoneId = ZoneId.of("UTC"),
                    isLoading = false,
                    isNotAttached = true,
                    errorMessage = GoatCoreClient.USAGE_NOT_ATTACHED_REASON,
                    onNavigateBack = {},
                    onRetry = {},
                )
            }
        }
        val notAttachedNodes = collectSemanticsNodes(activity.window.decorView)
        assertTrue(hasText(notAttachedNodes, GoatCoreClient.USAGE_NOT_ATTACHED_REASON))
        assertFalse(hasText(notAttachedNodes, missingCopy))
        assertFalse(hasText(notAttachedNodes, "Retry"))

        // 2. Load error shows errorMessage + clickable Retry button, not missing-account copy.
        var retryClicks = 0
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                UsageAccountContent(
                    detail = null,
                    nowEpochMs = 1_797_645_300_000L,
                    zoneId = ZoneId.of("UTC"),
                    isLoading = false,
                    isNotAttached = false,
                    errorMessage = "Could not load usage telemetry.",
                    onNavigateBack = {},
                    onRetry = { retryClicks += 1 },
                )
            }
        }
        val errorNodes = collectSemanticsNodes(activity.window.decorView)
        assertTrue(hasText(errorNodes, "Could not load usage telemetry."))
        assertFalse(hasText(errorNodes, missingCopy))
        clickNodeWithText(errorNodes, "Retry")
        assertEquals(1, retryClicks)

        // 3. Cleanly loaded with no matching account shows missing-account copy.
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                UsageAccountContent(
                    detail = null,
                    nowEpochMs = 1_797_645_300_000L,
                    zoneId = ZoneId.of("UTC"),
                    isLoading = false,
                    isNotAttached = false,
                    errorMessage = null,
                    onNavigateBack = {},
                )
            }
        }
        val missingNodes = collectSemanticsNodes(activity.window.decorView)
        assertTrue(hasText(missingNodes, missingCopy))

        // 4. End-to-end UsageAccountScreen with UnboundGoatCoreClient shows not-attached reason.
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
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
            }
        }
        val unboundNodes = collectSemanticsNodes(activity.window.decorView)
        assertTrue(hasText(unboundNodes, GoatCoreClient.USAGE_NOT_ATTACHED_REASON))
        assertFalse(hasText(unboundNodes, missingCopy))

        controller.pause().stop().destroy()
        shadowOf(Looper.getMainLooper()).idle()
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun collectSemanticsNodes(root: View): List<SemanticsNode> {
        shadowOf(Looper.getMainLooper()).idle()
        val roots = mutableListOf<ViewRootForTest>()
        fun walk(view: View) {
            if (view is ViewRootForTest) roots += view
            if (view is ViewGroup) {
                for (i in 0 until view.childCount) walk(view.getChildAt(i))
            }
        }
        walk(root)
        return roots.flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }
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
