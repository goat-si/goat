package si.goat.mobile.features.settings.pages

import java.util.Locale
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.SettingsEnvironmentKind

/**
 * Environment voice-model management models and formatting.
 * RN truth:
 * - apps/mobile/src/features/settings/SettingsMicrophoneRouteScreen.tsx:109-133
 * - apps/mobile/src/features/settings/VoiceEnvironmentSettings.tsx:122-368
 */
data class SettingsVoiceBenchmark(
    val cpuSeconds: Double? = null,
    val gpuSeconds: Double? = null,
)

data class SettingsVoiceModel(
    val id: String,
    val name: String,
    val description: String,
    val sizeBytes: Long,
    val installed: Boolean = false,
    val selected: Boolean = false,
    val linkedFrom: String? = null,
    val benchmark: SettingsVoiceBenchmark? = null,
)

data class SettingsVoiceEnvironmentState(
    val environmentId: String,
    val canManage: Boolean = true,
    val canReadFiles: Boolean = false,
    val supportsModelLinking: Boolean = false,
    val proxiedByHub: Boolean = false,
    val acceleration: String? = null,
    val models: List<SettingsVoiceModel> = emptyList(),
    val error: String? = null,
)

object SettingsMicrophoneModel {
    const val SECTION_VOICE_INPUT = "Voice input"
    const val UNAVAILABLE_LABEL = "Not available on this device"
    const val UNAVAILABLE_FOOTER =
        "GOAT's voice recording is not available on this device. You can still manage voice models on a connected environment."
    const val SECTION_ENV_MODELS = "Environment voice models"
    const val MANAGED_ON_COMPUTER = "Voice models are managed on the computer. Open GOAT there to download, choose or remove one."
    const val SECTION_USE_EXISTING = "Use an existing model"
    const val SECTION_VOICE_MODELS = "Voice models"
    const val LINK_PLACEHOLDER = "Model file or folder on the environment"
    const val USE_EXISTING_BUTTON = "Use existing models"
    const val PERMISSION_REQUIRED = "Voice management permission is required to install a model."
    const val UPDATING_LABEL = "Updating voice model…"
    const val LOAD_ERROR = "Could not load voice models."
    const val UPDATE_ERROR = "Could not update voice models."
    const val NOT_CONNECTED_ERROR = "The environment is not connected."

    const val ENV_PREFIX = "voice.env."
    const val MODEL_PREFIX = "voice.model."
    const val REMOVE_PREFIX = "voice.remove."
    const val LINK_PREFIX = "voice.link."

    fun envControlId(environmentId: String): String = ENV_PREFIX + environmentId
    fun modelControlId(environmentId: String, modelId: String): String = "$MODEL_PREFIX$environmentId::$modelId"
    fun removeControlId(environmentId: String, modelId: String): String = "$REMOVE_PREFIX$environmentId::$modelId"
    fun linkControlId(environmentId: String): String = LINK_PREFIX + environmentId

    fun parseScopedModelId(id: String, prefix: String): Pair<String, String>? {
        if (!id.startsWith(prefix)) return null
        val rest = id.removePrefix(prefix)
        val sep = rest.indexOf("::")
        if (sep <= 0 || sep + 2 >= rest.length) return null
        return rest.substring(0, sep) to rest.substring(sep + 2)
    }

    /** RN VoiceEnvironmentSettings.tsx:167. */
    fun manageLabel(environmentLabel: String): String = "Manage models on $environmentLabel"

    /** RN VoiceEnvironmentSettings.tsx:160-163. */
    fun canManageEnvironment(
        env: SettingsEnvironment,
        voiceState: SettingsVoiceEnvironmentState?,
    ): Boolean = env.connected && (voiceState?.canManage ?: true) && !(voiceState?.proxiedByHub ?: false) &&
        !isManagedOnComputer(env, voiceState)

    /** A GOAT 2 computer offers its voice models to no phone (crates/goat2-host-ws/src/ws/phone.rs mounts no speech model route). */
    fun isManagedOnComputer(env: SettingsEnvironment, voiceState: SettingsVoiceEnvironmentState?): Boolean =
        env.kind == SettingsEnvironmentKind.GOAT2 && voiceState == null

    /** RN VoiceEnvironmentSettings.tsx:330. */
    fun formatSizeGb(sizeBytes: Long): String =
        String.format(Locale.US, "%.1f GB", sizeBytes / 1_000_000_000.0)

    /** RN VoiceEnvironmentSettings.tsx:331. */
    fun modelStatus(model: SettingsVoiceModel): String? = when {
        model.selected -> "Selected"
        model.installed -> "Installed"
        else -> null
    }

    /** RN VoiceEnvironmentSettings.tsx:330-353. */
    fun modelSubtitle(model: SettingsVoiceModel, acceleration: String?): String {
        val lines = buildList {
            val base = "${model.description} · ${formatSizeGb(model.sizeBytes)}"
            val status = modelStatus(model)
            add(if (status != null) "$base · $status" else base)
            model.linkedFrom?.takeIf { it.isNotBlank() }?.let { add("Using $it") }
            model.benchmark?.let { bench ->
                val showGpu = acceleration?.startsWith("gpu:", ignoreCase = true) == true
                val parts = buildList {
                    add("CPU " + (bench.cpuSeconds?.let { "$it s" } ?: "not benchmarked"))
                    if (showGpu) {
                        add("GPU " + (bench.gpuSeconds?.let { "$it s" } ?: "not benchmarked"))
                    }
                }
                add("Reference time for 30 s: " + parts.joinToString(" · "))
            }
        }
        return lines.joinToString("\n")
    }

    /** RN VoiceEnvironmentSettings.tsx:209-216. */
    fun sortModels(models: List<SettingsVoiceModel>): List<SettingsVoiceModel> =
        models.sortedWith(
            compareByDescending<SettingsVoiceModel> { it.selected }
                .thenByDescending { it.installed },
        )

    fun previewVoiceStates(): Map<String, SettingsVoiceEnvironmentState> = mapOf(
        "env-studio" to SettingsVoiceEnvironmentState(
            environmentId = "env-studio",
            canManage = true,
            canReadFiles = true,
            supportsModelLinking = true,
            acceleration = "gpu:metal",
            models = listOf(
                SettingsVoiceModel(
                    id = "whisper-small",
                    name = "Whisper Small",
                    description = "Fast multilingual transcription",
                    sizeBytes = 500_000_000L,
                    installed = true,
                    selected = true,
                    benchmark = SettingsVoiceBenchmark(cpuSeconds = 2.4, gpuSeconds = 0.6),
                ),
                SettingsVoiceModel(
                    id = "whisper-large-v3",
                    name = "Whisper Large v3",
                    description = "Highest accuracy multilingual transcription",
                    sizeBytes = 3_100_000_000L,
                    installed = false,
                    selected = false,
                ),
            ),
        ),
    )
}
