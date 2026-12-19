package si.goat.mobile

import android.content.ClipData
import android.content.ClipboardManager
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.setContent
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.resetMain
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatStackEntry
import si.goat.mobile.ui.features.pairing.ClassifiedPairingInput
import si.goat.mobile.ui.features.pairing.PairingRouteHolder
import si.goat.mobile.ui.features.pairing.formatRejectedPairingInput
import si.goat.mobile.ui.theme.GoatNativeTheme
import si.goat.mobile.ui.workspace.GoatWorkspaceApp

/**
 * End-to-end Robolectric + Compose UI verification of N5-202:
 * [GoatWorkspaceApp] wraps [si.goat.mobile.navigation.GoatNavigationHost] with
 * [si.goat.mobile.features.cloudprojects.ProvideQrApprovalLauncher], so pushing the Pair route
 * supplies [si.goat.mobile.ui.features.pairing.LocalQrApprovalLauncher] to
 * [si.goat.mobile.ui.features.pairing.PairingRouteScreen] and hosts the 12G approval sheet above it.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w360dp-h800dp-xhdpi")
@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
class Wave12GShellQrLauncherTest {
    @Before
    fun useAndroidMain() = Dispatchers.resetMain()

    private val pubKeyHash = "10EoZztkvF3xo8nKwSIaTXZ9Uqhkf8_olLh7-Q7SA6c"
    private val challenge = "abcdefghijklmnopqrstuv"

    private fun meshQr(expSec: Long): String =
        "goat2-approve:mesh/v1?c=$challenge&p=$pubKeyHash&m=mesh_1&a=node_a&r=req_1234567890ab&e=$expSec"

    private fun idle(ms: Long = 500L) =
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(ms))

    private fun allWindowNodes(): List<SemanticsNode> {
        fun collect(node: SemanticsNode): List<SemanticsNode> =
            listOf(node) + node.children.flatMap(::collect)

        fun findRoots(view: View): List<RootForTest> = buildList {
            if (view is RootForTest) add(view)
            if (view is ViewGroup) {
                for (i in 0 until view.childCount) addAll(findRoots(view.getChildAt(i)))
            }
        }

        val global = Class.forName("android.view.WindowManagerGlobal")
        val instance = global.getMethod("getInstance").invoke(null)
        @Suppress("UNCHECKED_CAST")
        val views = global.getDeclaredField("mViews").apply { isAccessible = true }.get(instance) as List<View>
        return views.flatMap(::findRoots).flatMap { collect(it.semanticsOwner.rootSemanticsNode) }
    }

    private fun allText(nodes: List<SemanticsNode> = allWindowNodes()): List<String> =
        nodes.flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty().map { s -> s.text } }

    private fun clickButtonWithText(label: String) {
        val target = allWindowNodes().firstOrNull { node ->
            node.config.getOrNull(SemanticsActions.OnClick) != null &&
                label in node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
        }
        assertNotNull("Expected clickable node with text '$label'; saw texts=${allText()}", target)
        assertTrue("Click action for '$label' must succeed", target!!.config[SemanticsActions.OnClick].action!!.invoke())
    }

    private fun setClipboard(activity: MainActivity, text: String) {
        val clipboard = activity.getSystemService(ClipboardManager::class.java)
        assertNotNull("ClipboardManager must be available", clipboard)
        clipboard!!.setPrimaryClip(ClipData.newPlainText("qr", text))
    }

    private fun existingPairingHolder(navigation: GoatNavigationState, entry: GoatStackEntry): PairingRouteHolder {
        val noCreateFactory = object : ViewModelProvider.Factory {
            override fun <T : ViewModel> create(modelClass: Class<T>): T {
                error("Expected PairingRouteScreen to have already created ${modelClass.simpleName}")
            }
        }
        return ViewModelProvider(navigation.viewModelStore(entry.key), noCreateFactory)[PairingRouteHolder::class.java]
    }

    private fun withMountedPairRoute(
        block: (activity: MainActivity, navigation: GoatNavigationState, pairEntry: GoatStackEntry) -> Unit,
    ) {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        val navigation = GoatNavigationState()
        val coreClient = PreviewGoatCoreClient()
        try {
            controller.get().setContent {
                GoatNativeTheme {
                    GoatWorkspaceApp(
                        coreClient = coreClient,
                        navigation = navigation,
                    )
                }
            }
            idle()

            val pairEntry = navigation.entry(GoatRoute.Pair())
            navigation.setStack(listOf(pairEntry))
            idle()

            assertTrue(
                "Expected Pair route to render Paste pairing link action; saw texts=${allText()}",
                "Paste pairing link" in allText(),
            )
            block(controller.get(), navigation, pairEntry)
        } finally {
            controller.pause().stop().destroy()
            idle()
        }
    }

    @Test
    fun pairRoutePastingValidMeshQrOpensApprovalSheetAndDismissesCleanly() = withMountedPairRoute { activity, navigation, pairEntry ->
        val validMesh = meshQr(expSec = System.currentTimeMillis() / 1000L + 60L)
        setClipboard(activity, validMesh)

        clickButtonWithText("Paste pairing link")
        idle()

        val openTexts = allText()
        assertTrue(
            "Expected 12G approval sheet title 'Approve new computer' to open from Pair route; saw texts=$openTexts",
            "Approve new computer" in openTexts,
        )
        assertTrue(
            "Expected inspected device details 'Mac Studio' in approval sheet; saw texts=$openTexts",
            "Mac Studio" in openTexts,
        )
        assertFalse(
            "Valid approval QR must not trigger RN invalid-QR error copy",
            formatRejectedPairingInput(ClassifiedPairingInput.ApproveQrInvalid) in openTexts,
        )

        val holder = existingPairingHolder(navigation, pairEntry)
        assertNotNull(
            "PairingRouteViewModel must receive non-null LocalQrApprovalLauncher from GoatWorkspaceApp",
            holder.model.qrApprovalLauncher,
        )

        val decline = allWindowNodes().single {
            "Decline" in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
        }
        assertTrue(decline.config[SemanticsActions.OnClick].action!!.invoke())
        idle()

        val closedTexts = allText()
        assertFalse("Approval sheet must close after Decline", "Approve new computer" in closedTexts)
        assertTrue("Pair route stays mounted after closing approval sheet", "Paste pairing link" in closedTexts)
    }

    @Test
    fun pairRoutePastingInvalidApprovalQrShowsRnInvalidCopyWithoutOpeningSheet() = withMountedPairRoute { activity, _, _ ->
        setClipboard(activity, "goat2-approve:mesh/v1?c=bad")

        clickButtonWithText("Paste pairing link")
        idle()

        val texts = allText()
        assertFalse("Invalid approval QR must not open mesh approval sheet", "Approve new computer" in texts)
        assertFalse("Invalid approval QR must not open web approval sheet", "Approve temporary web login" in texts)
        assertTrue(
            "Expected RN invalid approval QR copy; saw texts=$texts",
            formatRejectedPairingInput(ClassifiedPairingInput.ApproveQrInvalid) in texts,
        )
    }

    @Test
    fun pairRoutePastingExpiredMeshQrShowsRnExpiredCopyWithoutOpeningSheet() = withMountedPairRoute { activity, _, _ ->
        val expiredMesh = meshQr(expSec = System.currentTimeMillis() / 1000L - 60L)
        setClipboard(activity, expiredMesh)

        clickButtonWithText("Paste pairing link")
        idle()

        val texts = allText()
        assertFalse("Expired approval QR must not open approval sheet", "Approve new computer" in texts)
        assertTrue(
            "Expected RN expired mesh approval QR copy; saw texts=$texts",
            formatRejectedPairingInput(ClassifiedPairingInput.ApproveQrExpired(web = false)) in texts,
        )
    }
}
