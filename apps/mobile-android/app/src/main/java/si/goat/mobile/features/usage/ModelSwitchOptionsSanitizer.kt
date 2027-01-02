package si.goat.mobile.features.usage

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.threads.ComposerModelTrait
import si.goat.mobile.features.threads.ComposerOptionValue
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ComposerTraitChoice
import java.util.Locale

/** Wire option descriptor parsed from a provider model's `capabilities.optionDescriptors`. */
internal data class ModelOptionDescriptorSpec(
    val id: String,
    val role: String,
    val type: String,
    val allowedValues: List<String>,
    val labelToWireValue: Map<String, String>,
    val wireValueToLabel: Map<String, String>,
    val defaultValue: String? = null,
    val label: String = "",
    /** Choices that only change the prompt (Ultrathink). No control offers them, as in RN `selectableProviderOptionChoices`. */
    val promptOnlyValues: Set<String> = emptySet(),
    /** Wire IDs explicitly marked `isDefault: true` on their choice objects. */
    val defaultChoiceIds: Set<String> = emptySet(),
) {
    val isBoolean: Boolean get() = type.equals("boolean", ignoreCase = true)

    fun labelOf(wireValue: String): String =
        wireValueToLabel[wireValue.lowercase(Locale.US)] ?: ModelSwitchOptionsSanitizer.formatDisplayLabel(wireValue)

    fun selectableValues(): List<String> = allowedValues.filterNot { it in promptOnlyValues }
}

/** Per-model option descriptor metadata for strict `change_thread.modelSelection.options` sanitization. */
internal data class ModelDescriptorsRecord(
    val hasExplicitDescriptors: Boolean,
    val descriptors: List<ModelOptionDescriptorSpec>,
    val supportsReasoningLegacy: Boolean,
) {
    fun reasoningDescriptor(): ModelOptionDescriptorSpec? =
        descriptors.firstOrNull { d ->
            // A boolean "thinking" is a switch of its own, not a list of levels.
            !d.isBoolean && (
                d.role.equals("reasoning", ignoreCase = true) ||
                    d.id.lowercase(Locale.US) in ModelSwitchOptionsSanitizer.REASONING_WIRE_OPTION_IDS_LOWER
                )
        }

    fun persistenceDescriptor(): ModelOptionDescriptorSpec? =
        descriptors.firstOrNull { it.id == "persistenceMode" }

    fun fastDescriptor(): ModelOptionDescriptorSpec? =
        descriptors.firstOrNull { d ->
            d.id.equals("fastMode", ignoreCase = true) ||
                d.id.equals("serviceTier", ignoreCase = true) ||
                d.id.equals("speed", ignoreCase = true)
        }

    fun descriptorById(id: String): ModelOptionDescriptorSpec? =
        descriptors.firstOrNull { it.id == id }

    /** Every option that neither the effort rail nor the Speed and Persistent controls set (RN `extraOptionDescriptors`). */
    fun traits(): List<ComposerModelTrait> {
        val reasoning = reasoningDescriptor()
        val fast = fastDescriptor()
        return descriptors.filter { it !== reasoning && it !== fast && it.id != "persistenceMode" }.mapNotNull { d ->
            val label = d.label.ifEmpty { ModelSwitchOptionsSanitizer.formatDisplayLabel(d.id) }
            if (d.isBoolean) return@mapNotNull ComposerModelTrait(d.id, label, default = ComposerOptionValue.Flag(d.defaultValue == "true"))
            val choices = d.selectableValues().map { ComposerTraitChoice(it, d.labelOf(it)) }
            if (choices.isEmpty()) null else ComposerModelTrait(d.id, label, choices, d.defaultValue?.let(ComposerOptionValue::Text))
        }
    }

    private fun reasoningSelectableValues(reasoning: ModelOptionDescriptorSpec): List<String> {
        val hideLegacyPersistent = persistenceDescriptor() != null &&
            reasoning.id.equals("reasoningEffort", ignoreCase = true)
        return reasoning.selectableValues().filterNot {
            hideLegacyPersistent && it.equals("persistent", ignoreCase = true)
        }
    }

    /** The effort the model uses when none is chosen. */
    fun defaultEffortLabel(): String? = reasoningDescriptor()?.let { d ->
        val values = reasoningSelectableValues(d)
        d.defaultValue?.takeIf { it in values }?.let(d::labelOf)
    }

    /** Speeds, then the ordinary mode. Plan is left out: the host refuses it, and the whole change with it. */
    fun uiModes(): List<String> {
        val out = LinkedHashSet<String>()
        val fast = fastDescriptor()
        if (fast != null) {
            if (fast.type.equals("boolean", ignoreCase = true)) {
                out.add("Standard")
                out.add("Fast")
            } else {
                fast.allowedValues.forEach { wireVal ->
                    val lbl = fast.wireValueToLabel[wireVal.lowercase(Locale.US)]
                        ?: ModelSwitchOptionsSanitizer.formatDisplayLabel(wireVal)
                    if (lbl.isNotEmpty()) out.add(lbl)
                }
            }
        }
        out.add("Code")
        if (persistenceDescriptor() != null) {
            out.add("Persistent")
        }
        return out.toList()
    }

    /** Canonical UI effort step labels matching [ModelSwitchOptionsSanitizer.buildSanitizedOptions]. */
    fun uiEffortLabels(): List<String> {
        val reasoning = reasoningDescriptor()
        if (reasoning != null) {
            return reasoningSelectableValues(reasoning).map(reasoning::labelOf).filter { it.isNotEmpty() }
        }
        if (hasExplicitDescriptors) return emptyList()
        return if (supportsReasoningLegacy) listOf("Low", "Medium", "High") else emptyList()
    }
}

