package si.goat.mobile.gallery

import java.io.File
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.contactsheet.ComposeWindowDriver
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.secrets.SecretAnswerPath
import si.goat.mobile.features.secrets.SecretCardConnections
import si.goat.mobile.features.secrets.SecretIntakeResult
import si.goat.mobile.features.secrets.SecretPairedHost
import si.goat.mobile.features.secrets.SecretRouteTrust
import si.goat.mobile.features.secrets.SecretRouteTrustTier
import si.goat.mobile.features.secrets.SecretSaveResult
import si.goat.mobile.features.secrets.SecretVaultCalls
import si.goat.mobile.features.secrets.SecretVaultContext
import si.goat.mobile.features.secrets.VaultChoiceItem
import si.goat.mobile.features.threads.detail.ThreadPendingSecretRequest
import si.goat.mobile.features.threads.detail.ThreadSecretRequestCard

/** The tallest sheet in Korean at 1.3 times the text size: both buttons can still be reached. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "ko-w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class SecretVaultKoreanGalleryTest {
    init {
        RuntimeEnvironment.setFontScale(1.3f)
    }

    private val host = ComponentHost()
    private val ui = ComposeWindowDriver()

    @After
    fun tearDown() = host.close()

    @Test
    fun loginSheet() {
        val calls = object : SecretVaultCalls {
            override suspend fun answer(path: SecretAnswerPath, requestId: String, reply: InboxSecretReply) = CoreActionResult.Accepted
            override suspend fun openIntake(path: SecretAnswerPath, requestId: String) =
                SecretIntakeResult.Reported(SecretRouteTrust(SecretRouteTrustTier.DIRECT_ENCRYPTED, targetMachine = "회사 맥"), phoneVaultCreate = false)
            override suspend fun saveSecret(path: SecretAnswerPath, name: String, value: String, domain: String?, clientRequestId: String) = SecretSaveResult.Failed
        }
        val context = SecretVaultContext(canonicalOrigin = "https://github.com", choices = listOf(VaultChoiceItem("v1", "GitHub 회사", username = "jun")))
        val request = ThreadPendingSecretRequest("ko", "thr", "env", label = "GitHub 로그인", reason = "릴리스를 올리려면 로그인해야 해요.", kind = InboxSecretKind.LOGIN)
        var declined = 0
        for (dark in listOf(false, true)) {
            val connections = SecretCardConnections(context, calls, path = { SecretAnswerPath(target = SecretPairedHost("node", "회사 맥")) })
            host.show(dark) { ThreadSecretRequestCard(request, true, false, onSubmit = { _, _ -> }, onDecline = { declined++ }, connections = connections) }
            ui.settle()
            ui.click("안전하게 입력")
            ui.assertShows("회사 맥과 암호화해 직접 연결됨")
            val root = host.activity.window.decorView
            ComponentHost.writePng(ui.render(root.width, root.height), File("build/outputs/secret-vault", "12-korean-large-text-${if (dark) "dark" else "light"}.png"))
            ui.scrollVertically(2_000f)
            ui.click("거절")
        }
        assertEquals(2, declined)
    }
}
