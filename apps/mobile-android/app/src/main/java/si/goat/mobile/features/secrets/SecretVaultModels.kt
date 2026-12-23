package si.goat.mobile.features.secrets

import java.io.ByteArrayOutputStream
import java.net.IDN
import java.net.URI
import java.nio.ByteBuffer
import java.security.MessageDigest
import java.util.Locale
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.inbox.InboxSecretKind

/**
 * How a typed secret travels to the machine that asked for it. The host reports it as `routeTrust` when the card asks with
 * `open_secret_intake`. Anything the app does not understand becomes [UNVERIFIED], which locks the input.
 */
enum class SecretRouteTrustTier(val inputLocked: Boolean = false, val isWarning: Boolean = false) {
    /** The card cannot ask the host yet, so the app says nothing about it. */
    NOT_CONNECTED,

    /** The host does not offer `open_secret_intake`. */
    NOT_REPORTED,
    CHECKING(inputLocked = true),

    /** The host offers the check, but it did not answer. Locked, with a retry. */
    CHECK_FAILED(inputLocked = true, isWarning = true),
    LOCAL,
    DIRECT_ENCRYPTED,
    PEN_RELAY_SEALED,
    HUB_FORWARDED_SEALED,
    HUB_WEB_RELAYED(isWarning = true),

    /** A hub passes the answer on and nothing proves that only the target can open it. Locked until the person trusts the hub. */
    HUB_NOT_SEALED(inputLocked = true, isWarning = true),
    HUB_TRUSTED(isWarning = true),

    /** First direct connection: locked until the person compares the 6-digit number. */
    DIRECT_UNPINNED_SAS(inputLocked = true, isWarning = true),
    UNVERIFIED(inputLocked = true, isWarning = true),
}

data class SecretRouteTrust(
    val tier: SecretRouteTrustTier,
    val targetMachine: String? = null,
    val hubName: String? = null,
    /** The connected computer that passes the answer on, as this phone sees it. Null on a direct connection. */
    val hubId: String? = null,
    /** The way this phone checked, and the only one the answer may take. */
    val path: SecretAnswerPath? = null,
    val pqNegotiated: Boolean = false,
    val fileTtlSeconds: Long? = null,
)

/** A saved credential the host offers for this request. Metadata only, never a value. */
data class VaultChoiceItem(
    val id: String,
    val name: String,
    val origin: String? = null,
    val username: String? = null,
    val provider: String = LOCAL_VAULT_PROVIDER,
)

const val LOCAL_VAULT_PROVIDER = "local_vault"

/** Why the host did not fill the field from its vault. */
enum class SecretVaultSkipReason(val wire: String) {
    IDP_BLOCKED("idp_blocked"),
    ORIGIN_MISMATCH("origin_mismatch"),
    INSECURE_ORIGIN("insecure_origin"),
    ACCOUNT_CHOICE("account_choice"),
    VAULT_LOCKED("vault_locked"),
    OTHER_MACHINE("other_machine"),
    SANDBOX_BYPASS("sandbox_bypass"),
    NO_SECRET("no_secret"),
    FIELD_KIND("field_kind"),
    AGENT_SCRIPT("agent_script"),
    ;

    companion object {
        fun fromWire(raw: String?): SecretVaultSkipReason? = entries.firstOrNull { it.wire == raw }
    }
}

/** What the thread may say after an answer. [DELIVERED] is all a phone knows until the host confirms a fill. */
enum class SecretReceiptKind {
    DELIVERED,
    FILLED_ONCE,
    FILLED_AND_SAVED,
    FILLED_FROM_VAULT,
    UNCERTAIN,
    SECRET_FETCH,
    FILE_DELIVERY,
    DECLINED,
}

/** What the card knows about one secret request: the optional request fields plus the route the host reported. */
data class SecretVaultContext(
    val route: SecretRouteTrust = SecretRouteTrust(SecretRouteTrustTier.NOT_CONNECTED),
    val canonicalOrigin: String? = null,
    /** The host sent an origin the app cannot read as a plain web address. */
    val originRejected: Boolean = false,
    val choices: List<VaultChoiceItem> = emptyList(),
    val skip: SecretVaultSkipReason? = null,
    val previewImageDataUrl: String? = null,
    val phoneVaultCreate: Boolean = false,
    /** A code from a text message or email: worth filling in, never worth keeping. */
    val oneTimeCode: Boolean = false,
    /** False while the app has not read what the thread log says about this request, so nothing is known about an address. */
    val factsLoaded: Boolean = true,
) {
    val inputLocked: Boolean get() = route.tier.inputLocked || originRejected
}

