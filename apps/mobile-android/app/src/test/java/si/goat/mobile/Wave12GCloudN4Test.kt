package si.goat.mobile

import android.content.Intent
import android.net.Uri
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.setContent
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.UnboundGoatCoreClient
import si.goat.mobile.features.cloudprojects.*
import si.goat.mobile.features.cloudprojects.signing.*
import si.goat.mobile.ui.theme.GoatNativeTheme

@OptIn(ExperimentalCoroutinesApi::class)
class Wave12GCloudN4Test {
    @Before fun setUp() = Dispatchers.setMain(UnconfinedTestDispatcher())
    @After fun tearDown() = Dispatchers.resetMain()

    private val hash = "10EoZztkvF3xo8nKwSIaTXZ9Uqhkf8_olLh7-Q7SA6c"
    private val challenge = "abcdefghijklmnopqrstuv"
    private val meshRaw =
        "goat2-approve:mesh/v1?c=$challenge&p=$hash&m=mesh_1&a=node_a&r=req_1234567890ab&e=1765497690"
    private val webRaw =
        "goat2-approve:web/v1?s=sess_1234567890&n=$challenge&p=$hash&o=https%3A%2F%2Fapp.trygoat.ai&e=1765497670"
    private val noisePub = "REREREREREREREREREREREREREREREREREREREREREQ"
    private val devSignPub = "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVU"
    private val devNoisePub = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY"

    private fun hex(s: String): ByteArray = ByteArray(s.length / 2) { i ->
        s.substring(i * 2, i * 2 + 2).toInt(16).toByte()
    }

    private fun toHex(bytes: ByteArray): String = bytes.joinToString("") { "%02x".format(it) }

    // --- N4-02: Ed25519 RFC 8032 vectors, wrap format, state machine, provision-before-sign ---

    @Test fun ed25519MatchesRfc8032Vectors() {
        val vectors = listOf(
            Triple(
                "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
                "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
                "" to "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155" +
                    "5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
            ),
            Triple(
                "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb",
                "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
                "72" to "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da" +
                    "085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
            ),
            Triple(
                "c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7",
                "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025",
                "af82" to "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac" +
                    "18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
            ),
        )
        for ((seedHex, pubHex, msgAndSig) in vectors) {
            val seed = hex(seedHex)
            assertEquals(pubHex, toHex(Ed25519.publicKeyFromSeed(seed)))
            assertEquals(msgAndSig.second, toHex(Ed25519.sign(seed, hex(msgAndSig.first))))
        }
    }

