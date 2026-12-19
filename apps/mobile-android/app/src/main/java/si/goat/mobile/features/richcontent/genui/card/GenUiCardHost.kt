package si.goat.mobile.features.richcontent.genui.card

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.features.richcontent.genui.GenUiResolvedIntent
import si.goat.mobile.features.richcontent.markdown.canOpenMarkdownFileLinks
import si.goat.mobile.features.richcontent.markdown.fileRoutePathSegments
import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Host wrapper around [GenUiCardSurface] connecting clipboard/haptics, localized copy, and
 * host-facing intent callbacks with strict capability gating so no unsupported intent ever renders
 * an enabled dead button.
 *
 * Mirrors RN `apps/mobile/src/features/genui/GenUiCardHost.tsx`.
 *
 * `open_file` follows RN's handler-only rule (`GenUiCardHost.tsx:53-60, 81-82`): when the caller
 * ([onOpenFile]) or scope (`onGenUiOpenFile`) supplies a handler, `open_file` is enabled (subject to
 * `canOperateHost`); only the default fallback handler (navigating to [GoatRoute.ThreadFile])
 * requires `navigator.canOpen(GoatRouteName.ThreadFile)` and a scope with non-blank `environmentId`
 * and `threadId`. The workspace-relative path is always re-validated before any handler runs.
 */
@Composable
fun GenUiCardHost(
    code: String,
    isFinal: Boolean,
    modifier: Modifier = Modifier,
    title: String? = null,
    canOperateHost: Boolean? = null,
    onFollowUp: ((String) -> Unit)? = null,
    onComposerPrefill: ((String) -> Boolean)? = null,
    onOpenFile: ((relativePath: String, line: Int?) -> Unit)? = null,
    fallback: (@Composable () -> Unit)? = null,
) {
    val context = LocalContext.current
    val haptic = LocalHapticFeedback.current
    val scope = LocalRichContentScope.current
    val navigator = LocalGoatNavigator.current

    val effectiveCanOperateHost = canOperateHost ?: (scope?.canOperateHost ?: true)
    val effectiveFollowUp = onFollowUp ?: scope?.onGenUiFollowUp
    val effectiveComposerPrefill = onComposerPrefill ?: scope?.onGenUiComposerPrefill
    val effectiveOpenFile: ((String, Int?) -> Unit)? = selectGenUiOpenFileHandler(
        fileContext = canOpenMarkdownFileLinks(navigator, scope),
        explicit = onOpenFile,
        fromScope = scope?.onGenUiOpenFile,
    ) {
        val envId = scope!!.environmentId
        val thrId = scope.threadId!!
        val openThreadFile: (String, Int?) -> Unit = { relativePath, line ->
            val validated = genUiWorkspaceRelativePathOrNull(relativePath)
            if (validated != null && canOpenMarkdownFileLinks(navigator, scope)) {
                navigator.navigate(
                    GoatRoute.ThreadFile(
                        scope = GoatFilesScope(environmentId = envId, threadId = thrId),
                        path = fileRoutePathSegments(validated),
                        line = line,
                    ),
                )
            }
        }
        openThreadFile
    }

    val copy = GenUiCardCopy(
        streamingLabel = stringResource(R.string.genui_preparing),
        dismissedLabel = stringResource(R.string.genui_dismissed),
        restoreLabel = stringResource(R.string.genui_restore),
        dismissLabel = stringResource(R.string.genui_dismiss),
        copiedLabel = stringResource(R.string.genui_copied),
        copyLabel = stringResource(R.string.genui_copy),
        resetLabel = stringResource(R.string.genui_reset),
        expandLabel = stringResource(R.string.genui_show),
        collapseLabel = stringResource(R.string.genui_hide),
    )

    val handleIntent: (GenUiResolvedIntent) -> Boolean = { intent ->
        when (intent) {
            is GenUiResolvedIntent.SendPrompt -> {
                if (effectiveCanOperateHost && effectiveFollowUp != null && intent.text.isNotBlank()) {
                    effectiveFollowUp(intent.text)
                    true
                } else {
                    false
                }
            }
            is GenUiResolvedIntent.SubmitForm -> {
                if (effectiveCanOperateHost && effectiveFollowUp != null && intent.summaryText.isNotBlank()) {
                    effectiveFollowUp(intent.summaryText)
                    true
                } else {
                    false
                }
            }
            is GenUiResolvedIntent.RunCommandProposal -> {
                if (effectiveCanOperateHost && effectiveComposerPrefill != null && intent.command.isNotBlank()) {
                    effectiveComposerPrefill(intent.command)
                    true
                } else {
                    false
                }
            }
            is GenUiResolvedIntent.CopyText -> {
                RichContentSharing.copyText(context, intent.text, label = "GenUI card")
                haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                true
            }
            is GenUiResolvedIntent.OpenFile -> {
                val relativePath = genUiWorkspaceRelativePathOrNull(intent.relativePath)
                if (relativePath != null && effectiveCanOperateHost && effectiveOpenFile != null) {
                    effectiveOpenFile(relativePath, intent.line)
                    true
                } else {
                    false
                }
            }
            is GenUiResolvedIntent.SetState,
            GenUiResolvedIntent.ResetState,
            GenUiResolvedIntent.Dismiss,
            -> true
        }
    }

    GenUiCardSurface(
        code = code,
        isFinal = isFinal,
        copy = copy,
        modifier = modifier,
        title = title,
        onIntent = handleIntent,
        canHandleIntentKind = { kind ->
            genUiCanHandleIntentKind(
                kind = kind,
                canOperateHost = effectiveCanOperateHost,
                hasFollowUp = effectiveFollowUp != null,
                hasComposerPrefill = effectiveComposerPrefill != null,
                hasOpenFile = effectiveOpenFile != null,
            )
        },
        fallback = fallback,
    )
}