private const val MAX_CHOICES = 20
private const val MAX_LABEL_CHARS = 80
private const val MAX_ID_CHARS = 1024

/** Reads the optional vault fields stored with a secret request. A missing field never fails the request. */
fun parseSecretVaultContext(secret: JSONObject): SecretVaultContext {
    // Hosts call it `siteOrigin`, the vault contract calls it `origin`. Two different addresses are as bad as an unreadable one.
    val rawOrigins = listOf("origin", "siteOrigin").map(secret::opt).filterNot { it == null || it == JSONObject.NULL }
    val origins = rawOrigins.map { canonicalSecretOrigin(it as? String) }.distinct()
    val origin = origins.singleOrNull()
    val skip = SecretVaultSkipReason.fromWire(secret.opt("vaultSkip") as? String)
    return SecretVaultContext(
        canonicalOrigin = origin,
        originRejected = rawOrigins.isNotEmpty() && origin == null,
        // Without its sandbox the host refuses every saved item, also one the person picks.
        choices = if (skip == SecretVaultSkipReason.SANDBOX_BYPASS) emptyList() else parseVaultChoices(secret.optJSONArray("vaultChoices")),
        skip = skip,
        previewImageDataUrl = (secret.opt("previewImageDataUrl") as? String)?.takeIf { it.startsWith("data:image/") },
        oneTimeCode = secret.opt("kind") == "code",
    )
}

/** The host's answer to `open_secret_intake`. */
sealed interface SecretIntakeResult {
    data class Reported(
        val route: SecretRouteTrust,
        val phoneVaultCreate: Boolean,
        val offer: SecretIntakeOffer? = null,
        /** The host sent an offer the app cannot read, so its address and computer were not compared. */
        val offerUnreadable: Boolean = false,
    ) : SecretIntakeResult

    /** An older host without the command. */
    data object Unsupported : SecretIntakeResult
    data object Failed : SecretIntakeResult
}

/** What a host's signed sealing offer is for. The signature itself is checked by the code that seals. */
data class SecretIntakeOffer(
    val hostId: String,
    val threadId: String,
    val requestId: String,
    val kind: String,
    val delivery: String?,
    val origin: String?,
    val expiresAtMs: Long,
    /** The complete offer as the host sent it, for the sealing code. */
    val raw: String,
) {
    /** A valid offer for another request on the same machine must not pass for this one. [hostId] comes from this phone's pairing. */
    fun isFor(hostId: String, expected: SecretOfferBinding, nowMs: Long): Boolean =
        this.hostId == hostId && threadId == expected.threadId && requestId == expected.requestId && kind == expected.kind &&
            delivery == expected.delivery && namesAddress(expected.origin) && expiresAtMs > nowMs

    /** An address on one side only, or one that cannot be read, is a difference too. */
    fun namesAddress(canonicalOrigin: String?): Boolean =
        if (origin == null) canonicalOrigin == null else canonicalOrigin != null && canonicalSecretOrigin(origin) == canonicalOrigin
}

/** The request on screen, in the terms of an offer. */
data class SecretOfferBinding(
    val threadId: String,
    val requestId: String,
    /** As hosts write it: `login`, `code`, `secret` or `card`. */
    val kind: String,
    val delivery: String?,
    val origin: String?,
)

private fun parseSecretIntakeOffer(json: JSONObject?): SecretIntakeOffer? {
    val meta = json?.optJSONObject("meta") ?: return null
    fun text(name: String) = (meta.opt(name) as? String)?.takeIf { it.isNotBlank() }
    // The vault contract leaves a field out when it has nothing to say. Any other type, also null, is not an offer.
    if (listOf("delivery", "canonicalOrigin").any { meta.has(it) && meta.opt(it) !is String }) return null
    // The same number types as the contract. JSON numbers with a fraction or out of range arrive as another type.
    val expiresAt = meta.opt("expiresAt").let { (it as? Long) ?: (it as? Int)?.toLong() } ?: return null
    if ((meta.opt("version") as? Int ?: -1) !in 0..0xFFFF || text("suite") == null || !isBase64Url(meta.opt("intakePub"), 43)) return null
    if (!isBase64Url(json.opt("hostSignPub"), 43) || !isBase64Url(json.opt("hostSig"), 86)) return null
    return SecretIntakeOffer(
        hostId = text("hostId") ?: return null,
        threadId = text("threadId") ?: return null,
        requestId = text("requestId") ?: return null,
        kind = text("kind") ?: return null,
        delivery = meta.opt("delivery") as? String,
        origin = meta.opt("canonicalOrigin") as? String,
        expiresAtMs = expiresAt,
        raw = json.toString(),
    )
}