/**
 * Pure model-switch instance resolution and `optionDescriptors` sanitization for `change_thread`:
 * - Preserves the thread's exact `providerInstanceId` on same-provider model switches (never `"default"`).
 * - Preserves picker-selected `providerInstanceId` on catalog misses instead of rejecting or downgrading.
 * - Maps/strips `modelSelection.options` strictly against the target model's `optionDescriptors` so
 *   switching between providers (e.g. Codex `reasoningEffort` -> Antigravity `thought_level` or
 *   non-reasoning models) never sends incompatible options that the host rejects with `options_unsupported`.
 */
internal object ModelSwitchOptionsSanitizer {

    internal val REASONING_WIRE_OPTION_IDS = setOf(
        "reasoningEffort",
        "effort",
        "reasoning",
        "thought_level",
        "thoughtLevel",
        "thinking_level",
        "thinkingLevel",
        "reasoning_effort",
        "thinking",
        OPENCODE_REASONING_ID,
    )

    internal val REASONING_WIRE_OPTION_IDS_LOWER = REASONING_WIRE_OPTION_IDS.mapTo(HashSet()) { it.lowercase(Locale.US) }

    private val IMPLICIT_BOOLEAN_OPTION_IDS = setOf("fastmode", "persistencemode", "ultracode", "thinking")
    /** OpenCode names its reasoning levels `variant` and gives them no role (crates/goat2-engine-opencode/src/v1/probe.rs). */
    private const val OPENCODE_REASONING_ID = "variant"

    private val EFFORT_WIRE_ALIASES: Map<String, String> = mapOf(
        "minimal" to "minimal",
        "min" to "minimal",
        "low" to "low",
        "medium" to "medium",
        "med" to "medium",
        "high" to "high",
        "xhigh" to "xhigh",
        "extra high" to "xhigh",
        "extra_high" to "xhigh",
        "extra-high" to "xhigh",
        "max" to "max",
        "ultrabrowse" to "ultrabrowse",
    )

    fun isDefaultPlaceholder(instanceId: String?): Boolean =
        instanceId?.trim()?.equals("default", ignoreCase = true) == true

