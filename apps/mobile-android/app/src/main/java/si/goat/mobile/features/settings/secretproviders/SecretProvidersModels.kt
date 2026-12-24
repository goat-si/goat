package si.goat.mobile.features.settings.secretproviders

import org.json.JSONArray
import org.json.JSONObject

/** One entry of a computer's 1Password accounts. [account] is a sign-in address or account id and never a credential. */
data class OnePasswordAccount(
    /** References carry it as their provider, so it cannot be changed later. */
    val id: String,
    val label: String? = null,
    val account: String,
    /** Vault for references that name only an item and a field. */
    val vault: String? = null,
) {
    val title: String get() = label ?: id

    fun toJson(): JSONObject = JSONObject().put("id", id).put("account", account).apply {
        label?.let { put("label", it) }
        vault?.let { put("vault", it) }
    }
}

enum class ProviderUseKind(val wire: String) {
    PROJECT("project"),
    MCP_SERVER("mcp_server"),
    OTHER(""),
}

/** A place that reads from an account. It never names the item. */
data class ProviderUse(val kind: ProviderUseKind, val name: String)

enum class ProviderTestResult(val wire: String) {
    OK("ok"),
    CLI_MISSING("cli_missing"),
    SIGNED_OUT("signed_out"),
    VAULT_NOT_FOUND("vault_not_found"),
    TIMED_OUT("timed_out"),
    BUSY("busy"),
    FAILED("failed"),
    ;

    companion object {
        /** A result that a newer computer sends reads as a failure. */
        fun fromWire(raw: String?): ProviderTestResult = entries.firstOrNull { it.wire == raw } ?: FAILED
    }
}

data class SecretProvidersReply(
    val revision: String,
    val accounts: List<OnePasswordAccount>,
    /** Set by a question where an account is used, and by a removal that was not done because of these places. */
    val uses: List<ProviderUse>? = null,
    val test: ProviderTestResult? = null,
)

/** Null when it is not a reply at all. Entries that cannot be read are left out. */
internal fun parseSecretProvidersReply(json: JSONObject?): SecretProvidersReply? {
    val revision = json?.opt("revision") as? String ?: return null
    val accounts = json.optJSONArray("accounts") ?: return null
    return SecretProvidersReply(
        revision = revision,
        accounts = accounts.objects().mapNotNull { entry ->
            OnePasswordAccount(
                id = entry.text("id") ?: return@mapNotNull null,
                label = entry.text("label"),
                account = entry.text("account") ?: return@mapNotNull null,
                vault = entry.text("vault"),
            )
        },
        uses = json.optJSONArray("uses")?.objects()?.mapNotNull { entry ->
            val kind = entry.opt("kind") as? String
            ProviderUse(ProviderUseKind.entries.firstOrNull { it.wire == kind } ?: ProviderUseKind.OTHER, entry.text("name") ?: return@mapNotNull null)
        },
        test = if (json.isNull("test")) null else ProviderTestResult.fromWire(json.opt("test") as? String),
    )
}

private fun JSONArray.objects(): List<JSONObject> = (0 until length()).mapNotNull(::optJSONObject)

private fun JSONObject.text(name: String): String? = (opt(name) as? String)?.trim()?.takeIf { it.isNotEmpty() }

/** The same rules as on the computer, so that a mistake shows before anything is sent. */
internal object OnePasswordAccountRules {
    private val id = Regex("[A-Za-z0-9][A-Za-z0-9_-]{0,63}")
    private const val MAX_LABEL_CHARS = 64

    fun problem(account: OnePasswordAccount): ProvidersProblem? = when {
        !id.matches(account.id) -> ProvidersProblem.INVALID_ID
        account.label != null && (account.label.codePointCount(0, account.label.length) > MAX_LABEL_CHARS || account.label.any(Char::isISOControl)) ->
            ProvidersProblem.INVALID_LABEL
        account.account.isBlank() || account.account.any { it.isWhitespace() || it.isISOControl() } -> ProvidersProblem.INVALID_ACCOUNT
        account.vault?.startsWith("-") == true || account.vault?.any(Char::isISOControl) == true -> ProvidersProblem.INVALID_VAULT
        else -> null
    }
}

enum class ProvidersProblem {
    OFFLINE, NOT_SUPPORTED, NOT_ALLOWED, CHANGED, DAMAGED_FILE, INVALID_ID, INVALID_LABEL, INVALID_ACCOUNT, INVALID_VAULT, NOT_ACCEPTED, FAILED,
}
