package si.goat.mobile.core.push

import android.util.Base64
import java.security.GeneralSecurityException
import java.security.MessageDigest
import javax.crypto.Cipher
import javax.crypto.Mac
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec
import org.json.JSONException
import org.json.JSONObject

// Sealed pushes, "goat.push.seal.v1": the phone's half. The wire format and every derivation string are those of
// crates/goat2-contracts/src/sealed_push.rs; both read tests/fixtures/sealed_push_vectors_v1.json.

/** What the relay carried: readable by anyone, trusted by nobody until it opens. */
internal data class SealedPushEnvelope(
    val version: Int,
    val kid: String,
    val epoch: Long,
    val sequence: Long,
    val op: String,
    val collapseToken: String,
    val ciphertext: String,
) {
    companion object {
        const val MAX_CIPHERTEXT_CHARS = 2752
        const val MAX_SEQUENCE = (1L shl 53) - 1

        fun isPresent(data: Map<String, String>): Boolean = data.containsKey("goat_seal_v")

        /** Null when the message carries an envelope that cannot be read. */
        fun of(data: Map<String, String>): SealedPushEnvelope? {
            return SealedPushEnvelope(
                version = data["goat_seal_v"]?.toIntOrNull() ?: return null,
                kid = data["goat_seal_kid"] ?: return null,
                epoch = data["goat_seal_ep"]?.toLongOrNull()?.takeIf { it in 1..0xFFFF_FFFFL } ?: return null,
                sequence = data["goat_seal_seq"]?.toLongOrNull()?.takeIf { it in 1..MAX_SEQUENCE } ?: return null,
                op = data["goat_seal_op"]?.takeIf { it == "alert" || it == "clear" } ?: return null,
                collapseToken = data["goat_seal_c"] ?: return null,
                ciphertext = data["goat_seal_ct"]?.takeIf { it.length <= MAX_CIPHERTEXT_CHARS } ?: return null,
            )
        }
    }
}

/** The sealed plaintext. Unknown members are refused: a change of meaning needs a new version. */
internal data class SealedPushPayload(
    val op: String,
    val eventId: String,
    val kind: String,
    val structuralKey: String,
    val environmentId: String,
    val threadId: String,
    val botId: String?,
    val requestId: String?,
    val title: String?,
    val subtitle: String?,
    val body: String?,
    /** The kind of request, or why a run ended. */
    val detail: String?,
    /** The body is not the whole request. */
    val bodyCut: Boolean,
    val badgeCount: Long?,
    val tsMs: Long,
    val ttlSec: Long,
) {
    companion object {
        private val MEMBERS = setOf(
            "v", "op", "eventId", "kind", "structuralKey", "environmentId", "threadId", "botId", "requestId",
            "title", "subtitle", "body", "detail", "bodyCut", "badgeCount", "tsMs", "ttlSec",
        )

        fun read(plaintext: ByteArray): SealedPushPayload? = try {
            val json = JSONObject(String(plaintext, Charsets.UTF_8))
            if (json.keys().asSequence().all(MEMBERS::contains) && json.whole("v") == 1L) fields(json)?.takeIf { it.isValid() } else null
        } catch (_: JSONException) {
            null
        }

        private fun fields(json: JSONObject): SealedPushPayload? {
            return SealedPushPayload(
                op = json.text("op") ?: return null,
                eventId = json.text("eventId") ?: return null,
                kind = json.text("kind") ?: return null,
                structuralKey = json.text("structuralKey") ?: return null,
                environmentId = json.text("environmentId") ?: return null,
                threadId = json.text("threadId") ?: return null,
                botId = json.text("botId"),
                requestId = json.text("requestId"),
                title = json.text("title"),
                subtitle = json.text("subtitle"),
                body = json.text("body"),
                detail = json.text("detail"),
                bodyCut = json.present("bodyCut")?.let { it as? Boolean ?: throw JSONException("bodyCut is not true or false") } ?: false,
                badgeCount = json.whole("badgeCount"),
                tsMs = json.whole("tsMs") ?: return null,
                ttlSec = json.whole("ttlSec") ?: return null,
            )
        }

        private fun JSONObject.present(name: String): Any? = opt(name).takeIf { it != null && it != JSONObject.NULL }

        private fun JSONObject.text(name: String): String? =
            present(name)?.let { it as? String ?: throw JSONException("$name is not text") }

        private fun JSONObject.whole(name: String): Long? = present(name)?.let {
            if (it is Int || it is Long) (it as Number).toLong() else throw JSONException("$name is not a whole number")
        }
    }

    private fun isValid(): Boolean {
        fun id(s: String) = s.isNotEmpty() && s.utf8Size() <= 256 && s.none(Char::isISOControl)
        fun text(s: String?, max: Int) = s == null || s.utf8Size() <= max
        return listOfNotNull(eventId, kind, environmentId, threadId, botId, requestId, detail).all(::id) &&
            SealedPushKeys.isValid(structuralKey) &&
            structuralKey.startsWith(SealedPushKeys.environmentPart(environmentId) + "/") &&
            text(title, 120) && text(subtitle, 120) && text(body, 240) &&
            (badgeCount == null || badgeCount in 0..1_000_000) && tsMs > 0 && ttlSec in 1..0xFFFF_FFFFL &&
            (op == "alert" || (op == "clear" && title == null && subtitle == null && body == null && detail == null && !bodyCut))
    }

    private fun String.utf8Size() = toByteArray(Charsets.UTF_8).size
}

