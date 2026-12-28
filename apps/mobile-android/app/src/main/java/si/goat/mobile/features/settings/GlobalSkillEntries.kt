package si.goat.mobile.features.settings

import org.json.JSONObject

data class GlobalSkillEntry(
    val name: String,
    val description: String? = null,
    val path: String? = null,
    val builtIn: Boolean = false,
    /** False when the skill is turned off on the computer. Such a skill is in no menu. */
    val enabled: Boolean = true,
    /** False for a skill that only the model may load. */
    val userInvocable: Boolean = true,
    val displayName: String? = null,
    /** What stands after `$`, when it is not the name. */
    val slug: String? = null,
    val scope: String? = null,
    val source: String? = null,
    val harnessId: String? = null,
    val alsoIn: List<String> = emptyList(),
    val alsoInHarnesses: List<String> = emptyList(),
    val pluginName: String? = null,
    val aliases: List<String> = emptyList(),
)

data class GlobalSkillsInventoryResult(val skills: List<GlobalSkillEntry>)

/** The texts of a list. Anything else in it is left out. */
internal fun JSONObject.optTextList(key: String): List<String> = optJSONArray(key)?.let { list ->
    (0 until list.length()).mapNotNull { (list.opt(it) as? String)?.trim()?.ifEmpty { null } }
}.orEmpty()

internal fun LiveSettingsSuiteParsers.parseGlobalSkills(raw: String): GlobalSkillsInventoryResult {
    val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
    val payload = root.optJSONObject("globalSkills") ?: root
    return GlobalSkillsInventoryResult(payload.optJSONArray("skills").mapObjects { parseGlobalSkill(it) })
}

internal fun LiveSettingsSuiteParsers.parseGlobalSkill(skill: JSONObject): GlobalSkillEntry? {
    val name = skill.optNullableString("name")?.trim()?.ifEmpty { null } ?: return null
    val scope = skill.optNullableString("scope")?.trim()
    return GlobalSkillEntry(
        name = name,
        description = skill.optNullableString("description"),
        path = skill.optNullableString("path"),
        builtIn = scope.equals("builtin", ignoreCase = true) || skill.optBoolean("builtIn", false),
        enabled = skill.optBoolean("enabled", true),
        userInvocable = skill.optBoolean("userInvocable", true),
        displayName = skill.optNullableString("displayName"),
        slug = skill.optNullableString("slug"),
        scope = scope,
        source = skill.optNullableString("source"),
        harnessId = skill.optNullableString("harnessId"),
        alsoIn = skill.optTextList("alsoIn"),
        alsoInHarnesses = skill.optTextList("alsoInHarnesses"),
        pluginName = skill.optNullableString("pluginName"),
        aliases = skill.optTextList("aliases"),
    )
}
