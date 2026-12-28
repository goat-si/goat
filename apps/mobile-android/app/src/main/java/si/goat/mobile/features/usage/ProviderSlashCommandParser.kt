package si.goat.mobile.features.usage

import java.util.Locale
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.settings.optTextList
import si.goat.mobile.features.threads.agents.ProviderSlashCommand

/**
 * Provider-advertised skill parsed from `HostFrame::Providers` (`ServerProviderSkill`,
 * `crates/goat2-contracts/src/provider.rs:585-605`).
 */
data class ParsedProviderSkill(
    val name: String,
    val displayName: String? = null,
    val description: String = "",
    val path: String = "",
    val scope: String? = null,
    val enabled: Boolean = true,
    val userInvocable: Boolean = true,
    /** The driver of the provider that lists the skill. */
    val providerDriver: String = "",
    val source: String? = null,
    val harnessId: String? = null,
    val alsoIn: List<String> = emptyList(),
    val alsoInHarnesses: List<String> = emptyList(),
    val pluginName: String? = null,
    val aliases: List<String> = emptyList(),
) {
    /** Two providers can each have a skill of one name. */
    internal val key: Pair<String, String> get() = providerDriver.lowercase(Locale.ROOT) to name.lowercase(Locale.ROOT)
}

data class ParsedProviderWorkspaceSnapshot(
    val cwd: String,
    val slashCommands: List<ProviderSlashCommand>,
    val slashCommandsPending: Boolean,
    val skills: List<ParsedProviderSkill>,
)

data class ParsedProviderCatalogEntry(
    val instanceId: String,
    val driver: String,
    val modelSlugs: Set<String>,
    val providerOffersPlan: Boolean,
    val slashCommands: List<ProviderSlashCommand>,
    val skills: List<ParsedProviderSkill>,
    val workspaceSnapshots: List<ParsedProviderWorkspaceSnapshot>,
)

data class ResolvedProviderSlashCatalog(
    val hasCatalogEntry: Boolean = false,
    val driver: String? = null,
    val providerOffersPlan: Boolean = false,
    val slashCommands: List<ProviderSlashCommand> = emptyList(),
    val slashCommandsPending: Boolean = false,
    val skills: List<ParsedProviderSkill> = emptyList(),
)

/**
 * Parses and caches `HostFrame::Providers` slash commands, provider skills, and `planMode` /
 * `showInteractionModeToggle` flags (`probe.rs:444-479`, `provider.rs:607-650`).
 */
object ProviderSlashCommandParser {
    private val lock = Any()
    private val entriesByEnv = HashMap<String, List<ParsedProviderCatalogEntry>>()
    private val _version = MutableStateFlow(0L)
    val version: StateFlow<Long> = _version.asStateFlow()

    fun parseAndStore(
        targetEnv: String,
        wireTargetEnv: String,
        providersArr: JSONArray,
    ): List<ParsedProviderCatalogEntry> {
        val parsed = parseProvidersArray(providersArr)
        synchronized(lock) {
            entriesByEnv[targetEnv.trim()] = parsed
            val cleanWire = wireTargetEnv.trim()
            if (cleanWire.isNotEmpty() && cleanWire != targetEnv.trim()) {
                entriesByEnv[cleanWire] = parsed
            }
        }
        _version.update { it + 1L }
        return parsed
    }

    fun clearEnvironment(environmentId: String) {
        val removed = synchronized(lock) { entriesByEnv.remove(environmentId.trim()) != null }
        if (removed) _version.update { it + 1L }
    }

    fun clearForTests() {
        synchronized(lock) { entriesByEnv.clear() }
        _version.update { it + 1L }
    }

