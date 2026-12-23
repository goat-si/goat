package si.goat.mobile.features.secrets

import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test
import si.goat.mobile.features.library.projects.*

class BiometricEnvelopeSignerTest {
    private val key = ByteArray(32) { it.toByte() }
    private fun payload(id: ByteArray = SealedSecretEnvelopePayload.deviceKeyId(key)) = SealedSecretEnvelopePayload(
        1, "suite", "host", "thread", "request", "kind", null, null, 42, ByteArray(32), "device", id, ByteArray(32), ByteArray(12), byteArrayOf(1, 2),
    )
    private inner class Fake : ApprovalSigner {
        var provisioned = true
        var prompts = 0
        var transcript = byteArrayOf()
        var signature = ByteArray(64) { 7 }
        var cancel = false
        override fun status() = ApprovalSignerStatus(provisioned, true, SigningProtection.SIMULATOR_MEMORY, if (provisioned) ApprovalCodec.encode(key) else null)
        override suspend fun sign(transcriptBase64Url: String, reason: String): Result<String> {
            prompts++
            transcript = ApprovalCodec.decode(transcriptBase64Url)
            if (cancel) throw CancellationException()
            return Result.success(ApprovalCodec.encode(signature))
        }
    }
    @Test fun transcriptAndFailures() = runTest {
        val fake = Fake(); val signer = BiometricEnvelopeSigner(fake); val p = payload()
        assertArrayEquals(fake.signature, signer.sign(p, "reason").getOrThrow())
        val bytes = ByteArrayOutputStream(); val out = DataOutputStream(bytes)
        val purpose = "goat2.secret-envelope.v1.device".toByteArray(); out.writeInt(purpose.size); out.write(purpose)
        val fields = listOf(byteArrayOf(0, 1), "suite".toByteArray(), "host".toByteArray(), "thread".toByteArray(), "request".toByteArray(), "kind".toByteArray(), null, null, byteArrayOf(0,0,0,0,0,0,0,42), ByteArray(32), "device".toByteArray(), p.deviceKeyId, ByteArray(32), ByteArray(12), byteArrayOf(1,2))
        fields.forEachIndexed { i, v -> out.writeByte(i + 1); out.writeByte(if (v == null) 0 else 1); out.writeInt(v?.size ?: 0); if (v != null) out.write(v) }
        assertArrayEquals(bytes.toByteArray(), fake.transcript)
        assertTrue(signer.sign(payload(ByteArray(16)), "x").isFailure); assertEquals(1, fake.prompts)
        fake.provisioned = false; assertTrue(signer.sign(p, "x").isFailure); assertEquals(1, fake.prompts)
        fake.provisioned = true; fake.signature = ByteArray(2); assertTrue(signer.sign(p, "x").isFailure)
        fake.cancel = true
        try { signer.sign(p, "x"); fail("cancellation swallowed") } catch (_: CancellationException) { }
    }
}
