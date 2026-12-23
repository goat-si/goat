package si.goat.mobile.features.richcontent

import androidx.compose.ui.platform.LocalContext
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.designsystem.theme.LocalGoatTextAppearance
import si.goat.mobile.features.richcontent.markdown.CodexArtifactTemplate
import si.goat.mobile.features.richcontent.markdown.ThreadLinkPlacement

/**
 * Where rich feed content reads from: the host, the machine and thread of the feed, and the RN
 * callbacks (`AssistantMarkdownBlocks.tsx:130-131`, `GoatBotMarkdown.tsx:61`). The thread screen
 * (lane A3) provides it once around its feed with [ProvideRichContent]; renderers that need the
 * host read it from here.
 */
data class RichContentScope(
    val host: GoatRichContentHost,
    val environmentId: String,
    val threadId: String?,
    /** RN `environmentLabel` of the machine, shown as the artifact viewer subtitle (TurnArtifactChip.tsx:20). */
    val machineLabel: String,
    /** RN sends the error back as a follow-up asking the agent to fix the visual; null hides Fix. */
    val onRequestVisualFix: ((String) -> Unit)? = null,
    /** RN `onVisualFollowUp` (`GoatBotMarkdown.tsx:61`) -> `LiveVisualCard.onFollowUp`; null hides follow-up actions. */
    val onVisualFollowUp: ((prompt: String, title: String?) -> Unit)? = null,
    /** RN `onUseArtifactTemplate` (`AssistantMarkdownBlocks.tsx:130`); null hides the "Use template" button. */
    val onUseArtifactTemplate: ((CodexArtifactTemplate) -> Unit)? = null,
    /** RN `mathRenderingEnabled` (`AppearancePreferencesProvider.tsx:362`); defaults to true unless turned off. */
    val mathRenderingEnabled: Boolean = true,
    /**
     * RN GenUI `onFollowUp` (`send_prompt`, `submit_form`), kept separate from [onVisualFollowUp]:
     * thread replies wire live-html follow-ups without GenUI follow-ups (`AssistantMarkdownContent.tsx:404-415`).
     */
    val onGenUiFollowUp: ((String) -> Unit)? = null,
    /** RN GenUI `onComposerPrefill` (`run_command_proposal`); returns false when the draft was occupied. */
    val onGenUiComposerPrefill: ((String) -> Boolean)? = null,
    /**
     * RN GenUI `onOpenFile` (`open_file`); when null, `GenUiCardHost` falls back to `GoatRoute.ThreadFile`
     * navigation under the same gating as `MarkdownFileLinks` (`navigator.canOpen(ThreadFile)` + thread scope).
     */
    val onGenUiOpenFile: ((relativePath: String, line: Int?) -> Unit)? = null,
    /** RN `canOperateHost` (`GenUiCardHost.tsx:12`); false disables host-facing GenUI intents. */
    val canOperateHost: Boolean = true,
    /**
     * Where the feed's turns place a linked thread (RN `placeFeedTurnThread`, useThreadFeedMarkdown.tsx:160-168): the
     * thread lane supplies it from the turns that started or messaged the thread. Null when the content has no feed.
     */
    val placeTurnThread: ((threadId: String) -> ThreadLinkPlacement?)? = null,
    /**
     * Shows a web address inside the app, such as a pull request, and returns false when the browser should open it.
     * [ProvideRichContent] supplies it unless the caller has its own.
     */
    val onOpenWebLink: ((url: String) -> Boolean)? = null,
)

/** Null outside a feed: renderers that need the host then show their offline form. */
val LocalRichContentScope = staticCompositionLocalOf<RichContentScope?> { null }

@Composable
fun ProvideRichContent(scope: RichContentScope, content: @Composable () -> Unit) {
    // Settings > Appearance > Render math turns math off everywhere; a caller may still turn it off for its own feed.
    val math = scope.mathRenderingEnabled && LocalGoatTextAppearance.current.renderMath
    val context = LocalContext.current
    val navigator = rememberNavigatorLookup()
    val resolved = remember(scope, math, context, navigator) {
        val openWebLink = scope.onOpenWebLink ?: { url -> RichContentWebLinks.open(context, navigator(), scope, url) }
        scope.copy(mathRenderingEnabled = math, onOpenWebLink = openWebLink)
    }
    CompositionLocalProvider(LocalRichContentScope provides resolved, content = content)
}
