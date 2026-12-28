package si.goat.mobile.features.threads

import java.util.Locale

/** Drivers whose instances keep their own sign-in and limits (`apps/web/src/providers/view.ts` SEPARATE_ACCOUNT_DRIVERS). */
internal val SEPARATE_ACCOUNT_DRIVERS: Set<String> = linkedSetOf("codex", "claudeAgent", "antigravity", "grok")

/** Colours an extra account gets when nobody chose one. Each keeps 3:1 or more on the light and the dark card. */
internal val PROVIDER_ACCOUNT_COLORS: List<String> =
    listOf("#3B82F6", "#D9480F", "#2F9E44", "#AE3EC9", "#0C8599", "#E03131", "#997404", "#7950F2")

private const val ACP_REGISTRY_DRIVER = "acpRegistry"
private val ACCENT_SHAPE = Regex("^#[0-9a-fA-F]{6}$")
private val ADDRESS_SHAPE = Regex("""[^\s@<>()]+@[^\s@<>()]+""")
private val CAMEL_HUMP = Regex("([a-z])([A-Z])")
private val SLUG_BREAK = Regex("[_-]+")

/** The first account of a driver has the driver's own id; the computer never lets it be removed. */
internal fun isDefaultProviderInstance(driver: String, instanceId: String): Boolean = instanceId == driver

internal fun normalizeProviderAccent(raw: String?): String? = raw?.trim()?.takeIf(ACCENT_SHAPE::matches)

/** `j•••@goat.si`, or null when [email] is not an address, so that nothing unexpected is shown as one. */
internal fun maskProviderEmail(email: String?): String? {
    val address = email?.trim().orEmpty()
    val at = address.indexOf('@')
    return if (at <= 0 || at == address.lastIndex) null else "${address.first()}•••${address.substring(at)}"
}

/** A free-text account label with every address in it masked. */
internal fun maskProviderLabel(label: String?): String? =
    label?.trim()?.ifEmpty { null }?.replace(ADDRESS_SHAPE) { maskProviderEmail(it.value) ?: "•••" }

internal fun providerDriverLabel(driver: String): String = when (driver.trim().lowercase(Locale.US)) {
    "codex" -> "Codex"
    "claudeagent", "claude" -> "Claude"
    "cursor", "cursorcloud" -> "Cursor"
    "gemini-cli", "geminicli" -> "Gemini CLI"
    "opencode" -> "OpenCode"
    "antigravity" -> "Antigravity"
    "grok" -> "Grok"
    "aside" -> "Aside"
    else -> driver.trim().replaceFirstChar { it.uppercaseChar() }
}

/**
 * The name a person typed, else [accountName], what the sign-in says the account is. An extra account with neither reads
 * "Codex 2", never a second "Codex" (PC `resolveProviderInstanceDisplayName`).
 */
internal fun providerInstanceDisplayName(driver: String, instanceId: String, wireName: String?, accountName: String? = null): String {
    val wire = wireName?.trim().orEmpty()
    if (driver.equals("acpRegistry", ignoreCase = true) && instanceId.filter { it.isLetterOrDigit() }.lowercase() in setOf("gemini", "acpregistrygemini") && (wire.isEmpty() || wire == "Gemini")) return "Gemini CLI"
    val driverLabel = providerDriverLabel(driver)
    val typed = maskProviderLabel(wireName)
    return when {
        typed != null && typed != driverLabel -> typed
        accountName != null && driver != ACP_REGISTRY_DRIVER -> maskProviderLabel(accountName) ?: driverLabel
        !isDefaultProviderInstance(driver, instanceId) -> humanizeSlug(instanceId).ifEmpty { driverLabel }
        else -> driverLabel
    }
}

private fun humanizeSlug(slug: String): String = slug.replace(CAMEL_HUMP, "$1 $2").replace(SLUG_BREAK, " ").trim()
    .split(' ').joinToString(" ") { word -> word.replaceFirstChar { it.uppercaseChar() } }

