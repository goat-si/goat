package si.goat.mobile

import java.nio.ByteBuffer
import java.security.MessageDigest
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import si.goat.mobile.features.library.projects.*
import si.goat.mobile.features.library.projects.QrApprovalTranscripts.lp
import si.goat.mobile.features.library.projects.QrApprovalTranscripts.uint64BE

@OptIn(ExperimentalCoroutinesApi::class)
class Wave12GQrApprovalProtocolTest {
    @Before fun setUp() = Dispatchers.setMain(UnconfinedTestDispatcher())
    @After fun tearDown() = Dispatchers.resetMain()

    private fun bytes(seed: Int) = ByteArray(32) { (seed + it).toByte() }
    private fun digest(value: ByteArray) =
        MessageDigest.getInstance("SHA-256").digest(value).joinToString("") { "%02x".format(it) }

    private fun refLp(value: String): ByteArray {
        val bytes = value.toByteArray()
        return ByteBuffer.allocate(4).putInt(bytes.size).array() + bytes
    }

    private fun refLong(value: Long) = ByteBuffer.allocate(8).putLong(value).array()

    @Test fun sharedFramingVectors() {
        assertArrayEquals(ByteArray(4), lp(""))
        assertArrayEquals(byteArrayOf(0, 0, 0, 3, 97, 98, 99), lp("abc"))
        assertArrayEquals(byteArrayOf(0, 0, 0, 3, -19, -107, -100), lp("한"))
        assertArrayEquals(ByteArray(8), uint64BE(0))
        assertArrayEquals(byteArrayOf(0, 0, 1, 2, 3, 4, 5, 6), uint64BE(0x0102_0304_0506))
        assertArrayEquals(byteArrayOf(0, 31, -1, -1, -1, -1, -1, -1), uint64BE(9007199254740991))
        assertThrows(IllegalArgumentException::class.java) { uint64BE(-1) }
        assertThrows(IllegalArgumentException::class.java) { uint64BE(9007199254740992L) }
        assertTrue(QrVerification.pubKeyHashMatches(
            ApprovalCodec.encode(bytes(0x10)), ApprovalCodec.encode(bytes(0x40)),
            "dtREBKVoRJMK2oTcdzpaEaj5dr7ZDGCulF_NNP1PzsI",
        ))
    }

    @Test fun sharedPhoneBindGoldenVectors() {
        val pair = "goat2-phone-bind-pair/v1\u0000".toByteArray() + bytes(1) + bytes(0x21) + bytes(0x41)
        val session = "goat2-phone-bind-session/v1\u0000".toByteArray() +
            refLp("mesh-golden-1") + refLp("phone-golden-1") + refLong(7) + bytes(1) + bytes(0x41)
        assertArrayEquals(pair, QrApprovalTranscripts.buildPhoneBindPairV1Transcript(bytes(1), bytes(0x21), bytes(0x41)))
        assertArrayEquals(session, QrApprovalTranscripts.buildPhoneBindSessionV1Transcript(
            "mesh-golden-1", "phone-golden-1", 7, bytes(1), bytes(0x41),
        ))
        assertEquals("01c13c8cb542fab4b7ee4b5a13c1f326df29d02077bb508c62c082c4ca7f44e3", digest(pair))
        assertEquals("a7c5e0a30d675c6aed92eb193c8922192393ee866a3204bf6ab0719e3350744c", digest(session))
    }