private fun isBase64Url(value: Any?, chars: Int): Boolean =
    value is String && value.length == chars && value.all { it in 'A'..'Z' || it in 'a'..'z' || it in '0'..'9' || it == '-' || it == '_' }

fun SecretVaultContext.withIntake(result: SecretIntakeResult): SecretVaultContext = when (result) {
    is SecretIntakeResult.Reported -> copy(route = result.route, phoneVaultCreate = result.phoneVaultCreate)
    SecretIntakeResult.Unsupported -> copy(route = SecretRouteTrust(SecretRouteTrustTier.NOT_REPORTED), phoneVaultCreate = false)
    SecretIntakeResult.Failed -> copy(route = SecretRouteTrust(SecretRouteTrustTier.CHECK_FAILED), phoneVaultCreate = false)
}

/** Reads the `secretIntake` value of a command result. `routeTrust` is always present there, so a missing one is unverified. */
fun parseSecretIntake(intake: JSONObject): SecretIntakeResult.Reported {
    val offer = parseSecretIntakeOffer(intake.optJSONObject("offer"))
    return SecretIntakeResult.Reported(
        route = intake.opt("routeTrust").let {
            if (it == null || it == JSONObject.NULL) SecretRouteTrust(SecretRouteTrustTier.UNVERIFIED) else parseSecretRouteTrust(it)
        },
        phoneVaultCreate = intake.opt("phoneVaultCreate") == true,
        offer = offer,
        offerUnreadable = offer == null && intake.has("offer"),
    )
}

/** Fails closed: only an absent field is neutral, everything unknown or contradictory is [SecretRouteTrustTier.UNVERIFIED]. */
fun parseSecretRouteTrust(raw: Any?): SecretRouteTrust {
    if (raw == null || raw == JSONObject.NULL) return SecretRouteTrust(SecretRouteTrustTier.NOT_REPORTED)
    val json = raw as? JSONObject ?: return SecretRouteTrust(SecretRouteTrustTier.UNVERIFIED)
    val lockEnabled = json.opt("penLockEnabled") == true
    val lockRequired = when (val value = json.opt("penLockRequired")) {
        null, JSONObject.NULL, false -> false
        else -> value == true || value !is Boolean
    }
    val tier = when (json.opt("kind") as? String) {
        "local" -> SecretRouteTrustTier.LOCAL
        "direct_encrypted" -> SecretRouteTrustTier.DIRECT_ENCRYPTED
        "pen_relay_sealed" -> if (lockEnabled) SecretRouteTrustTier.PEN_RELAY_SEALED else SecretRouteTrustTier.UNVERIFIED
        "hub_forwarded_sealed" -> SecretRouteTrustTier.HUB_FORWARDED_SEALED
        "hub_web_relayed" -> SecretRouteTrustTier.HUB_WEB_RELAYED
        "direct_unpinned_sas" -> SecretRouteTrustTier.DIRECT_UNPINNED_SAS
        else -> SecretRouteTrustTier.UNVERIFIED
    }
    return SecretRouteTrust(
        tier = if (lockRequired && !lockEnabled) SecretRouteTrustTier.UNVERIFIED else tier,
        targetMachine = machineName(json.opt("targetMachine")),
        hubName = machineName(json.opt("hubName")),
        pqNegotiated = json.opt("pqNegotiated") == true,
        fileTtlSeconds = (json.opt("fileTtlSeconds") as? Number)?.toLong()?.takeIf { it > 0 },
    )
}

private fun machineName(raw: Any?): String? = displayLabel(
    when (raw) {
        is String -> raw
        is JSONObject -> raw.opt("name") as? String
        else -> null
    },
)

private fun parseVaultChoices(raw: JSONArray?): List<VaultChoiceItem> {
    if (raw == null) return emptyList()
    val seen = HashSet<String>()
    return (0 until raw.length()).asSequence()
        .mapNotNull { raw.optJSONObject(it) }
        .mapNotNull { json ->
            val id = (json.opt("id") as? String)?.takeIf { it.isNotBlank() && it.length <= MAX_ID_CHARS } ?: return@mapNotNull null
            val name = displayLabel(json.opt("name") as? String) ?: return@mapNotNull null
            val provider = when (val value = json.opt("provider")) {
                null, JSONObject.NULL -> LOCAL_VAULT_PROVIDER
                is String -> value.trim().ifEmpty { return@mapNotNull null }
                else -> return@mapNotNull null
            }
            VaultChoiceItem(
                id = id,
                name = name,
                origin = canonicalSecretOrigin(json.opt("origin") as? String),
                username = displayLabel(json.opt("username") as? String),
                provider = provider,
            )
        }
        .filter { seen.add(it.provider + "\u0000" + it.id) }
        .take(MAX_CHOICES)
        .toList()
}