    @Test fun biometricSignerWrapFormatInvalidationBelowApi28AndReset() = runTest {
        assertEquals("si.goat.mobile.approvalSignKey.aes.v1", AndroidBiometricApprovalSigner.KEY_ALIAS)
        assertEquals("si.goat.mobile.approvalSignKey.prefs.v1", AndroidBiometricApprovalSigner.PREFS)
        assertEquals("ERR_BIOMETRIC_CANCELLED", mapPlatformBiometricErrorCode(PLATFORM_ERROR_USER_CANCELED))
        assertEquals("ERR_BIOMETRIC_CANCELLED", mapPlatformBiometricErrorCode(PLATFORM_ERROR_CANCELED))
        assertEquals("ERR_BIOMETRIC_CANCELLED", mapPlatformBiometricErrorCode(PLATFORM_ERROR_NEGATIVE_BUTTON))
        assertEquals("ERR_BIOMETRIC_UNAVAILABLE", mapPlatformBiometricErrorCode(PLATFORM_ERROR_HW_NOT_PRESENT))
        assertEquals("ERR_BIOMETRIC_UNAVAILABLE", mapPlatformBiometricErrorCode(PLATFORM_ERROR_NO_BIOMETRICS))
        assertEquals("ERR_BIOMETRIC_UNAVAILABLE", mapPlatformBiometricErrorCode(PLATFORM_ERROR_LOCKOUT))
        assertEquals("ERR_BIOMETRIC_FAILED", mapPlatformBiometricErrorCode(999))

        val store = InMemoryMaterialStore()
        val bridge = FakeKeystoreBridge(sdk = 27)
        val seedBytes = hex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
        var lastSeedRef: ByteArray? = null
        val signer = AndroidBiometricApprovalSigner(store, bridge) {
            seedBytes.copyOf().also { lastSeedRef = it }
        }

        // Below API 28 fails closed
        assertFalse(signer.status().biometricAvailable)
        assertEquals(SigningProtection.UNAVAILABLE, signer.status().protection)
        assertEquals(
            "ERR_BIOMETRIC_UNAVAILABLE",
            (signer.provision("reason").exceptionOrNull() as ApprovalSigningException).code,
        )

        // API 28+ provisions, wraps as base64url(iv12 || ciphertext+tag16), zeroes seed, and signs RFC 8032 vector 1
        bridge.sdk = 28
        val prov = signer.provision("Confirm your biometric approval key for GOAT 2").getOrThrow()
        assertTrue(prov.provisioned)
        assertEquals(SigningProtection.ANDROID_KEYSTORE_BIOMETRIC_AES, prov.protection)
        assertEquals("GOAT 2 Approval Key", bridge.lastTitle)
        assertEquals("Confirm your biometric approval key for GOAT 2", bridge.lastSubtitle)
        assertArrayEquals(ByteArray(32), lastSeedRef) // seed zeroed in finally

        val packed = ApprovalCodec.decode(checkNotNull(store.storedWrappedSeed))
        assertEquals(12 + 32 + 16, packed.size) // 12B GCM IV + 32B seed + 16B GCM tag
        assertEquals(
            "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
            toHex(ApprovalCodec.decode(checkNotNull(store.storedSignPub))),
        )

        // Sign empty transcript (RFC 8032 vector 1) via base64url(0x72) -> vector 2 not needed, test msg 0x72 with seed
        val sig = signer.sign(ApprovalCodec.encode(byteArrayOf(0x72)), "Approve computer").getOrThrow()
        assertEquals(toHex(Ed25519.sign(seedBytes, byteArrayOf(0x72))), toHex(ApprovalCodec.decode(sig)))

        // Key invalidation -> ERR_BIOMETRIC_INVALIDATED + deletes stored material & keystore entry
        bridge.invalidated = true
        val invErr = signer.sign(ApprovalCodec.encode(byteArrayOf(0x72)), "Approve").exceptionOrNull() as ApprovalSigningException
        assertEquals("ERR_BIOMETRIC_INVALIDATED", invErr.code)
        assertEquals("Biometric enrollment changed; re-bind approval key", invErr.message)
        assertNull(store.storedWrappedSeed)
        assertNull(store.storedSignPub)
        assertFalse(bridge.hasKey())

        // Reset clears provisioned material
        bridge.invalidated = false
        signer.provision("Re-provision").getOrThrow()
        assertTrue(signer.status().provisioned)
        signer.reset().getOrThrow()
        assertFalse(signer.status().provisioned)
        assertNull(store.storedWrappedSeed)
    }

