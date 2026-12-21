package si.goat.mobile.features.usage

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.threads.ComposerSelection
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
)

/** Per-model option descriptor metadata for strict `change_thread.modelSelection.options` sanitization. */
internal data class ModelDescriptorsRecord(
    val hasExplicitDescriptors: Boolean,
    val descriptors: List<ModelOptionDescriptorSpec>,
    val supportsReasoningLegacy: Boolean,
) {
    fun reasoningDescriptor(): ModelOptionDescriptorSpec? =
        descriptors.firstOrNull { d ->
            d.role.equals("reasoning", ignoreCase = true) ||
                d.id == "reasoningEffort" ||
                d.id == "thought_level" ||
                d.id == "effort"
        }

    fun persistenceDescriptor(): ModelOptionDescriptorSpec? =
        descriptors.firstOrNull { it.id == "persistenceMode" }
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

    private val REASONING_WIRE_OPTION_IDS = setOf("reasoningEffort", "thought_level", "effort")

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
    )

    private val WIRE_TO_DISPLAY_FALLBACK: Map<String, String> = mapOf(
        "minimal" to "Minimal",
        "low" to "Low",
        "medium" to "Medium",
        "high" to "High",
        "xhigh" to "Extra High",
        "max" to "Max",
    )

    fun isDefaultPlaceholder(instanceId: String?): Boolean =
        instanceId?.trim()?.equals("default", ignoreCase = true) == true

    fun parseModelDescriptors(rawModel: JSONObject): ModelDescriptorsRecord {
        val capsObj = rawModel.optJSONObject("capabilities")
        val capsDescriptors = capsObj?.optJSONArray("optionDescriptors")
        val topOptions = rawModel.optJSONArray("options")
        val hasExplicit = (capsObj != null && capsObj.has("optionDescriptors") && !capsObj.isNull("optionDescriptors")) ||
            (rawModel.has("options") && !rawModel.isNull("options"))
        val rawArray = capsDescriptors ?: topOptions
        val parsed = ArrayList<ModelOptionDescriptorSpec>()
        if (rawArray != null) {
            for (i in 0 until rawArray.length()) {
                val obj = rawArray.optJSONObject(i) ?: continue
                val id = obj.optNonNull("id").trim()
                if (id.isEmpty()) continue
                val role = obj.optNonNull("role").trim()
                val type = obj.optNonNull("type").trim().ifEmpty { "select" }
                val defaultValue = obj.optNonNull("defaultValue").trim()
                    .ifEmpty { obj.optNonNull("currentValue").trim() }
                    .takeIf { it.isNotEmpty() }
                val allowedValues = ArrayList<String>()
                val labelToWire = LinkedHashMap<String, String>()
                val wireToLabel = LinkedHashMap<String, String>()
                val choices = obj.optJSONArray("options") ?: obj.optJSONArray("values")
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
                        defaultValue = defaultValue,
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
                explicit == currentInst && modelId != currentSelection.modelId -> {
                    when {
                        allowedInstancesForModel == null -> explicit
                        currentInst in allowedInstancesForModel -> currentInst
                        else -> uniqueCatalogInstance ?: allowedInstancesForModel.firstOrNull()
                    }
                }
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
        if (currentInst != null && (allowedInstancesForModel == null || !catalogLoadedForEnv)) {
            return currentInst
        }
        return null
    }

    /**
     * Builds the canonical `modelSelection.options` array strictly filtered/mapped against the
     * target model's `optionDescriptors`.
     */
    fun buildSanitizedOptions(
        effort: String,
        mode: String,
        descriptorRecord: ModelDescriptorsRecord?,
    ): JSONArray {
        val options = JSONArray()
        val trimmedEffort = effort.trim()
        val trimmedMode = mode.trim()
        val isPersistent = trimmedEffort.equals("Persistent", ignoreCase = true) ||
            trimmedMode.equals("Persistent", ignoreCase = true)

        if (descriptorRecord != null && descriptorRecord.hasExplicitDescriptors) {
            val reasoning = descriptorRecord.reasoningDescriptor()
            if (reasoning != null && trimmedEffort.isNotEmpty() && !trimmedEffort.equals("Persistent", ignoreCase = true)) {
                val mapped = matchWireValue(trimmedEffort, reasoning)
                if (mapped != null) {
                    options.put(JSONObject().put("id", reasoning.id).put("value", mapped))
                }
            }
            if (isPersistent) {
                val persistence = descriptorRecord.persistenceDescriptor()
                if (persistence != null) {
                    if (persistence.type.equals("boolean", ignoreCase = true)) {
                        options.put(JSONObject().put("id", persistence.id).put("value", true))
                    } else {
                        val wireVal = persistence.allowedValues.firstOrNull {
                            it.equals("persistent", ignoreCase = true) || it.equals("on", ignoreCase = true)
                        } ?: persistence.allowedValues.firstOrNull()
                        if (wireVal != null) {
                            options.put(JSONObject().put("id", persistence.id).put("value", wireVal))
                        }
                    }
                } else if (reasoning != null) {
                    val mappedPersistent = matchWireValue("persistent", reasoning)
                    if (mappedPersistent != null) {
                        options.put(JSONObject().put("id", reasoning.id).put("value", mappedPersistent))
                    }
                }
            }
            return options
        }

        if (descriptorRecord != null) {
            if (descriptorRecord.supportsReasoningLegacy && trimmedEffort.isNotEmpty()) {
                mapLegacyEffortToWire(trimmedEffort)?.let { wire ->
                    options.put(JSONObject().put("id", "reasoningEffort").put("value", wire))
                }
            }
            return options
        }

        // No descriptor metadata loaded at all (e.g. minimal/legacy providers frame): preserve standard reasoningEffort.
        if (trimmedEffort.isNotEmpty()) {
            mapLegacyEffortToWire(trimmedEffort)?.let { wire ->
                options.put(JSONObject().put("id", "reasoningEffort").put("value", wire))
            }
        }
        return options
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
            if (!matches) continue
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

    private fun formatDisplayLabel(wireVal: String): String {
        val trimmed = wireVal.trim()
        if (trimmed.isEmpty()) return ""
        return WIRE_TO_DISPLAY_FALLBACK[trimmed.lowercase(Locale.US)]
            ?: trimmed.replaceFirstChar { it.uppercaseChar() }
    }

    private fun JSONObject.optNonNull(key: String): String =
        if (isNull(key)) "" else optString(key, "")
}