    fun parseModelDescriptors(rawModel: JSONObject): ModelDescriptorsRecord {
        val capsObj = rawModel.optJSONObject("capabilities")
        val capsDescriptors = capsObj?.optJSONArray("optionDescriptors")
        val topDescriptors = rawModel.optJSONArray("optionDescriptors")
        val topOptions = rawModel.optJSONArray("options")
        val hasExplicit = (capsObj != null && capsObj.has("optionDescriptors") && !capsObj.isNull("optionDescriptors")) ||
            (rawModel.has("optionDescriptors") && !rawModel.isNull("optionDescriptors")) ||
            (rawModel.has("options") && !rawModel.isNull("options"))
        val rawArray = capsDescriptors ?: topDescriptors ?: topOptions
        val parsed = ArrayList<ModelOptionDescriptorSpec>()
        if (rawArray != null) {
            for (i in 0 until rawArray.length()) {
                val obj = rawArray.optJSONObject(i) ?: continue
                val id = obj.optNonNull("id").trim()
                if (id.isEmpty()) continue
                val role = obj.optNonNull("role").trim()
                val choices = obj.optJSONArray("options") ?: obj.optJSONArray("values")
                val rawType = obj.optNonNull("type").trim()
                val type = when {
                    rawType.isNotEmpty() -> rawType
                    choices == null && (obj.opt("currentValue") is Boolean || id.lowercase(Locale.US) in IMPLICIT_BOOLEAN_OPTION_IDS) -> "boolean"
                    else -> "select"
                }
                var defaultValue = obj.optNonNull("defaultValue").trim().ifEmpty { obj.optNonNull("currentValue").trim() }
                val allowedValues = ArrayList<String>()
                val defaultChoiceIds = HashSet<String>()
                val labelToWire = LinkedHashMap<String, String>()
                val wireToLabel = LinkedHashMap<String, String>()
                if (choices != null) {
                    for (j in 0 until choices.length()) {
                        val choiceObj = choices.optJSONObject(j)
                        val wireVal: String
                        val displayLabel: String
                        if (choiceObj != null) {
                            wireVal = choiceObj.optNonNull("id").trim()
                                .ifEmpty { choiceObj.optNonNull("value").trim() }
                                .ifEmpty { choiceObj.optNonNull("label").trim() }
                            displayLabel = choiceObj.optNonNull("label").trim()
                                .ifEmpty { formatDisplayLabel(wireVal) }
                        } else {
                            wireVal = if (choices.isNull(j)) "" else choices.optString(j, "").trim()
                            displayLabel = formatDisplayLabel(wireVal)
                        }
                        if (wireVal.isEmpty()) continue
                        allowedValues.add(wireVal)
                        if (choiceObj?.optBoolean("isDefault", false) == true) {
                            defaultChoiceIds.add(wireVal)
                            if (defaultValue.isEmpty()) defaultValue = wireVal
                        }
                        val wireLower = wireVal.lowercase(Locale.US)
                        val labelLower = displayLabel.lowercase(Locale.US)
                        labelToWire.putIfAbsent(wireLower, wireVal)
                        labelToWire.putIfAbsent(labelLower, wireVal)
                        wireToLabel.putIfAbsent(wireLower, displayLabel)
                    }
                }
                for ((alias, canonical) in EFFORT_WIRE_ALIASES) {
                    val matchedWire = allowedValues.firstOrNull { it.equals(canonical, ignoreCase = true) }
                    if (matchedWire != null) {
                        labelToWire.putIfAbsent(alias, matchedWire)
                    }
                }
                parsed.add(
                    ModelOptionDescriptorSpec(
                        id = id,
                        role = role,
                        type = type,
                        allowedValues = allowedValues,
                        labelToWireValue = labelToWire,
                        wireValueToLabel = wireToLabel,
                        defaultValue = defaultValue.takeIf { it.isNotEmpty() },
                        label = obj.optNonNull("label").trim(),
                        promptOnlyValues = obj.optJSONArray("promptInjectedValues")
                            ?.let { values -> (0 until values.length()).mapTo(HashSet()) { values.optString(it) } }.orEmpty(),
                        defaultChoiceIds = defaultChoiceIds,
                    ),
                )
            }
        }
        val supportsReasoningLegacy = capsObj?.optBoolean("supportsReasoning", false) == true ||
            rawModel.optBoolean("supportsReasoningEffort", false)
        return ModelDescriptorsRecord(
            hasExplicitDescriptors = hasExplicit,
            descriptors = parsed,
            supportsReasoningLegacy = supportsReasoningLegacy,
        )
    }

