package si.goat.mobile.features.demo

import androidx.annotation.StringRes
import si.goat.mobile.R
import si.goat.mobile.features.bots.face.BotFaceState
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.ProviderRequestKind

/** The bots of the demo. Every name and number here is made up. */
internal enum class DemoBot(
    /** Null for GOAT, whose name is the same everywhere. */
    @StringRes val nameRes: Int?,
    @StringRes val aboutRes: Int,
    val shape: String,
    val face: BotFaceState,
    val messages: List<DemoMessage>,
) {
    GOAT(null, R.string.demo_bot_goat_about, "goat", BotFaceState.IDLE, talk(R.string.demo_goat_ask, R.string.demo_goat_answer)),
    RELEASE(R.string.demo_bot_release, R.string.demo_bot_release_about, "bean", BotFaceState.WORKING, talk(R.string.demo_release_ask, R.string.demo_release_answer)),
    RESEARCH(R.string.demo_bot_research, R.string.demo_bot_research_about, "hex", BotFaceState.IDLE, talk(R.string.demo_research_ask, R.string.demo_research_answer)),
}

internal enum class DemoThread(@StringRes val titleRes: Int, val project: String, val messages: List<DemoMessage>) {
    SIGN_IN(R.string.demo_thread_sign_in, DemoSamples.RECIPE_PROJECT, talk(R.string.demo_sign_in_ask, R.string.demo_sign_in_answer)),
    SEARCH(R.string.demo_thread_search, DemoSamples.PHOTO_PROJECT, talk(R.string.demo_search_ask, R.string.demo_search_answer)),
    NOTES(R.string.demo_thread_notes, DemoSamples.RECIPE_PROJECT, talk(R.string.demo_notes_ask, R.string.demo_notes_text)),
}

internal enum class DemoDocument(@StringRes val titleRes: Int, @StringRes val textRes: Int, @StringRes val kindRes: Int) {
    NOTES(R.string.demo_thread_notes, R.string.demo_notes_text, R.string.library_rn_817047065121ef0c),
    MEMORY(R.string.demo_memory_title, R.string.demo_memory_text, R.string.memory_title),
}

private fun talk(@StringRes ask: Int, @StringRes answer: Int) = listOf(DemoMessage(true, ask), DemoMessage(false, answer))

internal object DemoSamples {
    const val RECIPE_PROJECT = "recipe-app"
    const val PHOTO_PROJECT = "photo-search"
    val projects = listOf(RECIPE_PROJECT to "~/recipe-app", PHOTO_PROJECT to "~/photo-search")
    val reply: Int = R.string.demo_reply
    val colors = listOf(R.string.demo_color_black, R.string.demo_color_white, R.string.demo_color_bot)
    val providers = listOf("Claude", "Codex")

    /** Shown with the app's own approval card. */
    val runTests = PendingApproval(requestId = "demo-run-tests", kind = ProviderRequestKind.COMMAND, detail = "npm test")
}