/** Structural keys name what an alert is about: env:E/thr:T, env:E/thr:T/req:R or env:E/bot:B/thr:T. */
internal object SealedPushKeys {
    private val KEY = Regex("[A-Za-z0-9._:/-]{1,256}")
    private val WORD = Regex("[A-Za-z0-9._-]{1,72}")

    fun isValid(key: String): Boolean = KEY.matches(key)

    fun environmentPart(id: String): String = "env:" + component(id)

    /** The key of an alert that is only known by its ids, such as one the socket delivered. */
    fun of(environmentId: String, threadId: String, requestId: String?): String {
        val thread = environmentPart(environmentId) + "/thr:" + component(threadId)
        return if (requestId == null) thread else thread + "/req:" + component(requestId)
    }

    /** The key of an alert, as the computer builds it. */
    fun of(environmentId: String, kind: String, threadId: String, botId: String?, requestId: String?): String = when {
        kind == "needs_you" -> of(environmentId, threadId, requestId)
        kind == "bot_reply" && botId != null -> environmentPart(environmentId) + "/bot:" + component(botId) + "/thr:" + component(threadId)
        else -> of(environmentId, threadId, null)
    }

    /** The thread's own key; clearing it clears every alert of the thread. */
    fun threadLevel(key: String): String {
        val parts = key.split('/')
        val env = parts.firstOrNull { it.startsWith("env:") }
        val thread = parts.firstOrNull { it.startsWith("thr:") }
        return if (env != null && thread != null) "$env/$thread" else key
    }

    fun clearCovers(cleared: String, alert: String): Boolean = cleared == alert || cleared == threadLevel(alert)

    private fun component(id: String): String =
        if (WORD.matches(id) && !id.startsWith("h.")) id else "h." + sha256(id.toByteArray(Charsets.UTF_8)).copyOf(16).toHex()
}

internal class SealedPushException(val reason: Reason) : Exception(reason.name) {
    enum class Reason { KEY, ENVELOPE, AUTHENTICATION, PAYLOAD }
}