    /**
     * Resolves the canonical `modelSelection.instanceId` for `change_thread` without ever
     * falling back to `"default"` or wiping a same-provider / picker-selected instanceId.
     */
    fun resolveInstanceId(
        requestedInstanceId: String?,
        currentSelection: ComposerSelection,
        modelId: String,
        allowedInstancesForModel: Set<String>?,
        uniqueCatalogInstance: String?,
        catalogLoadedForEnv: Boolean,
    ): String? {
        val trimmedRequested = requestedInstanceId?.trim()?.takeIf { it.isNotEmpty() }
        val trimmedCurrent = currentSelection.providerInstanceId?.trim()?.takeIf { it.isNotEmpty() }
        val currentInst = trimmedCurrent?.takeUnless {
            isDefaultPlaceholder(it) && (allowedInstancesForModel == null || it !in allowedInstancesForModel)
        }
        val explicit = trimmedRequested?.takeUnless {
            isDefaultPlaceholder(it) &&
                (allowedInstancesForModel == null || it !in allowedInstancesForModel) &&
                !currentInst.equals("default", ignoreCase = true)
        }

        if (explicit != null) {
            return when {
                allowedInstancesForModel != null && explicit in allowedInstancesForModel -> explicit
                currentSelection.modelId == modelId && currentInst == explicit -> explicit
                allowedInstancesForModel == null -> explicit
                !catalogLoadedForEnv -> explicit
                else -> null
            }
        }

        // Explicit was absent or a leaked "default" placeholder: prefer current thread's real providerInstanceId
        // whenever it supports the target model (including multi-account same-provider switches!).
        if (currentInst != null && allowedInstancesForModel != null && currentInst in allowedInstancesForModel) {
            return currentInst
        }
        if (currentInst != null && currentSelection.modelId == modelId) {
            return currentInst
        }
        if (!uniqueCatalogInstance.isNullOrBlank()) {
            return uniqueCatalogInstance
        }
        if (currentInst != null && !catalogLoadedForEnv) {
            return currentInst
        }
        return null
    }