    // Fixed outputs of packages/shared/src/qrApproval.ts with biometricGate.test.ts inputs.
    private val meshBytes =
        "Z29hdDItcXItbWVzaC1qb2luL3YxAAAAAAZtZXNoXzEAAAAGYWNjdF8xAAAABm5vZGVfYQAAABByZXFfMTIzNDU2Nzg5MGFi" +
        "AAAAFmFiY2RlZmdoaWprbG1ub3BxcnN0dXYAAAGbD9zXkFVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVZmZmZmZm" +
        "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmYAAAAJOEQ2NSBFMjEzAAAABzQ4MiA5MTcAAAAHcGhvbmVfMTMzMzMzMzMzMzMz" +
        "MzMzMzMzMzMzMzMzMzMzMzMzMzMzAAABmw_bnxA"
    private val webBytes =
        "Z29hdDItdGVtcC13ZWItZ3JhbnQvdjEAAAAABmFjY3RfMQAAAAZtZXNoXzEAAAAGbm9kZV9hAAAAEmdyYW50XzEyMzQ1Njc4" +
        "OTBhYgAAAA9zZXNzXzEyMzQ1Njc4OTAAAAAWYWJjZGVmZ2hpamtsbW5vcHFyc3R1dgAAABZodHRwczovL2FwcC50cnlnb2F0" +
        "LmFpVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZgAAABV0" +
        "ZW1wb3Jhcnlfd2ViX3Nlc3Npb24AAAGbD9ufEAAAAZsQSXwQAAAAAAAbd0AAAAAHcGhvbmVfMTMzMzMzMzMzMzMzMzMzMzMz" +
        "MzMzMzMzMzMzMzMzMzMz"
    private val bind0Bytes =
        "Z29hdDItcGhvbmUtYmluZC1zZXNzaW9uL3YxAAAAAAZtZXNoXzEAAAAHcGhvbmVfMQAAAAAAAAAARERERERERERERERERERE" +
        "REREREREREREREREREREREQzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMw"
    private val bind2Bytes =
        "Z29hdDItcGhvbmUtYmluZC1zZXNzaW9uL3YxAAAAAAZtZXNoXzEAAAAHcGhvbmVfMQAAAAAAAAACRERERERERERERERERERE" +
        "REREREREREREREREREREREQzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMw"
    private val hash = "10EoZztkvF3xo8nKwSIaTXZ9Uqhkf8_olLh7-Q7SA6c"
    private val challenge = "abcdefghijklmnopqrstuv"
    private val mesh = "goat2-approve:mesh/v1?c=$challenge&p=$hash&m=mesh_1&a=node_a&r=req_1234567890ab&e=1765497690"
    private val web = "goat2-approve:web/v1?s=sess_1234567890&n=$challenge&p=$hash&o=https%3A%2F%2Fapp.trygoat.ai&e=1765497670"
    private val signature = "G".repeat(86)
    private val signed = mutableListOf<String>()
    private val signPub = "MzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzM"
    private val noisePub = "REREREREREREREREREREREREREREREREREREREREREQ"
    private val devSignPub = "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVU"
    private val devNoisePub = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY"
    private var key: String? = signPub
    private var now = 1_765_497_610_000L
    private var onStatus: () -> Unit = {}
    private var onSign: suspend () -> Unit = {}
    private val signer = object : ApprovalSigner {
        override fun status(): ApprovalSignerStatus {
            onStatus()
            return ApprovalSignerStatus(true, true, SigningProtection.ANDROID_KEYSTORE_BIOMETRIC_AES, key)
        }

        override suspend fun sign(transcriptBase64Url: String, reason: String): Result<String> {
            signed += transcriptBase64Url
            onSign()
            return Result.success(signature)
        }
    }

    private var requireBinding = false
    private var retryGen: Long? = 2L
    private var meshExpiry = 1_765_497_690_000L
    private var wrongOrigin = false
    private var wrongDeviceKeys = false
    private val meshRequests = mutableListOf<MeshApprovalRequest>()
    private val webRequests = mutableListOf<TempWebApprovalRequest>()
    private val bindings = mutableListOf<BindApprovalKeyRequest>()
    private val targets = mutableListOf<String>()
    private val repo = object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
        override suspend fun resolvePhoneApprovalContext(nodeId: String): Result<PhoneApprovalContext> {
            targets += nodeId
            return Result.success(PhoneApprovalContext("acct_1", "mesh_1", "phone_1", noisePub))
        }

        override suspend fun inspectMeshJoin(payload: ApproveQrPayload.MeshJoin) = Result.success(
            MeshInspect(
                "Studio", "macOS", null, null, null, "8D65 E213", meshExpiry,
                payload.requestId, payload.meshId, "acct_1", payload.approverNodeId, payload.pubKeyHash,
                if (wrongDeviceKeys) signPub else devSignPub, devNoisePub,
            ),
        )

