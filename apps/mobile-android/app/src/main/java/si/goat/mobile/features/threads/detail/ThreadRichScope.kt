package si.goat.mobile.features.threads.detail

import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.genui.card.genUiWorkspaceRelativePathOrNull
import si.goat.mobile.features.richcontent.markdown.CodexArtifactTemplate
import si.goat.mobile.features.richcontent.markdown.fileRoutePathSegments
import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef

internal fun threadRichScope(
    client: GoatRichContentHost,
    ref: GoatThreadRef,
    label: String,
    canOperate: Boolean,
    online: Boolean,
    navigator: GoatNavigator,
    onUseArtifactTemplate: ((CodexArtifactTemplate) -> Unit)? = null,
    onRequestVisualFix: ((String) -> Unit)? = null,
    mathRenderingEnabled: Boolean = true,
    onFollowUp: ((String) -> Unit)? = null,
    onComposerPrefill: ((String) -> Boolean)? = null,
): RichContentScope {
    val allowed = canOperate && online && ref.environmentId.isNotBlank() && ref.threadId.isNotBlank()
    val openFile: ((String, Int?) -> Unit)? = if (allowed && navigator.canOpen(GoatRouteName.ThreadFile)) {
        open@{ path, line ->
            val relative = genUiWorkspaceRelativePathOrNull(path) ?: return@open
            val route = GoatRoute.ThreadFile(
                scope = GoatFilesScope(environmentId = ref.environmentId, threadId = ref.threadId),
                path = fileRoutePathSegments(relative),
                line = line,
            )
            if (navigator.canDraw(route)) navigator.navigate(route)
        }
    } else null
    return RichContentScope(
        host = client,
        environmentId = ref.environmentId,
        threadId = ref.threadId,
        machineLabel = label,
        canOperateHost = allowed,
        onUseArtifactTemplate = if (allowed) onUseArtifactTemplate else null,
        onRequestVisualFix = if (allowed) onRequestVisualFix else null,
        mathRenderingEnabled = mathRenderingEnabled,
        onGenUiOpenFile = openFile,
        // A page or card an agent wrote can answer into its thread (web ThreadColumn.tsx:866, GenUiCardHost.tsx:41-60).
        onVisualFollowUp = if (allowed && onFollowUp != null) { prompt, _ -> onFollowUp(prompt) } else null,
        onGenUiFollowUp = if (allowed) onFollowUp else null,
        onGenUiComposerPrefill = if (allowed) onComposerPrefill else null,
    )
}

/** A closed fence in a still-streaming message can already be visible. Keep host actions off until settle. */
internal fun RichContentScope.forReply(streaming: Boolean): RichContentScope =
    if (!streaming) this else copy(
        canOperateHost = false,
        onUseArtifactTemplate = null,
        onRequestVisualFix = null,
        onVisualFollowUp = null,
        onGenUiOpenFile = null,
        onGenUiFollowUp = null,
        onGenUiComposerPrefill = null,
    )