    /**
     * Builds the canonical `modelSelection.options` array strictly filtered/mapped against the
     * target model's `optionDescriptors` while preserving non-reasoning options such as `fastMode`
     * and `persistenceMode` (`S1-P0-8`).
     */
    fun buildSanitizedOptions(
        effort: String,
        mode: String,
        descriptorRecord: ModelDescriptorsRecord?,
        existingOptions: Map<String, ComposerOptionValue> = emptyMap(),
        explicitPersistence: Boolean? = null,
    ): JSONArray {
        val merged = LinkedHashMap<String, ComposerOptionValue>()
        val trimmedEffort = effort.trim()
        val trimmedMode = mode.trim()
        val isPersistent = explicitPersistence ?: (
            trimmedEffort.equals("Persistent", ignoreCase = true) ||
                trimmedMode.equals("Persistent", ignoreCase = true) ||
                (existingOptions["persistenceMode"] as? ComposerOptionValue.Flag)?.value == true
            )

        if (descriptorRecord != null && descriptorRecord.hasExplicitDescriptors) {
            val reasoning = descriptorRecord.reasoningDescriptor()
            val persistence = descriptorRecord.persistenceDescriptor()
            val fast = descriptorRecord.fastDescriptor()

            // 1. Preserve valid non-reasoning existing option selections (e.g. fastMode, thinking, custom options).
            for ((optId, optVal) in existingOptions) {
                if (reasoning != null && optId == reasoning.id) continue
                if (optId == "persistenceMode") continue
                val desc = descriptorRecord.descriptorById(optId) ?: continue
                sanitizeExistingOptionValue(desc, optVal)?.let { merged[desc.id] = it }
            }

            // 2. Apply reasoning effort using the target model's actual descriptor ID.
            if (reasoning != null && trimmedEffort.isNotEmpty() && !trimmedEffort.equals("Persistent", ignoreCase = true)) {
                val mapped = matchWireValue(trimmedEffort, reasoning)
                if (mapped != null) {
                    merged[reasoning.id] = ComposerOptionValue.Text(mapped)
                }
            }

            // 3. Apply explicit speed mode selection if the model advertises a fast/speed descriptor.
            if (fast != null && trimmedMode.isNotEmpty()) {
                val lowerMode = trimmedMode.lowercase(Locale.US)
                if (fast.type.equals("boolean", ignoreCase = true)) {
                    when (lowerMode) {
                        "fast", "ultrafast" -> merged[fast.id] = ComposerOptionValue.Flag(true)
                        "standard" -> merged[fast.id] = ComposerOptionValue.Flag(false)
                    }
                } else {
                    matchWireValue(trimmedMode, fast)?.let { merged[fast.id] = ComposerOptionValue.Text(it) }
                }
            }

            // 4. Apply persistenceMode (including explicit false to fence turn adoption).
            if (isPersistent || explicitPersistence != null) {
                val targetFlag = explicitPersistence ?: isPersistent
                if (persistence != null) {
                    if (persistence.type.equals("boolean", ignoreCase = true)) {
                        merged[persistence.id] = ComposerOptionValue.Flag(targetFlag)
                    } else if (targetFlag) {
                        val wireVal = persistence.allowedValues.firstOrNull {
                            it.equals("persistent", ignoreCase = true) || it.equals("on", ignoreCase = true)
                        } ?: persistence.allowedValues.firstOrNull()
                        if (wireVal != null) {
                            merged[persistence.id] = ComposerOptionValue.Text(wireVal)
                        }
                    }
                } else if (targetFlag && reasoning != null) {
                    val mappedPersistent = matchWireValue("persistent", reasoning)
                    if (mappedPersistent != null) {
                        merged[reasoning.id] = ComposerOptionValue.Text(mappedPersistent)
                    }
                }
            }
            return toWireJsonArray(merged)
        }

        // Legacy / descriptor-free fallback: preserve existing non-reasoning options + mapped effort.
        for ((optId, optVal) in existingOptions) {
            if (optId in REASONING_WIRE_OPTION_IDS || optId == "persistenceMode") continue
            merged[optId] = optVal
        }
        val legacyReasoningAllowed = descriptorRecord == null || descriptorRecord.supportsReasoningLegacy
        // Without a catalog nobody can pick another level, so the one OpenCode has now stays as it is.
        val openCodeLevel = existingOptions[OPENCODE_REASONING_ID]?.takeIf { descriptorRecord == null }
        if (openCodeLevel != null) {
            merged[OPENCODE_REASONING_ID] = openCodeLevel
        } else if (legacyReasoningAllowed && trimmedEffort.isNotEmpty()) {
            if (trimmedEffort.equals("Persistent", ignoreCase = true)) {
                merged["persistenceMode"] = ComposerOptionValue.Flag(true)
            } else {
                mapLegacyEffortToWire(trimmedEffort)?.let { wire ->
                    merged["reasoningEffort"] = ComposerOptionValue.Text(wire)
                }
            }
        }
        if (explicitPersistence != null) {
            merged["persistenceMode"] = ComposerOptionValue.Flag(explicitPersistence)
        } else if (isPersistent) {
            merged["persistenceMode"] = ComposerOptionValue.Flag(true)
        }
        return toWireJsonArray(merged)
    }