/**
 * The scheme, host and port of [raw], or null when it is not a plain web origin. User info is refused because
 * `https://bank.com@evil.com` reads like the bank, and names are shown in their ASCII form so look-alike letters stay visible.
 */
fun canonicalSecretOrigin(raw: String?): String? {
    val text = raw?.trim()?.takeIf { it.isNotEmpty() && it.length <= 2048 } ?: return null
    return runCatching {
        val schemeEnd = text.indexOf("://")
        if (schemeEnd <= 0) return null
        val authorityEnd = text.indexOfAny(charArrayOf('/', '?', '#', '\\'), schemeEnd + 3).let { if (it < 0) text.length else it }
        val authority = text.substring(schemeEnd + 3, authorityEnd)
        if (authority.isEmpty() || '@' in authority) return null
        val ascii = if (authority.startsWith("[")) authority else {
            val colon = authority.lastIndexOf(':')
            val host = if (colon >= 0) authority.substring(0, colon) else authority
            val port = if (colon >= 0) authority.substring(colon) else ""
            IDN.toASCII(host, IDN.USE_STD3_ASCII_RULES) + port
        }
        val scheme = text.substring(0, schemeEnd).lowercase(Locale.ROOT)
        val uri = URI("$scheme://$ascii")
        val host = uri.host?.lowercase(Locale.ROOT) ?: return null
        val defaultPort = when (scheme) {
            "https" -> 443
            "http" -> 80
            else -> return null
        }
        if (uri.port > 65535 || uri.port == 0) return null
        if (uri.port < 0 || uri.port == defaultPort) "$scheme://$host" else "$scheme://$host:${uri.port}"
    }.getOrNull()
}

/** Text from a host or an agent, without control and direction characters that could rearrange a security line. */
internal fun displayLabel(raw: String?, maxChars: Int = MAX_LABEL_CHARS): String? {
    if (raw == null) return null
    val clean = buildString {
        for (ch in raw) {
            when {
                ch == '\n' || ch == '\r' || ch == '\t' -> append(' ')
                Character.isISOControl(ch) || Character.getType(ch) == Character.FORMAT.toInt() -> Unit
                else -> append(ch)
            }
        }
    }.trim()
    if (clean.isEmpty()) return null
    if (clean.length <= maxChars) return clean
    val cut = if (Character.isHighSurrogate(clean[maxChars - 2])) maxChars - 2 else maxChars - 1
    return clean.substring(0, cut) + "…"
}

/** What the person saw when they started to answer. A difference at send time stops the answer. */
data class SecretAnswerTarget(
    val requestId: String,
    val kind: InboxSecretKind,
    val tier: SecretRouteTrustTier,
    val targetMachine: String?,
    val hubId: String?,
    val path: SecretAnswerPath?,
    val origin: String?,
)

fun SecretVaultContext.answerTarget(requestId: String, kind: InboxSecretKind) =
    SecretAnswerTarget(requestId, kind, route.tier, route.targetMachine, route.hubId, route.path, canonicalOrigin)

/**
 * A key held for a message: its name and a masked preview. The value stays in [PendingComposerSecretsStore]. A pasted key is not
 * [secured] until the person agrees to keep it private; it is out of the text either way. With a [providerId], the value is a
 * reference that provider reads. Once its message is [sent], a key leaves the composer and can still answer a request.
 */
data class PendingComposerSecretChip(
    val id: String,
    val name: String,
    val masked: String,
    val secured: Boolean = true,
    val providerId: String = "",
    val sent: Boolean = false,
)

/** Keeps secret references out of editable text. A message carries `[secret:NAME]` only from the moment it is sent. */
object ComposerSecretReferences {
    data class Stripped(val text: String, val names: List<String>)

    private const val NAME = "[A-Za-z_][A-Za-z0-9_]{0,63}"
    /** The last form names a file that a host keeps secrets in. "notes (saved in `docs/plan.md`)" is ordinary text. */
    private val references = Regex(
        """\[secret:($NAME)]""" +
            """|\[($NAME)]\((?:goat|t3)-context://v1/secret[^\s)]{0,200}\)""" +
            """|\b($NAME) \(saved in `[^`\r\n]{0,1000}/(?:secrets/files|secret-files)/[^`\r\n]{1,128}`(?:;[^()\r\n]{0,200})?\)""",
    )

