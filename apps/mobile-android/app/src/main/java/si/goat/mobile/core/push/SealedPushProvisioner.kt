package si.goat.mobile.core.push

import java.util.UUID
import org.json.JSONException
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreLog

/**
 * Gets this phone its push keys, one per paired computer (push_seal_key, capability push_seal/1). A computer seals with
 * a key only after the phone has stored it with an empty replay ledger and named it back, so a phone that cannot open
 * sealed pushes never gets one.
 */
internal class SealedPushProvisioner(private val store: SealedPushStore) {
    private data class Ask(val socketId: String, val reqId: String, val accountId: String, val deviceId: String, val knownKid: String?, val count: Int) {
        fun frame(): String = JSONObject().put("type", "push_seal_key").put("reqId", reqId)
            .put("accountId", accountId).put("deviceId", deviceId).apply { knownKid?.let { put("knownKid", it) } }.toString()
    }

    /** The latest request to each paired computer. */
    private val asked = HashMap<String, Ask>()

    /** The first request on a socket; null when it was asked already or the store cannot be read. */
    @Synchronized
    fun begin(socketId: String, pairedAs: String, accountId: String, deviceId: String): String? {
        if (asked[pairedAs]?.let { it.socketId == socketId && it.accountId == accountId && it.deviceId == deviceId } == true) return null
        val known = try {
            store.keys().filter { it.pairedAs == pairedAs && it.accountId == accountId && it.deviceId == deviceId }
                .sortedByDescending { it.epoch }.firstOrNull { store.hasLedger(it.kid) }?.kid
        } catch (refused: Exception) {
            storeRefused(refused)
            return null
        }
        return ask(socketId, pairedAs, accountId, deviceId, known, 1)
    }

    /** Takes a computer's answer; returns the confirmation it needs. */
    @Synchronized
    fun receive(socketId: String, pairedAs: String, raw: String): String? {
        val ask = asked[pairedAs]?.takeIf { it.socketId == socketId } ?: return null
        try {
            val frame = JSONObject(raw)
            if (frame.getString("reqId") != ask.reqId || frame.getString("accountId") != ask.accountId || frame.getString("deviceId") != ask.deviceId) return null
            val epoch = frame.getLong("keyEpoch")
            if (frame.getBoolean("confirmed")) {
                store.confirm(pairedAs, frame.getString("kid"), epoch)
                return null
            }
            val root = fromBase64Url(frame.getString("pushSealKey"))?.takeIf { it.size == 32 } ?: return null
            val key = SealedPushKey(ask.accountId, ask.deviceId, frame.getString("environmentId"), pairedAs, epoch, root)
            if (ask.count >= MAX_ASKS_PER_SOCKET || key.kid != frame.getString("kid") || !store.add(key)) return null
            return ask(socketId, pairedAs, ask.accountId, ask.deviceId, key.kid, ask.count + 1)
        } catch (_: JSONException) {
            return null
        } catch (refused: Exception) {
            storeRefused(refused)
            return null
        }
    }

    /** The request was not sent; ask again on the next occasion. */
    @Synchronized
    fun retract(pairedAs: String) {
        asked.remove(pairedAs)
    }

    /** The computer is no longer paired. False when its keys are still there, with which its alerts would still open. */
    fun forget(pairedAs: String): Boolean {
        retract(pairedAs)
        return try {
            store.prune(pairedAs, count = 0)
        } catch (refused: Exception) {
            storeRefused(refused)
            false
        }
    }

    private fun storeRefused(refused: Exception) = GoatCoreLog.w("The store of push keys refused: ${refused.javaClass.simpleName}")

    private fun ask(socketId: String, pairedAs: String, accountId: String, deviceId: String, knownKid: String?, count: Int): String {
        val next = Ask(socketId, "push-seal-" + UUID.randomUUID(), accountId, deviceId, knownKid, count)
        asked[pairedAs] = next
        return next.frame()
    }

    companion object {
        const val CAPABILITY = "push_seal/1"

        /** Enough for a new key and its confirmation, and for one rotation on top. */
        private const val MAX_ASKS_PER_SOCKET = 4
    }
}