/** One provider instance as the computer lists it, with the colour picked on this phone. */
internal data class ProviderAccountSeed(
    val instanceId: String,
    val driver: String,
    val enabled: Boolean = true,
    val wireAccent: String? = null,
    val pickedAccent: String? = null,
)

/** How an account is told apart from the others of its driver. A null [accent] draws no dot. */
internal data class ProviderAccountLook(val hasSiblings: Boolean = false, val accent: String? = null)

/**
 * The look of every account, keyed by instance id. A colour from the computer wins, then one picked on this phone, then an
 * automatic one. Automatic colours start at a hash of the id and take the next free one, so accounts of one driver differ
 * (up to the size of the palette) and the order of the frame does not matter. Registry agents are separate programs.
 */
internal fun providerAccountLooks(seeds: List<ProviderAccountSeed>): Map<String, ProviderAccountLook> {
    val looks = LinkedHashMap<String, ProviderAccountLook>(seeds.size)
    for ((driver, accounts) in seeds.groupBy { it.driver }) {
        val automatic = if (driver == ACP_REGISTRY_DRIVER) emptyMap() else automaticAccents(driver, accounts)
        for (account in accounts) {
            val siblings = driver != ACP_REGISTRY_DRIVER &&
                accounts.any { it.instanceId != account.instanceId && (it.enabled || !account.enabled) }
            val chosen = normalizeProviderAccent(account.wireAccent) ?: normalizeProviderAccent(account.pickedAccent)
            val marked = siblings || !isDefaultProviderInstance(driver, account.instanceId)
            looks[account.instanceId] = ProviderAccountLook(
                hasSiblings = siblings,
                accent = chosen?.takeIf { marked } ?: automatic[account.instanceId]?.takeIf { siblings },
            )
        }
    }
    return looks
}

private fun automaticAccents(driver: String, accounts: List<ProviderAccountSeed>): Map<String, String> {
    val size = PROVIDER_ACCOUNT_COLORS.size
    val taken = HashSet<Int>()
    return accounts.map { it.instanceId }.filterNot { isDefaultProviderInstance(driver, it) }.sorted().associateWith { id ->
        if (taken.size == size) taken.clear()
        var index = Math.floorMod(id.fold(-2128831035) { hash, char -> (hash xor char.code) * 16777619 }, size)
        while (!taken.add(index)) index = (index + 1) % size
        PROVIDER_ACCOUNT_COLORS[index]
    }
}

/**
 * What the accounts of one provider share: its driver, so that the model picker shows them in one tab. Registry agents are
 * separate programs and keep a tab each. The driver's own id is reserved for its first account, so it is never another account's.
 */
internal val ComposerModelOption.providerTabKey: String
    get() = when (val driver = providerDriver?.trim().orEmpty()) {
        "" -> providerInstanceKey
        ACP_REGISTRY_DRIVER -> "$ACP_REGISTRY_DRIVER:$providerInstanceKey"
        else -> driver
    }

/**
 * The account to name for [selection]. [ComposerModelOption.resolve] may answer with the same model of a sibling account
 * when the chosen one does not list it; that sibling's name and colour must not be shown as the chosen account's.
 */
internal fun ComposerModelOption.accountIn(selection: ComposerSelection): ComposerModelOption? = accountFor(selection.providerInstanceId)

/** As [accountIn], for an account id. An older computer names a provider that has one account by its name. */
internal fun ComposerModelOption.accountFor(instanceId: String?): ComposerModelOption? {
    val chosen = instanceId?.trim().orEmpty()
    return takeIf { chosen.isEmpty() || chosen == providerInstanceId || (!providerHasSiblings && provider.equals(chosen, ignoreCase = true)) }
}

/** Any model of the account in [selection], for what does not depend on the model: its name and its driver. */
internal fun List<ComposerModelOption>.accountOf(selection: ComposerSelection): ComposerModelOption? =
    firstOrNull { it.providerInstanceId != null && it.providerInstanceId == selection.providerInstanceId?.trim() }
        ?: ComposerModelOption.resolve(this, selection.modelId, selection.providerInstanceId)?.accountIn(selection)