    @Test fun unprovisionedApproveAndBindProvisionFirstAndCancelOrFailNeverSubmits() {
        val store = InMemoryMaterialStore()
        val bridge = FakeKeystoreBridge(sdk = 30)
        val signer = AndroidBiometricApprovalSigner(store, bridge) {
            hex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
        }
        val meshSubmissions = mutableListOf<MeshApprovalRequest>()
        val webSubmissions = mutableListOf<TempWebApprovalRequest>()
        val bindSubmissions = mutableListOf<BindApprovalKeyRequest>()
        var requireBind = false
        val repo = qrRepo(meshSubmissions, webSubmissions, bindSubmissions) { requireBind }

        // 1. Provision cancelled -> never signs, never submits
        bridge.authError = ApprovalSigningException("ERR_BIOMETRIC_CANCELLED", "Canceled")
        val vmCancel = CloudAndProjectsViewModel(repo, signer, nowMs = { 1_765_497_610_000L })
        vmCancel.scanQr(meshRaw)
        vmCancel.updateCode("482917")
        vmCancel.approveQr()
        assertEquals(QrApprovalPhase.REVIEW, vmCancel.uiState.value.qr.phase)
        assertEquals("Biometric confirmation was canceled.", vmCancel.uiState.value.qr.error)
        assertTrue(meshSubmissions.isEmpty())

        // 2. Provision failure (biometrics unavailable) -> never submits
        bridge.authError = null
        bridge.biometricAvailable = false
        val vmFail = CloudAndProjectsViewModel(repo, signer, nowMs = { 1_765_497_610_000L })
        vmFail.scanQr(webRaw)
        vmFail.updateCode("07")
        vmFail.approveQr()
        assertEquals(QrApprovalPhase.REVIEW, vmFail.uiState.value.qr.phase)
        assertTrue(webSubmissions.isEmpty())

        // 3. Unprovisioned approve -> provisions first then signs then submits
        bridge.biometricAvailable = true
        assertFalse(signer.status().provisioned)
        val vmApprove = CloudAndProjectsViewModel(repo, signer, nowMs = { 1_765_497_610_000L })
        vmApprove.scanQr(meshRaw)
        vmApprove.updateCode("482917")
        vmApprove.approveQr()
        assertTrue(signer.status().provisioned)
        assertEquals(QrApprovalPhase.SUCCESS, vmApprove.uiState.value.qr.phase)
        assertEquals(1, meshSubmissions.size)

        // 4. Unprovisioned bind -> provisions with RN bind reason, signs, submits bind
        store.clear()
        bridge.deleteKey()
        requireBind = true
        val vmBind = CloudAndProjectsViewModel(repo, signer, nowMs = { 1_765_497_610_000L })
        vmBind.scanQr(meshRaw)
        vmBind.updateCode("482917")
        vmBind.approveQr() // triggers approval_sign_key_required -> needsSignKeyBind = true
        assertTrue(vmBind.uiState.value.qr.needsSignKeyBind)
        store.clear()
        bridge.deleteKey()
        vmBind.requestApprovalKeyBinding()
        assertEquals(1, bindSubmissions.size)
        assertEquals(QrVerification.BIND_REASON, bridge.lastSubtitle)
        assertFalse(vmBind.uiState.value.qr.needsSignKeyBind)
    }

    @Test fun biometricInvalidatedTriggersRebindPath() {
        val store = InMemoryMaterialStore()
        val bridge = FakeKeystoreBridge(sdk = 30)
        val signer = AndroidBiometricApprovalSigner(store, bridge) {
            hex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
        }
        runTest { signer.provision("init").getOrThrow() }
        bridge.invalidated = true
        val repo = qrRepo(mutableListOf(), mutableListOf(), mutableListOf()) { false }
        val vm = CloudAndProjectsViewModel(repo, signer, nowMs = { 1_765_497_610_000L })
        vm.scanQr(meshRaw)
        vm.updateCode("482917")
        vm.approveQr()

        assertEquals(QrApprovalPhase.REVIEW, vm.uiState.value.qr.phase)
        assertEquals("Biometric enrollment changed; re-bind approval key", vm.uiState.value.qr.error)
        assertTrue(vm.uiState.value.qr.needsSignKeyBind)
        assertFalse(signer.status().provisioned)
    }

    // --- N4-08: Partial removal refresh, A9 draft cleaner hook, rename, organize, actions ---

    @Test fun partialRemovalFailureRefreshesRemainingProjectsAndClearsRemovedDrafts() {
        val m1 = ProjectCheckout("p1", "goat-a", "env-1", "MacBook Pro", "/src/a", displayUrl = "mbp.local")
        val m2 = ProjectCheckout("p2", "goat-b", "env-2", "Mac mini", "/src/b", displayUrl = "mini.local")
        val live = mutableListOf(m1, m2)
        val clearedDrafts = mutableListOf<Pair<String, String>>()
        val cleaner = RemovedProjectDraftCleaner { envId, projId -> clearedDrafts += envId to projId }
        val repo = object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
            override suspend fun projects() = Result.success(
                if (live.isEmpty()) emptyList() else listOf(ProjectGroup("g1", "goat", live.toList())),
            )
            override suspend fun projectThreads(groupId: String, members: Set<CheckoutKey>) =
                Result.success(emptyList<ProjectThreadRef>() to 0)
            override suspend fun deleteProject(environmentId: String, projectId: String, force: Boolean): Result<Unit> {
                if (projectId == "p1") {
                    live.removeAll { it.projectId == "p1" }
                    return Result.success(Unit)
                }
                return Result.failure(IllegalStateException("Host offline"))
            }
        }
        val vm = CloudAndProjectsViewModel(repo, draftCleaner = cleaner)
        vm.loadProjects()
        vm.requestRemoval("g1")
        vm.confirmRemoval()