        override suspend fun inspectTempWeb(payload: ApproveQrPayload.TempWeb) = Result.success(
            WebInspect(
                if (wrongOrigin) "https://nightly.app.trygoat.ai" else payload.origin, "Firefox", "Seoul",
                listOf(QrHostOption("env-b", "B", "node_b"), QrHostOption("env-a", "A", "node_a")),
                payload.expSec * 1000, payload.session, devSignPub,
                if (wrongDeviceKeys) noisePub else devNoisePub, payload.pubKeyHash,
            ),
        )

        override suspend fun approveMeshJoin(nodeId: String, body: MeshApprovalRequest): Result<Unit> {
            assertEquals("node_a", nodeId)
            meshRequests += body
            if (requireBinding) return Result.failure(ApprovalSigningException("approval_sign_key_required", "required"))
            return Result.success(Unit)
        }

        override suspend fun approveTempWeb(body: TempWebApprovalRequest): Result<Unit> {
            webRequests += body
            return Result.success(Unit)
        }

        override suspend fun requestApprovalKeyBinding(
            nodeId: String, body: BindApprovalKeyRequest,
        ): Result<ApprovalKeyBindResult> {
            assertEquals("node_a", nodeId)
            bindings += body
            if (bindings.size == 1) return Result.failure(ApprovalSigningException("pairing_gen_mismatch", "retry", retryGen))
            return Result.success(ApprovalKeyBindResult(true))
        }
    }

    private fun approve(raw: String, code: String): CloudAndProjectsViewModel {
        val vm = CloudAndProjectsViewModel(repo, signer, nowMs = { now }, generateGrantId = { "grant_1234567890ab" })
        vm.scanQr(raw)
        if (raw == web) vm.selectHost("env-a")
        vm.updateCode(code)
        vm.approveQr()
        return vm
    }

    @Test fun meshSignerAndRequestMatchRn() {
        val vm = approve(mesh, "482917")
        assertEquals(meshBytes, signed.single())
        assertEquals("node_a", targets.single())
        assertEquals(
            MeshApprovalRequest("req_1234567890ab", challenge, "482 917", hash, signature, 1_765_497_610_000L),
            meshRequests.single(),
        )
        assertEquals(QrApprovalPhase.SUCCESS, vm.uiState.value.qr.phase)
    }

    @Test fun webSignerAndRequestMatchRn() {
        val vm = approve(web, "0 7")
        assertEquals(webBytes, signed.single())
        assertEquals("node_a", targets.single())
        val expected = TempWebGrant(
            "grant_1234567890ab", "acct_1", "mesh_1", "node_a", "sess_1234567890", challenge,
            "https://app.trygoat.ai", devSignPub, devNoisePub, 1_765_497_610_000L, 1_765_504_810_000L,
            1_800_000L, "phone_1", signPub, "Firefox", "Seoul", signature,
        )
        val request = webRequests.single()
        assertEquals(TempWebApprovalRequest("sess_1234567890", challenge, "07", expected), request)
        assertEquals(1, request.grant.v)
        assertEquals("temporary_web_session", request.grant.scope)
        assertEquals(QrApprovalPhase.SUCCESS, vm.uiState.value.qr.phase)
    }

    @Test fun bindSignerAndRequestMatchRn() {
        requireBinding = true
        val vm = approve(mesh, "482917")
        vm.requestApprovalKeyBinding()
        assertEquals(listOf(bind0Bytes, bind2Bytes), signed.drop(1))
        assertEquals(listOf(0L, 2L).map { BindApprovalKeyRequest("mesh_1", it, signPub, signature) }, bindings)
        assertFalse(vm.uiState.value.qr.needsSignKeyBind)
    }

    @Test fun mismatchedPinnedKeysNeverReachSigner() {
        approve(mesh.replace(hash, "A".repeat(43)), "482917")
        approve(web.replace(hash, "A".repeat(43)), "07")
        wrongDeviceKeys = true
        assertEquals(QrApprovalPhase.FAILED, approve(mesh, "482917").uiState.value.qr.phase)
        assertEquals(QrApprovalPhase.FAILED, approve(web, "07").uiState.value.qr.phase)
        assertTrue(signed.isEmpty())
        assertTrue(meshRequests.isEmpty() && webRequests.isEmpty())
    }

    @Test fun webOriginMustMatchScan() {
        wrongOrigin = true
        assertEquals(QrApprovalPhase.FAILED, approve(web, "07").uiState.value.qr.phase)
        assertTrue(signed.isEmpty())
    }

    @Test fun missingOrInvalidApproverKeyFailsClosed() {
        assertNull(UnavailableApprovalSigner.status().signPub)
        for (invalid in listOf(null, "!", "AAAA", ApprovalCodec.encode(ByteArray(33)))) {
            key = invalid
            assertEquals(QrApprovalPhase.REVIEW, approve(mesh, "482917").uiState.value.qr.phase)
            assertEquals(QrApprovalPhase.REVIEW, approve(web, "07").uiState.value.qr.phase)
        }
        assertTrue(signed.isEmpty())
        assertTrue(meshRequests.isEmpty() && webRequests.isEmpty())
    }

    @Test fun expiryRecheckedAfterStatusAndAfterSigning() {
        onStatus = { now = 1_765_497_690_000L }
        val expired = QrVerification.userMessage("qr_challenge_expired", null)
        assertEquals(expired, approve(mesh, "482917").uiState.value.qr.error)
        assertTrue(signed.isEmpty())
        now = 1_765_497_610_000L
        onStatus = {}
        onSign = { now = 1_765_497_670_000L }
        assertEquals(expired, approve(web, "07").uiState.value.qr.error)
        assertEquals(webBytes, signed.single())
        assertTrue(meshRequests.isEmpty() && webRequests.isEmpty())
    }

    @Test fun noBindingRetryWithoutValidPairingGeneration() {
        requireBinding = true
        for (invalid in listOf(null, -1L, 9_007_199_254_740_992L)) {
            bindings.clear()
            signed.clear()
            retryGen = invalid
            val vm = approve(mesh, "482917")
            vm.requestApprovalKeyBinding()
            assertEquals(listOf(meshBytes, bind0Bytes), signed)
            assertEquals(0L, bindings.single().pairingGen)
            assertTrue(vm.uiState.value.qr.needsSignKeyBind)
            assertFalse(vm.uiState.value.qr.bindingKey)
        }
    }

    @Test fun inspectExpiryCanPrecedeQrExpiryWithinTheSameSecond() {
        meshExpiry = now + 123
        onStatus = { now += 123 }
        val vm = approve(mesh, "482917")
        assertEquals(QrVerification.userMessage("qr_challenge_expired", null), vm.uiState.value.qr.error)
        assertTrue(signed.isEmpty() && meshRequests.isEmpty())
    }

    @Test fun subsecondApprovalTimeIsSignedAndSubmittedUnchanged() {
        now += 789
        approve(mesh, "482917")
        assertArrayEquals(refLong(now), ApprovalCodec.decode(signed.single()).takeLast(8).toByteArray())
        assertEquals(now, meshRequests.single().approvedAtMs)
    }

    @Test fun replacingScanDuringBiometricsDiscardsOldSignature() {
        val vm = CloudAndProjectsViewModel(repo, signer, nowMs = { now })
        vm.scanQr(mesh)
        vm.updateCode("482917")
        val biometric = CompletableDeferred<Unit>()
        onSign = { biometric.await() }
        vm.approveQr()
        assertEquals(QrApprovalPhase.SIGNING, vm.uiState.value.qr.phase)
        vm.scanQr(web)
        biometric.complete(Unit)
        assertEquals(meshBytes, signed.single())
        assertTrue(meshRequests.isEmpty())
        assertEquals(QrApprovalPhase.REVIEW, vm.uiState.value.qr.phase)
        assertEquals("sess_1234567890", vm.uiState.value.qr.web?.qrSessionId)
    }

    @Test fun grantIdsUseSixteenRandomBytesAndUnpaddedBase64Url() {
        val id = generateWebGrantId()
        assertTrue(Regex("[A-Za-z0-9_-]{22}").matches(id))
        assertEquals(16, ApprovalCodec.decode(id).size)
        assertNotEquals(id, generateWebGrantId())
    }
}