    fun parseProvidersArray(providersArr: JSONArray): List<ParsedProviderCatalogEntry> = buildList {
        for (i in 0 until providersArr.length()) {
            val provider = providersArr.optJSONObject(i) ?: continue
            if (provider.has("enabled") && !provider.optBoolean("enabled", true)) continue
            val instanceId = provider.optCleanString("instanceId")
            val driver = provider.optCleanString("driver").ifEmpty { instanceId }
            if (instanceId.isEmpty() && driver.isEmpty()) continue

            val probe = provider.optJSONObject("probe")
            val modelSlugs = LinkedHashSet<String>()
            val rawModels = probe?.optJSONArray("models") ?: provider.optJSONArray("models")
            if (rawModels != null) {
                for (m in 0 until rawModels.length()) {
                    val model = rawModels.optJSONObject(m) ?: continue
                    val slug = model.optCleanString("slug").ifEmpty { model.optCleanString("id") }
                    if (slug.isNotEmpty()) modelSlugs.add(slug)
                }
            }

            val planModeSupported = provider.optJSONObject("planMode")?.optBoolean("supported", false) == true
            val showInteractionToggle = provider.optBoolean("showInteractionModeToggle", false)
            val providerOffersPlan = planModeSupported || showInteractionToggle

            val baseCommands = mergeSlashCommands(
                parseSlashCommands(provider.optJSONArray("slashCommands")),
                parseSlashCommands(probe?.optJSONArray("slashCommands")),
            )
            val baseSkills = mergeSkills(
                parseSkills(provider.optJSONArray("skills"), driver),
                parseSkills(probe?.optJSONArray("skills"), driver),
            )
            val snapshots = parseWorkspaceSnapshots(provider.optJSONArray("workspaceSnapshots"), driver)

            add(
                ParsedProviderCatalogEntry(
                    instanceId = instanceId.ifEmpty { driver },
                    driver = driver.lowercase(Locale.ROOT),
                    modelSlugs = modelSlugs,
                    providerOffersPlan = providerOffersPlan,
                    slashCommands = baseCommands,
                    skills = baseSkills,
                    workspaceSnapshots = snapshots,
                ),
            )
        }
    }

    /**
     * Resolves provider slash commands, provider skills, and `providerOffersPlan` for the active
     * thread's `(environmentId, providerInstanceId, modelId, cwd)`.
     */
    fun resolveFor(
        environmentId: String,
        providerInstanceId: String? = null,
        modelId: String? = null,
        cwd: String? = null,
    ): ResolvedProviderSlashCatalog {
        val entries = synchronized(lock) { entriesByEnv[environmentId.trim()].orEmpty() }
        if (entries.isEmpty()) return ResolvedProviderSlashCatalog()

        val cleanInstance = providerInstanceId?.trim().orEmpty()
        val cleanModel = modelId?.trim().orEmpty()
        val selected = entries.firstOrNull { cleanInstance.isNotEmpty() && it.instanceId.equals(cleanInstance, ignoreCase = true) }
            ?: entries.firstOrNull { cleanModel.isNotEmpty() && cleanModel in it.modelSlugs }
            ?: entries.firstOrNull { cleanInstance.isNotEmpty() && it.driver.equals(cleanInstance, ignoreCase = true) }
            ?: entries.firstOrNull()
            ?: return ResolvedProviderSlashCatalog()

        val normalizedCwd = normalizePath(cwd)
        val matchingSnapshot = if (normalizedCwd.isNotEmpty()) {
            selected.workspaceSnapshots.firstOrNull { normalizePath(it.cwd) == normalizedCwd }
                ?: selected.workspaceSnapshots
                    .filter { snap ->
                        val snapPath = normalizePath(snap.cwd)
                        snapPath.isNotEmpty() && normalizedCwd.startsWith("$snapPath/")
                    }
                    .maxByOrNull { it.cwd.length }
        } else {
            null
        }

        val resolvedCommands = if (matchingSnapshot != null && matchingSnapshot.slashCommands.isNotEmpty()) {
            mergeSlashCommands(matchingSnapshot.slashCommands, selected.slashCommands)
        } else {
            selected.slashCommands
        }
        val resolvedSkills = mergeSkills(
            matchingSnapshot?.skills.orEmpty(),
            selected.skills,
            collectAllEnvSkillsLocked(entries),
        ).filter { it.enabled && it.userInvocable }

        val skillNames = resolvedSkills.mapTo(HashSet()) { it.name.lowercase(Locale.ROOT) }
        val filteredCommands = resolvedCommands.filterNot { it.name.lowercase(Locale.ROOT) in skillNames }

        return ResolvedProviderSlashCatalog(
            hasCatalogEntry = true,
            driver = selected.driver.ifEmpty { null },
            providerOffersPlan = selected.providerOffersPlan,
            slashCommands = filteredCommands,
            slashCommandsPending = matchingSnapshot?.slashCommandsPending == true,
            skills = resolvedSkills,
        )
    }

