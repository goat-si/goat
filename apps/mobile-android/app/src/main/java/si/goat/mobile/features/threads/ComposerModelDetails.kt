package si.goat.mobile.features.threads

data class ComposerTraitChoice(val value: String, val label: String)

/** An option of a model besides effort, speed and Persistent, such as Thinking. Without [choices] it is a switch. */
data class ComposerModelTrait(
    val id: String,
    val label: String,
    val choices: List<ComposerTraitChoice> = emptyList(),
    val default: ComposerOptionValue? = null,
) {
    val isSwitch: Boolean get() = choices.isEmpty()

    /** What applies now: the choice in [selections] when this model has it, else the default. */
    fun valueIn(selections: Map<String, ComposerOptionValue>): ComposerOptionValue? {
        val chosen = selections[id]
        return if (chosen != null && accepts(chosen)) chosen else default ?: ComposerOptionValue.Flag(false).takeIf { isSwitch }
    }

    private fun accepts(value: ComposerOptionValue) = when (value) {
        is ComposerOptionValue.Flag -> isSwitch
        is ComposerOptionValue.Text -> choices.any { it.value == value.value }
    }
}

/** Why a model cannot run on its computer right now. */
enum class ComposerModelBlock { NOT_INSTALLED, SIGNED_OUT }

/** What the computer says about a model beyond its name, efforts and modes. */
data class ComposerModelDetails(
    val traits: List<ComposerModelTrait> = emptyList(),
    val block: ComposerModelBlock? = null,
)
