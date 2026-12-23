package si.goat.mobile.features.bots.editor

import org.json.JSONObject
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.string
import si.goat.mobile.features.bots.validateBotAvatarPath
import si.goat.mobile.features.threads.ComposerRuntimeMode

/** The editable fields of one member bot (MobileBotProfileSheet.tsx). */
internal data class MemberBotForm(
    val name: String,
    val purpose: String,
    val instructions: String,
    val avatar: String,
    val color: String?,
    val imageUrl: String?,
    val imageCrop: String,
    val runtimeMode: String,
    val finalConfirm: Boolean,
    val workMachineId: String?,
    val tools: BotTools = BotTools(),
) {
    val instructionsTooLong: Boolean get() = instructions.toByteArray(Charsets.UTF_8).size > MAX_INSTRUCTIONS_BYTES

    /** The update_bot fields that differ from [initial]. A live refresh never turns an untouched field into a write. */
    fun changesFrom(initial: MemberBotForm): JSONObject = JSONObject().apply {
        if (name.trim() != initial.name) put("name", name.trim())
        if (purpose != initial.purpose) put("purpose", purpose)
        if (instructions != initial.instructions) put("instructions", instructions)
        if (runtimeMode != initial.runtimeMode) put("runtimeMode", runtimeMode)
        if (finalConfirm != initial.finalConfirm) put("finalConfirm", finalConfirm)
        if (workMachineId != initial.workMachineId) put("defaultWorkMachineId", workMachineId ?: JSONObject.NULL)
        if (!tools.isSameAs(initial.tools)) put("tools", tools.toJson())
        if (face() != initial.face()) put("face", JSONObject(face()))
    }

    /** The host replaces the whole face, so every part is sent. */
    private fun face(): Map<String, Any> = buildMap {
        put("shape", avatar.trim().ifEmpty { "round" })
        put("color", color ?: NEUTRAL_COLOR)
        put("goat", avatar == "goat")
        imageUrl?.let {
            put("imageUrl", it)
            put("imageCrop", imageCrop)
        }
    }

    companion object {
        const val MAX_NAME_LENGTH = 64
        const val MAX_PURPOSE_LENGTH = 4000

        /** The host's bot store refuses more (crates/goat2-contracts/src/bot.rs BotProfile.instructions). */
        const val MAX_INSTRUCTIONS_BYTES = 16_384

        /** botMethods.ts DEFAULT_FACE_COLOR, as a new bot without a color gets. */
        private const val NEUTRAL_COLOR = "#64748B"

        fun of(snapshot: GoatBotFullSnapshot): MemberBotForm {
            val settings = snapshot.hostLink?.settings
            return MemberBotForm(
                name = snapshot.botName,
                purpose = snapshot.botPurpose.orEmpty(),
                instructions = settings?.instructions.orEmpty(),
                avatar = snapshot.avatar,
                color = snapshot.avatarColor,
                imageUrl = snapshot.avatarImageUrl?.let(::validateBotAvatarPath),
                imageCrop = snapshot.avatarCrop ?: "circle",
                runtimeMode = settings?.runtimeMode ?: ComposerRuntimeMode.FULL_ACCESS.wireValue,
                finalConfirm = settings?.finalConfirm == true,
                workMachineId = settings?.defaultWorkMachineId,
                tools = BotTools.of(settings?.toolsJson?.let(::JSONObject)),
            )
        }

        /** An older host ignores the work machine without an error, so the answer must repeat it. */
        fun savedWorkMachine(rawAnswer: String): String? = runCatching { JSONObject(rawAnswer).optJSONObject("bot") }.getOrNull()?.string("defaultWorkMachineId")
    }
}