        assertEquals("Failed to remove \"goat-b\"", vm.uiState.value.alert?.title)
        assertEquals(listOf("p2"), vm.uiState.value.projects.single().members.map { it.projectId })
        assertEquals(listOf("env-1" to "p1"), clearedDrafts)
    }

    @Test fun projectRenameOrganizeAndActionsToggleUpdateState() {
        val repo = PreviewCloudProjectsRepository()
        val vm = CloudAndProjectsViewModel(repo)
        vm.loadProjects()
        vm.renameProject("group-goat", "  goat-renamed  ")
        assertEquals("goat-renamed", vm.uiState.value.projects.single().name)

        vm.organizeProject("group-goat", pinned = true)
        assertTrue(vm.uiState.value.projects.single().pinned)
        vm.organizeProject("group-goat", archived = true)
        assertTrue(vm.uiState.value.projects.single().archived)

        vm.setProjectActionsEnabled("env-mbp", "proj-mbp", enabled = false)
        assertTrue(vm.uiState.value.projects.single().members.first().actions?.optedOut == true)
        vm.setProjectActionsEnabled("env-mbp", "proj-mbp", enabled = true)
        assertFalse(vm.uiState.value.projects.single().members.first().actions?.optedOut == true)

        val missingNotice = ProjectCheckoutActions(noticeKind = ProjectActionNoticeKind.MISSING)
        assertEquals("No actions. This checkout has no goat.json or t3.json.", missingNotice.emptyNotice)
        val fileAction = ProjectCheckoutActions(
            scripts = listOf(ProjectActionScript("s1", "Setup", "pnpm i")),
            source = ProjectActionSource.PROJECT_FILE,
            projectFilePath = "goat.json",
        )
        assertEquals("Repository setup from goat.json", fileAction.sourceLabel)
        assertTrue(fileAction.canTurnOff)
    }

    // --- N4-11: Code field max length ---

    @Test fun qrCodeInputCapsLengthForMeshAndWeb() {
        val vm = CloudAndProjectsViewModel(PreviewCloudProjectsRepository(), nowMs = { 1_765_497_610_000L })
        vm.scanQr(meshRaw)
        vm.updateCode("123456789")
        assertEquals("123456", vm.uiState.value.qr.code)
        vm.updateCode("482 9179")
        assertEquals("482 917", vm.uiState.value.qr.code)

        vm.scanQr(webRaw)
        vm.updateCode("9876")
        assertEquals("98", vm.uiState.value.qr.code)
    }

    // --- U7-29: ACTION_SEND pure parser, reserve/release, unavailable copy ---

    @Test fun actionSendExtrasParsingReserveReleaseAndUnavailableCopy() {
        assertNull(IncomingShareModel.parseActionSendExtras(ActionSendExtras(action = "android.intent.action.VIEW"), 1L))
        val parsed = checkNotNull(
            IncomingShareModel.parseActionSendExtras(
                ActionSendExtras(
                    action = IncomingShareModel.ACTION_SEND_MULTIPLE,
                    mimeType = "image/png",
                    subject = "Bug report",
                    text = "See screenshots",
                    streams = (1..12).map { i ->
                        SharedStreamItem(uri = "content://media/img_$i.png", sizeBytes = 100L)
                    },
                ),
                createdAtMs = 5_000L,
            ),
        )
        assertTrue(parsed.id.startsWith("share-"))
        assertEquals("Bug report\n\nSee screenshots", parsed.text)
        assertEquals(IncomingShareModel.MAX_ATTACHMENTS, parsed.attachments.size)
        assertEquals(listOf("Only the first 10 shared images were attached."), parsed.warnings)
        assertTrue(IncomingShareModel.hasContent(parsed))

        // Reserve / release semantics through ViewModel
        val repo = PreviewCloudProjectsRepository()
        val vm = CloudAndProjectsViewModel(repo)
        vm.loadShares()
        val destA = IncomingShareDestination("env-mbp", "proj-mbp")
        val destB = IncomingShareDestination("env-mini", "proj-mini")
        vm.reserveShare("share-1", destA)
        assertEquals(destA, vm.getShare("share-1")?.destination)
        // Idempotent same destination
        vm.reserveShare("share-1", destA)
        assertNull(vm.uiState.value.shareImportError)
        // Conflict on different destination
        vm.reserveShare("share-1", destB)
        assertEquals(IncomingShareModel.RESERVE_CONFLICT_ERROR, vm.uiState.value.shareImportError)
        vm.dismissShareError()
        // Release mismatch fails
        vm.releaseShareReservation("share-1", destB)
        assertEquals(IncomingShareModel.RELEASE_MISMATCH_ERROR, vm.uiState.value.shareImportError)
        vm.dismissShareError()
        // Release matching destination clears reservation
        vm.releaseShareReservation("share-1", destA)
        assertNull(vm.getShare("share-1")?.destination)

        // Unavailable alert copy (NewTaskDraftScreen.tsx:516-525)
        assertEquals("Shared content unavailable", IncomingShareModel.UNAVAILABLE_TITLE)
        assertEquals(
            "The shared content is no longer in the inbox. You can continue editing this task draft.",
            IncomingShareModel.UNAVAILABLE_MESSAGE,
        )
        vm.reportShareUnavailable()
        assertTrue(vm.uiState.value.shareUnavailableAlert)
        vm.dismissShareUnavailable()
        assertFalse(vm.uiState.value.shareUnavailableAlert)
    }

    @Test fun newCloudCoreCallsFailClosedOnUnboundAndWorkOnPreview() = runTest {
        val unbound = UnboundGoatCoreClient()
        val dest = IncomingShareDestination("env-mbp", "proj-mbp")
        assertTrue(unbound.setManagedProjectActionsEnabled("env-mbp", "proj-mbp", false) is CoreActionResult.Unavailable)
        assertTrue((unbound.reserveIncomingShare("share-1", dest) as CoreValueResult.Failure).isUnavailable)
        assertTrue((unbound.releaseIncomingShareReservation("share-1", dest) as CoreValueResult.Failure).isUnavailable)

        val preview = PreviewGoatCoreClient()
        assertEquals(CoreActionResult.Accepted, preview.setManagedProjectActionsEnabled("env-mbp", "proj-mbp", false))
        val reserved = (preview.reserveIncomingShare("share-1", dest) as CoreValueResult.Success).value
        assertEquals(dest, reserved.single().destination)
        val released = (preview.releaseIncomingShareReservation("share-1", dest) as CoreValueResult.Success).value
        assertNull(released.single().destination)
    }

    private fun qrRepo(
        meshOut: MutableList<MeshApprovalRequest>,
        webOut: MutableList<TempWebApprovalRequest>,
        bindOut: MutableList<BindApprovalKeyRequest>,
        requireBind: () -> Boolean,
    ): CloudProjectsRepository = object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
        override suspend fun resolvePhoneApprovalContext(nodeId: String) =
            Result.success(PhoneApprovalContext("acct_1", "mesh_1", "phone_1", noisePub))
        override suspend fun inspectMeshJoin(payload: ApproveQrPayload.MeshJoin) = Result.success(
            MeshInspect(
                "Studio", "macOS", null, null, null, "8D65 E213", 1_765_497_690_000L,
                payload.requestId, payload.meshId, "acct_1", payload.approverNodeId, payload.pubKeyHash,
                devSignPub, devNoisePub,
            ),
        )
        override suspend fun inspectTempWeb(payload: ApproveQrPayload.TempWeb) = Result.success(
            WebInspect(
                payload.origin, "Chrome", null, listOf(QrHostOption("env-a", "A", "node_a")),
                payload.expSec * 1000L, payload.session, devSignPub, devNoisePub, payload.pubKeyHash,
            ),
        )
        override suspend fun approveMeshJoin(nodeId: String, body: MeshApprovalRequest): Result<Unit> {
            if (requireBind()) return Result.failure(ApprovalSigningException("approval_sign_key_required", "required"))
            meshOut += body
            return Result.success(Unit)
        }
        override suspend fun approveTempWeb(body: TempWebApprovalRequest): Result<Unit> {
            webOut += body
            return Result.success(Unit)
        }
        override suspend fun requestApprovalKeyBinding(nodeId: String, body: BindApprovalKeyRequest): Result<ApprovalKeyBindResult> {
            bindOut += body
            return Result.success(ApprovalKeyBindResult(alreadyBoundSameKey = true))
        }
    }

    private class InMemoryMaterialStore : ApprovalMaterialStore {
        var storedWrappedSeed: String? = null
        var storedSignPub: String? = null
        override fun getWrappedSeed(): String? = storedWrappedSeed
        override fun getSignPub(): String? = storedSignPub
        override fun saveMaterial(wrappedSeed: String, signPub: String): Boolean {
            storedWrappedSeed = wrappedSeed; storedSignPub = signPub; return true
        }
        override fun clear() { storedWrappedSeed = null; storedSignPub = null }
    }

    private class FakeKeystoreBridge(
        var sdk: Int,
        var biometricAvailable: Boolean = true,
        var invalidated: Boolean = false,
        var authError: ApprovalSigningException? = null,
    ) : ApprovalKeystoreBridge {
        private var key: SecretKey? = null
        var lastTitle: String? = null
        var lastSubtitle: String? = null
        override fun sdkInt(): Int = sdk
        override fun isStrongBiometricAvailable(): Boolean = biometricAvailable
        override fun hasKey(): Boolean = key != null
        override fun loadOrCreateKey(createIfMissing: Boolean): SecretKey? {
            if (key != null || !createIfMissing) return key
            if (sdk < 28) return null
            return KeyGenerator.getInstance("AES").apply { init(256) }.generateKey().also { key = it }
        }
        override fun deleteKey() { key = null }
        override fun initEncryptCipher(key: SecretKey): Cipher =
            Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.ENCRYPT_MODE, key) }
        override fun initDecryptCipher(key: SecretKey, iv: ByteArray): DecryptCipherInit =
            if (invalidated) DecryptCipherInit.PermanentlyInvalidated()
            else DecryptCipherInit.Ready(
                Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, iv)) },
            )
        override suspend fun authenticate(title: String, subtitle: String, cipher: Cipher): Result<Cipher> {
            lastTitle = title; lastSubtitle = subtitle
            return authError?.let { Result.failure(it) } ?: Result.success(cipher)
        }
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w320dp-h800dp-xhdpi")
@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
class Wave12GCloudN4UiTest {
    @Before fun useAndroidMain() = Dispatchers.resetMain()
    private lateinit var root: RootForTest

