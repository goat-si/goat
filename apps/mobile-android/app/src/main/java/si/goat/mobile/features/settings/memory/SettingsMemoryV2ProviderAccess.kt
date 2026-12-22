package si.goat.mobile.features.settings.memory

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import org.json.JSONArray
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.settings.SettingsProviderAccount

/** One provider the person can let Dreaming use, or stop it from using. */
internal data class MemoryDreamProviderRow(
    val instanceId: String,
    val name: String,
    val allowed: Boolean,
    /** Signed in and ready, so access can be turned on. Access can always be turned off. */
    val canAuthorize: Boolean,
)

/**
 * Reads and edits `memoryDreamAuthorizedProviders` exactly as the host does
 * (`DreamModelConsentConfig::from_providers`, `model_tier.rs`):
 * - an empty list allows every connected provider;
 * - `!<id>` turns one provider off and wins over a grant;
 * - `!*`, or a list holding only plain ids, allows the listed ids and nothing else.
 *
 * The switch must match what the host will do: reading an empty list as "nobody" would show Dreaming
 * access as off while the host still sends memory.
 */
internal object MemoryDreamConsent {
    const val WIRE_KEY = "memoryDreamAuthorizedProviders"
    private const val ONLY_LISTED = "!*"

    fun parse(entries: JSONArray?): List<String> =
        if (entries == null) emptyList() else clean(List(entries.length()) { entries.optString(it) })

    fun isAllowed(entries: List<String>, instanceId: String): Boolean = when {
        "!$instanceId" in entries -> false
        allowsOnlyListed(entries) -> instanceId in entries
        else -> true
    }

    /**
     * The whole next list. Turning the last provider off keeps `!*`, because an empty list means everyone.
     * Plain ids do nothing beside an opt-out, but alone they would allow only themselves, so they go with the last one.
     */
    fun withAccess(entries: List<String>, instanceId: String, allowed: Boolean): List<String> {
        val others = clean(entries).filter { it != instanceId && it != "!$instanceId" && it != ONLY_LISTED }
        return if (allowsOnlyListed(entries)) {
            listOf(ONLY_LISTED) + others + listOfNotNull(instanceId.takeIf { allowed })
        } else {
            (others + listOfNotNull("!$instanceId".takeUnless { allowed }))
                .takeIf { next -> next.any { it.startsWith("!") } }.orEmpty()
        }
    }

    /** Ready providers first, then every id the saved list still names: a removed provider can hold a grant. */
    fun rows(entries: List<String>, ready: List<SettingsProviderAccount>): List<MemoryDreamProviderRow> {
        val names = LinkedHashMap<String, String>()
        val signedIn = ready.filter { it.signedIn }.mapTo(HashSet()) { it.id }
        val mentioned = entries.map { it.removePrefix("!") }.filter { it != "*" }
        ready.filter { it.id in signedIn || it.id in mentioned }
            .forEach { names.putIfAbsent(it.id, it.providerName.ifBlank { it.id }) }
        mentioned.forEach { names.putIfAbsent(it, it) }
        return names.map { (id, name) -> MemoryDreamProviderRow(id, name, isAllowed(entries, id), id in signedIn) }
    }

    private fun allowsOnlyListed(entries: List<String>): Boolean =
        ONLY_LISTED in entries || (entries.isNotEmpty() && entries.none { it.startsWith("!") })

    private fun clean(entries: List<String>): List<String> = entries.map(String::trim).filter(String::isNotEmpty).distinct()
}

/** RN `MemoryV2Screen.tsx:1383` "Provider access", with the switch state the host acts on. */
@Composable
internal fun MemoryDreamProviderAccessSection(
    entries: List<String>?,
    ready: List<SettingsProviderAccount>,
    enabled: Boolean,
    onChange: (List<String>) -> Unit,
) {
    val colors = GoatTheme.colors
    val rows = entries?.let { MemoryDreamConsent.rows(it, ready) }.orEmpty()
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(
            stringResource(R.string.settings_memory_dream_access_title),
            style = GoatType.Chip,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 4.dp),
        )
        Surface(
            shape = RoundedCornerShape(GoatRadius.InsetSection),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        ) {
            Column {
                if (entries == null || rows.isEmpty()) {
                    Text(
                        stringResource(
                            if (entries == null) R.string.settings_memory_dream_access_unknown
                            else R.string.settings_memory_dream_access_empty,
                        ),
                        style = GoatType.Caption,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(16.dp),
                    )
                }
                rows.forEachIndexed { index, row ->
                    if (index > 0) HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                    ConfigureToggleRow(
                        title = row.name,
                        subtitle = stringResource(R.string.settings_memory_dream_access_allow, row.name),
                        checked = row.allowed,
                        enabled = enabled && (row.allowed || row.canAuthorize),
                        onCheckedChange = { allowed ->
                            onChange(MemoryDreamConsent.withAccess(entries.orEmpty(), row.instanceId, allowed))
                        },
                    )
                }
            }
        }
        Text(
            stringResource(R.string.settings_memory_dream_access_footer),
            style = GoatType.Caption,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 4.dp),
        )
    }
}