    /** Extracts every `{id, value}` option entry (strings and booleans) from `modelSelection.options`. */
    fun extractAllOptionSelections(options: JSONArray?): Map<String, ComposerOptionValue> {
        if (options == null || options.length() == 0) return emptyMap()
        val out = LinkedHashMap<String, ComposerOptionValue>(options.length())
        for (i in 0 until options.length()) {
            val item = options.optJSONObject(i) ?: continue
            val id = item.optNonNull("id").trim()
            if (id.isEmpty() || item.isNull("value")) continue
            ComposerOptionValue.fromJsonValue(item.opt("value"))?.let { out[id] = it }
        }
        return out
    }

    private fun sanitizeExistingOptionValue(
        desc: ModelOptionDescriptorSpec,
        value: ComposerOptionValue,
    ): ComposerOptionValue? = when {
        desc.type.equals("boolean", ignoreCase = true) -> when (value) {
            is ComposerOptionValue.Flag -> value
            is ComposerOptionValue.Text -> when (value.value.lowercase(Locale.US)) {
                "true" -> ComposerOptionValue.Flag(true)
                "false" -> ComposerOptionValue.Flag(false)
                else -> null
            }
        }
        else -> when (value) {
            is ComposerOptionValue.Text -> matchWireValue(value.value, desc)?.let(ComposerOptionValue::Text)
            is ComposerOptionValue.Flag -> null
        }
    }

    private fun toWireJsonArray(entries: Map<String, ComposerOptionValue>): JSONArray = JSONArray().apply {
        for ((id, value) in entries) {
            put(JSONObject().put("id", id).put("value", value.toWireValue()))
        }
    }

    /** Extracts a normalized reasoning display label from incoming wire `modelSelection.options`. */
    fun extractReasoningEffortLabel(
        options: JSONArray?,
        descriptorRecord: ModelDescriptorsRecord? = null,
    ): String {
        if (options == null || options.length() == 0) return ""
        val reasoningDesc = descriptorRecord?.reasoningDescriptor()
        for (i in 0 until options.length()) {
            val item = options.optJSONObject(i) ?: continue
            val id = item.optNonNull("id").trim()
            val matches = (reasoningDesc != null && id == reasoningDesc.id) || id in REASONING_WIRE_OPTION_IDS
            if (!matches || item.opt("value") is Boolean) continue
            val wireVal = item.optNonNull("value").trim()
            if (wireVal.isEmpty()) continue
            val mapped = reasoningDesc?.wireValueToLabel?.get(wireVal.lowercase(Locale.US))
            return mapped ?: formatDisplayLabel(wireVal)
        }
        return ""
    }

    private fun matchWireValue(rawEffort: String, descriptor: ModelOptionDescriptorSpec): String? {
        val key = rawEffort.trim().lowercase(Locale.US)
        if (key.isEmpty()) return null
        descriptor.labelToWireValue[key]?.let { return it }
        val canonical = EFFORT_WIRE_ALIASES[key]
        if (canonical != null) {
            descriptor.labelToWireValue[canonical]?.let { return it }
            descriptor.allowedValues.firstOrNull { it.equals(canonical, ignoreCase = true) }?.let { return it }
        }
        return if (descriptor.allowedValues.isEmpty()) {
            canonical ?: key
        } else {
            null
        }
    }

    private fun mapLegacyEffortToWire(rawEffort: String): String? =
        EFFORT_WIRE_ALIASES[rawEffort.trim().lowercase(Locale.US)]

    internal fun formatDisplayLabel(wireVal: String): String {
        val trimmed = wireVal.trim().removePrefix("goat:")
        if (trimmed.isEmpty()) return ""
        return trimmed.replaceFirstChar { it.uppercaseChar() }
    }

    private fun JSONObject.optNonNull(key: String): String =
        if (isNull(key)) "" else optString(key, "")
}
