package si.goat.mobile.core.push

import android.content.Context
import si.goat.mobile.core.storage.AndroidEncryptedSecretStore
import si.goat.mobile.core.storage.SecureSecretStore

/** Opens sealed pushes with this phone's keys and records them in the replay ledger. */
internal class SealedPushReceiver(
    private val store: SealedPushStore,
    private val nowMs: () -> Long = System::currentTimeMillis,
) {
    sealed interface Outcome {
        data class Show(val payload: SealedPushPayload, val mark: SealedPushMark, val pairedAs: String) : Outcome

        /** Remove the delivered alerts this payload's structural key covers. */
        data class Clear(val payload: SealedPushPayload, val mark: SealedPushMark, val pairedAs: String) : Outcome

        /** Authentic but not news: seen before, already dealt with elsewhere, or long past its lifetime. */
        data object NotNews : Outcome

        /** No key, no ledger, a bad tag, or too far behind to tell whether it was seen. */
        data class Unopened(val mark: SealedPushMark, val isClear: Boolean) : Outcome
    }

    fun open(data: Map<String, String>): Outcome {
        val envelope = SealedPushEnvelope.of(data)
        val unopened = Outcome.Unopened(SealedPushMark.of(data), data["goat_seal_op"] == "clear")
        val key = envelope?.let { e -> store.keys().firstOrNull { it.kid == e.kid } } ?: return unopened
        val payload = try { key.open(envelope) } catch (_: SealedPushException) { return unopened }
        return when (store.admit(key.kid, payload, envelope.sequence, nowMs())) {
            SealedPushLedger.Admission.SHOW -> Outcome.Show(payload, unopened.mark, key.pairedAs)
            SealedPushLedger.Admission.CLEAR -> Outcome.Clear(payload, unopened.mark, key.pairedAs)
            SealedPushLedger.Admission.ALREADY_CLEARED, SealedPushLedger.Admission.STALE, SealedPushLedger.Admission.DUPLICATE -> Outcome.NotNews
            SealedPushLedger.Admission.REFUSED, null -> unopened
        }
    }

    companion object {
        @Volatile
        internal var secretsForTests: SecureSecretStore? = null

        /** Handles one FCM data message that carries an envelope. A needs-you alert that cannot be opened still rings. */
        fun onData(context: Context, data: Map<String, String>, foreground: () -> Boolean) {
            // The keystore can refuse, as after a restore from another phone.
            val outcome = runCatching {
                SealedPushReceiver(SealedPushStore(secretsForTests ?: AndroidEncryptedSecretStore.open(context))).open(data)
            }.getOrElse { Outcome.Unopened(SealedPushMark.of(data), data["goat_seal_op"] == "clear") }
            when (outcome) {
                is Outcome.Show -> GoatPushMessageHandler.onReadable(context, readable(outcome.payload, outcome.pairedAs), title = outcome.payload.title, mark = outcome.mark)
                is Outcome.Clear -> SealedPushNotifications.clear(context, outcome.payload, outcome.mark, outcome.pairedAs)
                is Outcome.Unopened -> if (!outcome.isClear && !foreground()) SealedPushNotifications.postNeutral(context, outcome.mark)
                Outcome.NotNews -> Unit
            }
        }

        /** The fields a readable push of the same alert has, its computer named as this phone knows it. */
        private fun readable(p: SealedPushPayload, pairedAs: String): Map<String, String> = buildMap {
            put("v", "1")
            put("kind", p.kind)
            put("eventId", p.eventId)
            put("environmentId", pairedAs)
            put("threadId", p.threadId)
            p.botId?.let { put("botId", it) }
            p.requestId?.let { put("requestId", it) }
            p.body?.let { put("preview", it) }
        }
    }
}