    fun strip(text: String): Stripped {
        if ("[secret:" !in text && "-context://v1/secret" !in text && "(saved in " !in text) return Stripped(text, emptyList())
        val names = LinkedHashSet<String>()
        val out = StringBuilder()
        var cursor = 0
        for (match in references.findAll(text)) {
            names += match.groupValues.drop(1).first { it.isNotEmpty() }
            out.append(text, cursor, match.range.first)
            cursor = match.range.last + 1
            // One of the two spaces around a removed reference goes with it.
            val atGap = out.isEmpty() || out.last().isWhitespace()
            if (atGap && cursor < text.length && text[cursor] == ' ') cursor++
        }
        out.append(text, cursor, text.length)
        return Stripped(if (names.isEmpty()) text else out.toString().trimEnd(' '), names.toList())
    }

    /** One line of text for a list, with each reference shown as its name. */
    fun readable(text: String): String = references.replace(text) { match -> match.groupValues.drop(1).first { it.isNotEmpty() } }

    fun outgoingText(text: String, names: List<String>): String {
        if (names.isEmpty()) return text
        val markers = names.distinct().joinToString(" ") { "[secret:$it]" }
        return if (text.isBlank()) markers else text.trimEnd() + " " + markers
    }
}

/**
 * The parts of a sealed envelope the device signature covers, in the draft layout of the host lane (board event 21).
 * Sealing itself happens in the shared Rust code; this class never holds a plain value.
 */
class SealedSecretEnvelopePayload(
    val version: Int,
    val suite: String,
    val hostId: String,
    val threadId: String,
    val requestId: String,
    val kind: String,
    val delivery: String?,
    val canonicalOrigin: String?,
    val expiresAtMs: Long,
    val intakePublicKey: ByteArray,
    val deviceId: String,
    val deviceKeyId: ByteArray,
    val ephemeralPublicKey: ByteArray,
    val nonce: ByteArray,
    val ciphertext: ByteArray,
) {
    init {
        require(version in 0..0xFFFF) { "version" }
        require(intakePublicKey.size == 32 && ephemeralPublicKey.size == 32) { "public key size" }
        require(deviceKeyId.size == 16) { "device key id size" }
        require(nonce.size == 12) { "nonce size" }
    }

    /** enc("goat2.secret-envelope.v1.device", fields 1 to 15). */
    fun deviceTranscript(): ByteArray {
        val out = ByteArrayOutputStream()
        val purpose = DEVICE_PURPOSE.toByteArray(Charsets.UTF_8)
        out.write(int32(purpose.size))
        out.write(purpose)
        val fields: List<ByteArray?> = listOf(
            ByteBuffer.allocate(2).putShort(version.toShort()).array(),
            suite.toByteArray(Charsets.UTF_8),
            hostId.toByteArray(Charsets.UTF_8),
            threadId.toByteArray(Charsets.UTF_8),
            requestId.toByteArray(Charsets.UTF_8),
            kind.toByteArray(Charsets.UTF_8),
            delivery?.toByteArray(Charsets.UTF_8),
            canonicalOrigin?.toByteArray(Charsets.UTF_8),
            ByteBuffer.allocate(8).putLong(expiresAtMs).array(),
            intakePublicKey,
            deviceId.toByteArray(Charsets.UTF_8),
            deviceKeyId,
            ephemeralPublicKey,
            nonce,
            ciphertext,
        )
        fields.forEachIndexed { index, value ->
            out.write(index + 1)
            out.write(if (value == null) 0 else 1)
            out.write(int32(value?.size ?: 0))
            if (value != null) out.write(value)
        }
        return out.toByteArray()
    }

    override fun toString() = "SealedSecretEnvelopePayload(requestId=$requestId, [redacted])"

    companion object {
        const val SUITE_V1 = "x25519-hkdf-sha256-chacha20poly1305-ed25519"
        const val DEVICE_PURPOSE = "goat2.secret-envelope.v1.device"

        /** The first 16 bytes of SHA-256 over the raw Ed25519 public key. */
        fun deviceKeyId(publicKey: ByteArray): ByteArray =
            MessageDigest.getInstance("SHA-256").digest(publicKey).copyOf(16)

        private fun int32(value: Int): ByteArray = ByteBuffer.allocate(4).putInt(value).array()
    }
}

/** One comparison of the 6-digit number between this phone and a host reached without Pen. */
data class DirectSasVerificationState(
    val hostId: String,
    val machineName: String,
    val safetyNumber: String,
    val hostPublicKey: String,
) {
    /** Six ASCII digits, or the comparison is impossible. */
    val digits: String? get() = safetyNumber.takeIf { it.length == 6 && it.all { ch -> ch in '0'..'9' } }
}