    /** Returns all enabled, user-invocable provider skills across providers in [environmentId]. */
    fun allSkillsForEnvironment(environmentId: String, cwd: String? = null): List<ParsedProviderSkill> {
        val entries = synchronized(lock) { entriesByEnv[environmentId.trim()].orEmpty() }
        if (entries.isEmpty()) return emptyList()
        val normalizedCwd = normalizePath(cwd)
        val out = LinkedHashMap<Pair<String, String>, ParsedProviderSkill>()
        for (entry in entries) {
            if (normalizedCwd.isNotEmpty()) {
                entry.workspaceSnapshots
                    .filter { normalizePath(it.cwd) == normalizedCwd }
                    .flatMap { it.skills }
                    .forEach { putSkillIfInvocable(out, it) }
            }
            entry.skills.forEach { putSkillIfInvocable(out, it) }
        }
        return out.values.toList()
    }

    private fun collectAllEnvSkillsLocked(entries: List<ParsedProviderCatalogEntry>): List<ParsedProviderSkill> =
        entries.flatMap { it.skills }

    private fun putSkillIfInvocable(out: LinkedHashMap<Pair<String, String>, ParsedProviderSkill>, skill: ParsedProviderSkill) {
        if (!skill.enabled || !skill.userInvocable) return
        out.putIfAbsent(skill.key, skill)
    }

    private fun parseWorkspaceSnapshots(arr: JSONArray?, driver: String): List<ParsedProviderWorkspaceSnapshot> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val cwd = obj.optCleanString("cwd")
                if (cwd.isEmpty()) continue
                add(
                    ParsedProviderWorkspaceSnapshot(
                        cwd = cwd,
                        slashCommands = parseSlashCommands(obj.optJSONArray("slashCommands")),
                        slashCommandsPending = obj.optBoolean("slashCommandsPending", false),
                        skills = parseSkills(obj.optJSONArray("skills"), driver),
                    ),
                )
            }
        }
    }

    private fun parseSlashCommands(arr: JSONArray?): List<ProviderSlashCommand> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val rawName = obj.optCleanString("name").removePrefix("/").trim()
                if (rawName.isEmpty()) continue
                val desc = obj.optCleanString("description")
                    .ifEmpty { obj.optJSONObject("input")?.optCleanString("hint").orEmpty() }
                add(ProviderSlashCommand(name = rawName, description = desc))
            }
        }
    }

    private fun parseSkills(arr: JSONArray?, driver: String): List<ParsedProviderSkill> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val name = obj.optCleanString("name")
                if (name.isEmpty()) continue
                val enabled = !obj.has("enabled") || obj.optBoolean("enabled", true)
                val userInvocable = !obj.has("userInvocable") || obj.optBoolean("userInvocable", true)
                val desc = obj.optCleanString("shortDescription")
                    .ifEmpty { obj.optCleanString("description") }
                add(
                    ParsedProviderSkill(
                        name = name,
                        displayName = obj.optCleanString("displayName").ifEmpty { null },
                        description = desc,
                        path = obj.optCleanString("path"),
                        scope = obj.optCleanString("scope").ifEmpty { null },
                        enabled = enabled,
                        userInvocable = userInvocable,
                        providerDriver = driver,
                        source = obj.optCleanString("source").ifEmpty { null },
                        harnessId = obj.optCleanString("harnessId").ifEmpty { null },
                        alsoIn = obj.optTextList("alsoIn"),
                        alsoInHarnesses = obj.optTextList("alsoInHarnesses"),
                        pluginName = obj.optCleanString("pluginName").ifEmpty { null },
                        aliases = obj.optTextList("aliases"),
                    ),
                )
            }
        }
    }

    private fun mergeSlashCommands(vararg lists: List<ProviderSlashCommand>): List<ProviderSlashCommand> {
        val out = LinkedHashMap<String, ProviderSlashCommand>()
        for (list in lists) {
            for (cmd in list) {
                val key = cmd.name.lowercase(Locale.ROOT)
                val existing = out[key]
                if (existing == null || (existing.description.isBlank() && cmd.description.isNotBlank())) {
                    out[key] = cmd
                }
            }
        }
        return out.values.toList()
    }

    private fun mergeSkills(vararg lists: List<ParsedProviderSkill>): List<ParsedProviderSkill> {
        val out = LinkedHashMap<Pair<String, String>, ParsedProviderSkill>()
        for (list in lists) {
            for (skill in list) {
                val key = skill.key
                val existing = out[key]
                if (existing == null || (existing.description.isBlank() && skill.description.isNotBlank())) {
                    out[key] = skill
                }
            }
        }
        return out.values.toList()
    }

    private fun normalizePath(raw: String?): String =
        raw?.trim()?.trimEnd('/', '\\').orEmpty()

    private fun JSONObject.optCleanString(key: String): String =
        if (isNull(key)) "" else optString(key, "").trim()
}
