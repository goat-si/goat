package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.MachineCheckFfiException
import expo.modules.goatpenrs.core.MachineCheckOpening
import expo.modules.goatpenrs.core.MachineCheckRun
import expo.modules.goatpenrs.core.MachinePin
import expo.modules.goatpenrs.core.MachinePinProvenance
import expo.modules.goatpenrs.core.MachineRecordKeys
import expo.modules.goatpenrs.core.PreparedSecretEnvelope
import expo.modules.goatpenrs.core.SecretOfferCheck
import expo.modules.goatpenrs.core.SecretSealFfiException
import expo.modules.goatpenrs.core.VerifiedSecretOffer
import expo.modules.goatpenrs.core.machinePinIsValid
import expo.modules.goatpenrs.core.startMachineCheck
import expo.modules.goatpenrs.core.verifySecretOffer
import java.nio.ByteBuffer

/** Calls the generated bindings of secret_seal_ffi.rs. */
internal object DirectSecretSealUniFfi : SecretSealBridge {
    override fun pinIsValid(pin: MachineKeys, provenance: PinProvenance, target: MachineKeys, hub: MachineKeys?): Boolean = try {
        machinePinIsValid(MachinePin(pin.environmentId, pin.nodeId, pin.noisePubB64, provenance.ffi()), target.ffi(), hub?.ffi())
    } catch (_: LinkageError) {
        false
    } catch (_: Exception) {
        false
    }

    override fun verifyOffer(check: OfferCheck): CheckedOffer = sealing {
        Offer(
            verifySecretOffer(
                SecretOfferCheck(
                    offerJson = check.offerJson, pinnedNodeId = check.pinnedNodeId, threadId = check.threadId, requestId = check.requestId,
                    kind = check.kind, delivery = check.delivery, canonicalOrigin = check.canonicalOrigin, nowMs = check.nowMs,
                ),
            ),
        )
    }

    override fun startCheck(
        opening: CheckOpening, saved: MachineKeys, sessionNoisePubB64: String, phoneNoisePubB64: String, nowMs: Long,
    ): PhoneCheckRun = checking {
        Run(
            startMachineCheck(
                MachineCheckOpening(opening.runId, opening.hostSignPubB64, opening.hostNoisePubB64, opening.commitB64),
                saved.ffi(), sessionNoisePubB64, phoneNoisePubB64, nowMs,
            ),
        )
    }

    private class Offer(private val offer: VerifiedSecretOffer) : CheckedOffer {
        override fun prepare(deviceId: String, deviceSignPub: ByteArray, plain: ByteBuffer): PreparedSeal =
            sealing { Prepared(offer.prepare(deviceId, deviceSignPub, plain)) }

        override fun close() = offer.close()
    }

    private class Prepared(private val envelope: PreparedSecretEnvelope) : PreparedSeal {
        override fun bytesToSign(): ByteArray = envelope.bytesToSign()
        override fun finish(signature: ByteArray, nowMs: Long): String = sealing { envelope.finish(signature, nowMs) }
        override fun discard() = envelope.discard()
        override fun close() = envelope.close()
    }

    private class Run(private val run: MachineCheckRun) : PhoneCheckRun {
        override fun phoneNonceB64(): String = run.phoneNonceB64()
        override fun code(hostNonceB64: String, nowMs: Long): String = checking { run.code(hostNonceB64, nowMs) }
        override fun confirmed(hostNonceB64: String, nowMs: Long): MachineKeys =
            checking { run.confirmed(hostNonceB64, nowMs).let { MachineKeys(it.environmentId, it.nodeId, it.noisePubB64) } }

        override fun close() = run.close()
    }

    private fun PinProvenance.ffi() = when (this) {
        PinProvenance.DIRECT_PAIRED -> MachinePinProvenance.DIRECT_PAIRED
        PinProvenance.SAS_VERIFIED -> MachinePinProvenance.SAS_VERIFIED
    }

    private fun MachineKeys.ffi() = MachineRecordKeys(environmentId, nodeId, noisePubB64)

    private inline fun <T> sealing(call: () -> T): T = try {
        call()
    } catch (error: SecretSealFfiException) {
        throw SecretSealException(
            when (error) {
                is SecretSealFfiException.Expired -> SecretSealException.EXPIRED
                is SecretSealFfiException.WrongHost -> "WrongHost"
                is SecretSealFfiException.WrongRequest -> "WrongRequest"
                is SecretSealFfiException.BadSignature -> "BadSignature"
                else -> "Refused"
            },
        )
    } catch (_: LinkageError) {
        throw SecretSealException(SecretSealException.UNAVAILABLE)
    } catch (_: Exception) {
        // An internal error of the bindings. Its text comes from Rust and stays out of the app's errors.
        throw SecretSealException("Refused")
    }

    private inline fun <T> checking(call: () -> T): T = try {
        call()
    } catch (error: MachineCheckFfiException) {
        throw SecretSealException(
            when (error) {
                is MachineCheckFfiException.OtherMachine -> SecretSealException.OTHER_MACHINE
                is MachineCheckFfiException.Expired -> SecretSealException.EXPIRED
                else -> "Refused"
            },
        )
    } catch (_: LinkageError) {
        throw SecretSealException(SecretSealException.UNAVAILABLE)
    } catch (_: Exception) {
        // An internal error of the bindings. Its text comes from Rust and stays out of the app's errors.
        throw SecretSealException("Refused")
    }
}
