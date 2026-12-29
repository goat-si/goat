package si.goat.mobile.core.push

import java.math.BigInteger
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import si.goat.mobile.core.storage.SecureSecretStore

/** The sequence numbers taken under one key: a 128-wide window behind the highest. Bit k stands for highest - k. */
internal data class SealedPushReplayWindow(val highest: Long = 0, val bitmap: BigInteger = BigInteger.ZERO) {
    enum class Verdict { ACCEPT, DUPLICATE, TOO_OLD, INVALID }

    fun take(sequence: Long): Pair<SealedPushReplayWindow, Verdict> {
        if (sequence <= 0) return this to Verdict.INVALID
        if (sequence > highest) {
            val delta = sequence - highest
            val moved = if (delta >= WIDTH) BigInteger.ONE else bitmap.shiftLeft(delta.toInt()).setBit(0).and(MASK)
            return SealedPushReplayWindow(sequence, moved) to Verdict.ACCEPT
        }
        val offset = highest - sequence
        if (offset >= WIDTH) return this to Verdict.TOO_OLD
        if (bitmap.testBit(offset.toInt())) return this to Verdict.DUPLICATE
        return copy(bitmap = bitmap.setBit(offset.toInt())) to Verdict.ACCEPT
    }

    private companion object {
        const val WIDTH = 128
        val MASK: BigInteger = BigInteger.ONE.shiftLeft(WIDTH) - BigInteger.ONE
    }
}

/** What this phone remembers about one key. Only an envelope that authenticated may change it. */
internal data class SealedPushLedger(
    val window: SealedPushReplayWindow = SealedPushReplayWindow(),
    /** Structural key to the sequence number of its latest clear. */
    val cleared: Map<String, Long> = emptyMap(),
) {
    enum class Admission { SHOW, CLEAR, ALREADY_CLEARED, STALE, DUPLICATE, REFUSED }

    fun admit(payload: SealedPushPayload, sequence: Long, nowMs: Long): Pair<SealedPushLedger, Admission> {
        val (moved, verdict) = window.take(sequence)
        if (verdict == SealedPushReplayWindow.Verdict.DUPLICATE) return this to Admission.DUPLICATE
        if (verdict != SealedPushReplayWindow.Verdict.ACCEPT) return this to Admission.REFUSED
        val next = copy(window = moved)
        if (payload.op == "clear") {
            val all = cleared + (payload.structuralKey to maxOf(cleared[payload.structuralKey] ?: 0, sequence))
            val kept = all.entries.sortedByDescending { it.value }.take(MAX_CLEARED_KEYS).associate { it.key to it.value }
            return next.copy(cleared = kept) to Admission.CLEAR
        }
        val clearedAt = listOf(payload.structuralKey, SealedPushKeys.threadLevel(payload.structuralKey)).maxOf { cleared[it] ?: 0 }
        if (clearedAt > sequence) return next to Admission.ALREADY_CLEARED
        // Written so that no sender's time can overflow it.
        val stale = nowMs - payload.ttlSec * 1000 - STALE_SKEW_MS > payload.tsMs
        return next to if (stale) Admission.STALE else Admission.SHOW
    }

    fun toJson(): String = JSONObject()
        .put("highest", window.highest).put("bitmap", window.bitmap.toString(16)).put("cleared", JSONObject(cleared)).toString()

    companion object {
        const val MAX_CLEARED_KEYS = 256

        /**
         * How long after its lifetime an alert may still show: clocks differ, and a relay must not be able to hold one
         * back and ring it as new.
         */
        const val STALE_SKEW_MS = 10 * 60 * 1000L

        fun fromJson(raw: String): SealedPushLedger? = try {
            val json = JSONObject(raw)
            val cleared = json.getJSONObject("cleared")
            SealedPushLedger(
                SealedPushReplayWindow(json.getLong("highest"), BigInteger(json.getString("bitmap"), 16)),
                cleared.keys().asSequence().associateWith(cleared::getLong),
            )
        } catch (_: JSONException) {
            null
        } catch (_: NumberFormatException) {
            null
        }
    }
}