/** A key one paired computer seals this phone's pushes with, and the address it is good for. */
internal class SealedPushKey(
    val accountId: String,
    val deviceId: String,
    /** The computer's own environment id, as its payloads carry it. */
    val environmentId: String,
    /** The id this app keeps the computer under. */
    val pairedAs: String,
    val epoch: Long,
    val root: ByteArray,
) {
    val kid: String = base64Url(sha256(domain("kid"), root).copyOf(16))

    override fun toString(): String = "SealedPushKey(epoch=$epoch)"

    fun collapseToken(structuralKey: String): String =
        sha256(domain("collapse"), root, NUL, structuralKey.toByteArray(Charsets.UTF_8)).copyOf(16).toHex()

    fun salt(): ByteArray = sha256(domain("salt"), accountId.toByteArray(Charsets.UTF_8), NUL, deviceId.toByteArray(Charsets.UTF_8))

    /** The content key and nonce of one sequence number. */
    fun derive(epoch: Long, sequence: Long): Pair<ByteArray, ByteArray> {
        val counter = ByteArray(12) { i -> (if (i < 4) epoch shr (24 - 8 * i) else sequence shr (56 - 8 * (i - 4))).toByte() }
        val extracted = hmac(salt(), root)
        // HKDF-Expand; one block covers both lengths.
        fun expand(name: String, length: Int) = hmac(extracted, domain(name), counter, byteArrayOf(1)).copyOf(length)
        return expand("cek", 32) to expand("nonce", 12)
    }

    fun associatedData(e: SealedPushEnvelope): ByteArray = domain("aad") +
        listOf(accountId, deviceId, e.epoch.toString(), e.sequence.toString(), e.op, e.collapseToken).joinToString("\u0000").toByteArray(Charsets.UTF_8)

    /** The authenticated plaintext, before it is read as a payload. */
    fun openBytes(e: SealedPushEnvelope): ByteArray {
        if (e.version != 1 || e.kid != kid || e.epoch != epoch) throw SealedPushException(SealedPushException.Reason.KEY)
        val data = fromBase64Url(e.ciphertext)?.takeIf { it.size in 17..(MAX_PLAINTEXT_BYTES + 16) }
            ?: throw SealedPushException(SealedPushException.Reason.ENVELOPE)
        val (content, nonce) = derive(e.epoch, e.sequence)
        try {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, SecretKeySpec(content, "AES"), GCMParameterSpec(128, nonce))
            cipher.updateAAD(associatedData(e))
            return cipher.doFinal(data)
        } catch (_: GeneralSecurityException) {
            throw SealedPushException(SealedPushException.Reason.AUTHENTICATION)
        } finally {
            content.fill(0)
        }
    }

    /**
     * The payload, when it authenticates and says what its envelope says, from the computer this key belongs to: one
     * computer cannot speak for another.
     */
    fun open(e: SealedPushEnvelope): SealedPushPayload {
        val payload = SealedPushPayload.read(openBytes(e))
        if (payload == null || payload.op != e.op || payload.environmentId != environmentId || collapseToken(payload.structuralKey) != e.collapseToken) {
            throw SealedPushException(SealedPushException.Reason.PAYLOAD)
        }
        return payload
    }

    companion object {
        const val MAX_PLAINTEXT_BYTES = 2048
        private val NUL = byteArrayOf(0)

        private fun domain(name: String): ByteArray = "goat.push.seal.v1.$name\u0000".toByteArray(Charsets.UTF_8)
    }
}

private fun sha256(vararg parts: ByteArray): ByteArray =
    MessageDigest.getInstance("SHA-256").apply { parts.forEach(::update) }.digest()

private fun hmac(key: ByteArray, vararg parts: ByteArray): ByteArray =
    Mac.getInstance("HmacSHA256").apply { init(SecretKeySpec(key, "HmacSHA256")); parts.forEach(::update) }.doFinal()

internal fun ByteArray.toHex(): String = joinToString("") { "%02x".format(it.toInt() and 0xFF) }

private const val BASE64_URL = Base64.URL_SAFE or Base64.NO_PADDING or Base64.NO_WRAP

internal fun base64Url(bytes: ByteArray): String = Base64.encodeToString(bytes, BASE64_URL)

/** base64url without padding. */
internal fun fromBase64Url(text: String): ByteArray? =
    if ('=' in text) null else try { Base64.decode(text, BASE64_URL) } catch (_: IllegalArgumentException) { null }