    private fun allWindowNodes(): List<SemanticsNode> {
        fun collect(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::collect)
        fun findRoots(view: View): List<RootForTest> = buildList {
            if (view is RootForTest) add(view)
            if (view is ViewGroup) for (i in 0 until view.childCount) addAll(findRoots(view.getChildAt(i)))
        }
        val global = Class.forName("android.view.WindowManagerGlobal")
        val instance = global.getMethod("getInstance").invoke(null)
        @Suppress("UNCHECKED_CAST")
        val views = global.getDeclaredField("mViews").apply { isAccessible = true }.get(instance) as List<View>
        return views.flatMap(::findRoots).flatMap { collect(it.semanticsOwner.rootSemanticsNode) }
    }

    private fun allText(nodes: List<SemanticsNode>): List<String> =
        nodes.flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty().map { s -> s.text } }

    private fun mounted(content: @androidx.compose.runtime.Composable () -> Unit, verify: (MainActivity) -> Unit) {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        fun idle() = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(500))
        try {
            controller.get().setContent { root = LocalView.current as RootForTest; GoatNativeTheme { content() } }
            idle()
            verify(controller.get())
        } finally {
            controller.pause().stop().destroy()
            idle()
        }
    }

    /** N4-11: CloudRunStatusCard wraps actions and shows 'Could not open link' alert on failure. */
    @Test fun cloudRunCardShowsLinkFailureAlert() {
        val card = CloudRunCard(
            provider = "Codex", phase = CloudRunPhase.FAILED, title = "Codex stopped with an error",
            message = "Build failed", stages = emptyList(), startedAtMs = null, endedAtMs = null,
            taskUrl = "https://cloud.example/t/1", prUrl = "https://github.com/goat-si/goat/pull/1",
            hasRetryMetadata = true,
        )
        mounted({
            CloudRunStatusCard(
                card = card, canRetry = true, onRetry = {},
                onOpenUrl = { throw IllegalStateException("No browser") },
            )
        }) {
            val linkBtn = allWindowNodes().single {
                "Open in Codex" in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
            }
            assertTrue(linkBtn.config[SemanticsActions.OnClick].action!!.invoke())
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
            val texts = allText(allWindowNodes())
            assertTrue("Could not open link" in texts)
            assertTrue("Try opening the task from your browser." in texts)
        }
    }

    /** N4-08: ProjectsManagerScreen renders rename, Organize, displayUrl, and Actions sections. */
    @Test fun projectsManagerRendersOverviewSections() {
        val vm = CloudAndProjectsViewModel(PreviewCloudProjectsRepository())
        mounted({ ProjectsManagerScreen(vm) }) {
            val nodes = allWindowNodes()
            val descriptions = nodes.flatMap { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }
            val texts = allText(nodes)
            assertTrue("Project name" in descriptions)
            assertTrue("Pin" in descriptions)
            assertTrue("Archive project" in descriptions)
            assertTrue("Turn off actions for this project" in descriptions)
            assertTrue("macbook-pro.local" in texts)
        }
    }

    /** N4-02 + N4-11 + U7-29: QrApprovalHost opens sheet, SIGNING blocks back dismiss, Intent parser works. */
    @Test fun qrApprovalHostSigningBackGuardAndIntentParser() {
        var closed = false
        val signingState = QrApprovalUiState(
            phase = QrApprovalPhase.SIGNING,
            payload = ApproveQrPayload.TempWeb("sess", "nonce", "hash", "https://app.trygoat.ai", 9_999_999_999L),
        )
        mounted({
            QrApprovalSheet(
                state = signingState, onCodeChange = {}, onApprove = {},
                onClose = { closed = true }, onRequestKeyBind = {}, onSelectHost = {},
            )
        }) { activity ->
            val decline = allWindowNodes().single {
                "Decline" in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
            }
            assertTrue(SemanticsProperties.Disabled in decline.config)
            activity.onBackPressedDispatcher.onBackPressed()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
            assertFalse(closed)
        }
        val hash = "10EoZztkvF3xo8nKwSIaTXZ9Uqhkf8_olLh7-Q7SA6c"
        val nowSec = System.currentTimeMillis() / 1000L
        val raw = "goat2-approve:web/v1?s=${"C".repeat(16)}&n=${"A".repeat(22)}&p=$hash&o=https%3A%2F%2Fapp.trygoat.ai&e=${nowSec + 60}"
        val vm = CloudAndProjectsViewModel(PreviewCloudProjectsRepository())
        mounted({ QrApprovalHost(scannedQrRaw = raw, viewModel = vm, onDismiss = {}) }) {
            assertEquals(QrApprovalPhase.REVIEW, vm.uiState.value.qr.phase)
        }
        val intent = Intent(Intent.ACTION_SEND).apply {
            type = "text/plain"
            putExtra(Intent.EXTRA_SUBJECT, "Patch")
            putExtra(Intent.EXTRA_TEXT, "Review this")
            putExtra(Intent.EXTRA_STREAM, Uri.parse("content://example/patch.diff"))
        }
        val parsed = checkNotNull(IncomingShareIntentParser.parseIntent(intent, createdAtMs = 123L))
        assertEquals("Patch\n\nReview this", parsed.text)
        assertEquals("patch.diff", parsed.attachments.single().name)
    }
}