/**
 * Push keys and their ledgers in the app's encrypted store, which is never backed up or moved to another phone. The
 * messaging service runs in the app's process, so one lock covers every reader and writer.
 */
internal class SealedPushStore(private val secrets: SecureSecretStore) {
    fun keys(): List<SealedPushKey> = synchronized(LOCK) { load() }

    fun hasLedger(kid: String): Boolean = synchronized(LOCK) { ledger(kid) != null }

    /** Stores a new key with an empty ledger. The ledger comes first: a key is never named back without one. */
    fun add(key: SealedPushKey): Boolean = synchronized(LOCK) {
        (ledger(key.kid) != null || secrets.putString(LEDGER + key.kid, SealedPushLedger().toJson())) &&
            save(load().filter { it.kid != key.kid } + key)
    }

    /**
     * Admits one authentic push and stores the ledger before the answer is used. Null when the key has no ledger or
     * it could not be stored.
     */
    fun admit(kid: String, payload: SealedPushPayload, sequence: Long, nowMs: Long): SealedPushLedger.Admission? = synchronized(LOCK) {
        val before = ledger(kid) ?: return null
        val (after, admission) = before.admit(payload, sequence, nowMs)
        admission.takeIf { after == before || secrets.putString(LEDGER + kid, after.toJson()) }
    }

    /** Keeps the newest [count] keys of a computer up to [epoch], and every later one. False when the others could not be removed. */
    fun prune(pairedAs: String, count: Int, epoch: Long = Long.MAX_VALUE): Boolean = synchronized(LOCK) {
        val all = load()
        val old = all.filter { it.pairedAs == pairedAs && it.epoch <= epoch }.sortedByDescending { it.epoch }.drop(count).map { it.kid }.toSet()
        if (old.isEmpty()) return true
        if (!save(all.filter { it.kid !in old })) return false
        old.forEach { secrets.remove(LEDGER + it) }
        true
    }

    /** The computer seals with [kid] now, so its other keys of the same or a later epoch are from before it started over. */
    fun confirm(pairedAs: String, kid: String, epoch: Long): Unit = synchronized(LOCK) {
        val all = load()
        val stale = all.filter { it.pairedAs == pairedAs && it.kid != kid && it.epoch >= epoch }.map { it.kid }.toSet()
        if (stale.isNotEmpty() && save(all.filter { it.kid !in stale })) stale.forEach { secrets.remove(LEDGER + it) }
        // An alert sealed with the key before this one may still be on its way.
        prune(pairedAs, count = 2, epoch = epoch)
    }

    private fun ledger(kid: String): SealedPushLedger? = secrets.getString(LEDGER + kid)?.let(SealedPushLedger::fromJson)

    private fun load(): List<SealedPushKey> = try {
        val array = JSONArray(secrets.getString(KEYS) ?: "[]")
        (0 until array.length()).mapNotNull { i ->
            val o = array.getJSONObject(i)
            val root = fromBase64Url(o.getString("root"))?.takeIf { it.size == 32 } ?: return@mapNotNull null
            SealedPushKey(o.getString("account"), o.getString("device"), o.getString("environment"), o.getString("pairedAs"), o.getLong("epoch"), root)
        }
    } catch (_: JSONException) {
        emptyList()
    }

    private fun save(keys: List<SealedPushKey>): Boolean = secrets.putString(
        KEYS,
        JSONArray().apply {
            keys.forEach { k ->
                put(
                    JSONObject().put("account", k.accountId).put("device", k.deviceId).put("environment", k.environmentId)
                        .put("pairedAs", k.pairedAs).put("epoch", k.epoch).put("root", base64Url(k.root)),
                )
            }
        }.toString(),
    )

    private companion object {
        val LOCK = Any()
        const val KEYS = "push_seal.v1.keys"
        const val LEDGER = "push_seal.v1.ledger."
    }
}
