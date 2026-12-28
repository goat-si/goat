package si.goat.mobile.features.prs.activity

import si.goat.mobile.designsystem.components.uniqueListKeys
import si.goat.mobile.features.prs.ui.pullRequestTranslator
import androidx.compose.foundation.BorderStroke
import si.goat.mobile.features.prs.ui.rememberRetained
import si.goat.mobile.features.prs.ui.retainedKey
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowForward
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.Visibility
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestPermissions
import si.goat.mobile.features.prs.data.PullRequestReviewMode
import si.goat.mobile.features.prs.data.PullRequestRoutes
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.ui.PullRequestCardGroup
import si.goat.mobile.features.prs.ui.PullRequestCardHeader
import si.goat.mobile.features.prs.ui.PullRequestMenuButton
import si.goat.mobile.features.prs.ui.PullRequestMenuItem
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * PR Guide Stop screen (card presentation on Android per Stack.tsx:725-728).
 *
 * Ports apps/mobile/src/features/pull-requests/guide/PullRequestGuideScreen.tsx:111-352.
 */
@Composable
internal fun PullRequestGuideStopRoute(
    route: GoatRoute.PullRequestGuideStop,
    coreClient: GoatCoreClient,
    modifier: Modifier = Modifier,
) {
    val tr = pullRequestTranslator()
    val navigator = LocalGoatNavigator.current
    val target = remember(route.params) { PullRequestTarget.from(route.params) }
    val requestedPosition = remember(route.params) { PullRequestRoutes.guidePosition(route.params) }
    val guideHeadSha = remember(route.params) { PullRequestRoutes.guideHeadSha(route.params) }
    val guideGeneratedAt = remember(route.params) { PullRequestRoutes.guideGeneratedAt(route.params) }

    if (target == null || requestedPosition == null || guideHeadSha == null || guideGeneratedAt == null) {
        Column(modifier = modifier.fillMaxSize().background(GoatTheme.colors.screen)) {
            PullRequestCardHeader(title = tr("Review guide"), onBack = { navigator.goBack() })
            Text(
                text = tr("Loading stop…"),
                style = MaterialTheme.typography.bodyMedium,
                color = GoatTheme.colors.foregroundMuted,
                modifier = Modifier.padding(20.dp),
            )
        }
        return
    }

    val scope = rememberCoroutineScope()
    val guideHolder = rememberRetained(retainedKey("PullRequestGuideStateHolder", coreClient, target)) { retainedScope ->
        PullRequestGuideStateHolder(
            target = target,
            environment = null,
            coreClient = coreClient,
            scope = retainedScope,
        )
    }
    val stopLoader = rememberRetained(retainedKey("PullRequestGuideStopLoader", coreClient, target)) { retainedScope ->
        PullRequestGuideStopLoader(
            target = target,
            coreClient = coreClient,
            scope = retainedScope,
        )
    }

    LaunchedEffect(target) {
        stopLoader.loadContext { env ->
            guideHolder.updateEnvironment(env)
            if (env?.reviewGuidesEnabled == true) {
                guideHolder.load()
            }
        }
    }

    DisposableEffect(guideHolder) {
        guideHolder.setPollingActive(true)
        onDispose { guideHolder.setPollingActive(false) }
    }

    val guideState by guideHolder.uiState.collectAsStateWithLifecycle()
    val diffState by stopLoader.state.collectAsStateWithLifecycle()
    val wordWrap by GuideWordWrapPreference.enabled.collectAsStateWithLifecycle()

    val guide = guideState.derived.guide
    val clampedPosition = if (guide != null && guide.stops.isNotEmpty()) {
        requestedPosition.coerceIn(0, guide.stops.lastIndex)
    } else {
        maxOf(0, requestedPosition)
    }
    val stop = guide?.stops?.getOrNull(clampedPosition)
    val wantedPaths = remember(stop) { stop?.let(::stopFilePaths).orEmpty() }

    LaunchedEffect(guideState.enabled, wantedPaths) {
        if (guideState.enabled && wantedPaths.isNotEmpty()) {
            stopLoader.ensureDiffLoadedFor(wantedPaths)
        }
    }

    PullRequestGuideStopContent(
        target = target,
        requestedPosition = requestedPosition,
        guideHeadSha = guideHeadSha,
        guideGeneratedAt = guideGeneratedAt,
        guideState = guideState,
        diffState = diffState,
        wordWrap = wordWrap,
        onBack = { navigator.goBack() },
        onToggleWordWrap = GuideWordWrapPreference::toggle,
        onRefreshGuide = guideHolder::load,
        onWriteGuide = guideHolder::write,
        onFinishTour = {
            while (navigator.topRoute?.name == GoatRouteName.PullRequestGuideStop) {
                if (!navigator.goBack()) break
            }
        },
        modifier = modifier,
    )
}

@Composable
internal fun PullRequestGuideStopContent(
    target: PullRequestTarget,
    requestedPosition: Int,
    guideHeadSha: String,
    guideGeneratedAt: String,
    guideState: PullRequestGuideUiState,
    diffState: PullRequestGuideStopDiffState,
    wordWrap: Boolean,
    onBack: () -> Unit,
    onToggleWordWrap: () -> Unit,
    onRefreshGuide: () -> Unit,
    onWriteGuide: () -> Unit,
    onFinishTour: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = pullRequestTranslator()
    val colors = GoatTheme.colors
    val navigator = LocalGoatNavigator.current
    val derived = guideState.derived
    val guide = derived.guide
    val stale = derived.stale
    val position = if (guide != null && guide.stops.isNotEmpty()) {
        requestedPosition.coerceIn(0, guide.stops.lastIndex)
    } else {
        maxOf(0, requestedPosition)
    }
    val stop = guide?.stops?.getOrNull(position)
    val changedGuide = guide != null &&
        (guide.headSha != guideHeadSha || guide.generatedAt != guideGeneratedAt)
    val permissions = PullRequestPermissions.of(diffState.environment, diffState.detail)
    val reviewRoute = remember(target) { PullRequestRoutes.review(target, PullRequestReviewMode.REVIEW) }
    val canReview = permissions.verdicts.isNotEmpty() &&
        diffState.detail?.headSha == guideHeadSha &&
        navigator.canDraw(reviewRoute)
    val notes = remember(stop) { stop?.let(::letterStopNotes).orEmpty() }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .navigationBarsPadding(),
    ) {
        PullRequestCardHeader(
            title = tr("Stop ${requestedPosition + 1}"),
            onBack = onBack,
            actions = {
                PullRequestMenuButton(
                    contentDescription = tr("Guide options"),
                    icon = Icons.Rounded.MoreHoriz,
                    items = listOf(
                        PullRequestMenuItem(id = "word-wrap", title = tr("Word wrap"), checked = wordWrap),
                    ),
                    onSelect = { onToggleWordWrap() },
                )
            },
        )

        LazyColumn(
            modifier = Modifier.weight(1f).fillMaxWidth(),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(20.dp),
        ) {
            when {
                !guideState.enabled -> {
                    item(key = "stop:disabled") {
                        Text(
                            text = tr("Review guides are disabled for this server."),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                }
                changedGuide -> {
                    item(key = "stop:rewritten") {
                        Text(
                            text = tr("This guide was rewritten. Go back to start the new tour."),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                }
                stop == null -> {
                    item(key = "stop:loading") {
                        Text(
                            text = guideState.error ?: tr("Loading stop…"),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                }
                else -> {
                    if (guideState.notice.kind != GuideNoticeKind.READY) {
                        item(key = "stop:notice") {
                            GuideNoticeCard(
                                state = guideState,
                                onRefresh = onRefreshGuide,
                                onWrite = onWriteGuide,
                            )
                        }
                    }

                    item(key = "stop:title") {
                        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                            Text(
                                text = stop.title,
                                style = MaterialTheme.typography.headlineSmall,
                                color = colors.foreground,
                                modifier = Modifier.semantics { heading() },
                            )
                            PullRequestMarkdownText(markdown = stop.summary)
                        }
                    }

                    val attention = stop.attention
                    if (attention != null) {
                        item(key = "stop:attention") {
                            Surface(
                                shape = RoundedCornerShape(14.dp),
                                color = colors.groupedCard,
                                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Column(
                                    modifier = Modifier.padding(16.dp),
                                    verticalArrangement = Arrangement.spacedBy(10.dp),
                                ) {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    ) {
                                        Icon(
                                            imageVector = Icons.Rounded.Visibility,
                                            contentDescription = null,
                                            tint = colors.foregroundMuted,
                                            modifier = Modifier.size(18.dp),
                                        )
                                        Text(
                                            text = guideAttentionLabel(attention.kind),
                                            style = MaterialTheme.typography.titleMedium,
                                            color = colors.foreground,
                                        )
                                    }
                                    PullRequestMarkdownText(markdown = attention.note)
                                }
                            }
                        }
                    }

                    if (stale) {
                        item(key = "stop:stale-excerpts") {
                            Text(
                                text = tr("Excerpts are hidden until the guide is rewritten for the current head."),
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.foregroundMuted,
                            )
                        }
                    } else {
                        // One range can carry two captions.
                        val excerptKeys = stop.excerpts.uniqueListKeys { "excerpt:${it.path}:${it.side}:${it.start}:${it.end}" }
                        itemsIndexed(
                            items = stop.excerpts,
                            key = { index, _ -> excerptKeys[index] },
                        ) { _, excerpt ->
                            val fileRoute = remember(target, excerpt.path, excerpt.start) {
                                PullRequestRoutes.file(target = target, path = excerpt.path, line = excerpt.start)
                            }
                            val canOpenFile = navigator.canDraw(fileRoute)
                            ReviewGuideExcerptCard(
                                excerpt = excerpt,
                                fileRows = diffState.filesByPath[excerpt.path],
                                loading = diffState.loadingDiff,
                                wordWrap = wordWrap,
                                onOpen = if (canOpenFile) {
                                    { navigator.push(fileRoute) }
                                } else {
                                    null
                                },
                            )
                        }
                    }

                    if (diffState.diffError != null) {
                        item(key = "stop:diff-error") {
                            Text(
                                text = diffState.diffError,
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.danger,
                            )
                        }
                    }

                    if (notes.isNotEmpty()) {
                        item(key = "stop:notes") {
                            Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
                                Text(
                                    text = tr("Notes on this stop"),
                                    style = MaterialTheme.typography.titleMedium,
                                    color = colors.foreground,
                                    modifier = Modifier.semantics { heading() },
                                )
                                notes.forEach { (marker, note) ->
                                    Row(
                                        modifier = Modifier.fillMaxWidth(),
                                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                                    ) {
                                        Box(
                                            modifier = Modifier
                                                .size(28.dp)
                                                .clip(RoundedCornerShape(8.dp))
                                                .background(colors.groupedCard),
                                            contentAlignment = Alignment.Center,
                                        ) {
                                            Text(
                                                text = marker,
                                                style = MaterialTheme.typography.labelMedium,
                                                color = colors.foreground,
                                            )
                                        }
                                        Column(
                                            modifier = Modifier.weight(1f),
                                            verticalArrangement = Arrangement.spacedBy(4.dp),
                                        ) {
                                            Text(
                                                text = note.title,
                                                style = MaterialTheme.typography.titleMedium,
                                                color = colors.foreground,
                                            )
                                            Text(
                                                text = "${note.path.substringAfterLast('/')}:${note.line}",
                                                style = MaterialTheme.typography.bodySmall,
                                                color = colors.foregroundMuted,
                                            )
                                            PullRequestMarkdownText(markdown = note.body)
                                        }
                                    }
                                }
                            }
                        }
                    }

                    if (stop.files.isNotEmpty()) {
                        item(key = "stop:files") {
                            PullRequestCardGroup {
                                stop.files.forEachIndexed { index, file ->
                                    val fileRoute = remember(target, file.path) {
                                        PullRequestRoutes.file(target = target, path = file.path)
                                    }
                                    val canOpen = navigator.canDraw(fileRoute)
                                    PullRequestCardRow(
                                        title = file.path,
                                        detail = file.note,
                                        icon = Icons.Rounded.Description,
                                        last = index == stop.files.lastIndex,
                                        onClick = if (canOpen) {
                                            { navigator.navigate(fileRoute) }
                                        } else {
                                            null
                                        },
                                    )
                                }
                            }
                        }
                    }

                    if (stop.questions.isNotEmpty()) {
                        item(key = "stop:questions") {
                            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                                Text(
                                    text = tr("Questions to consider"),
                                    style = MaterialTheme.typography.titleMedium,
                                    color = colors.foreground,
                                    modifier = Modifier.semantics { heading() },
                                )
                                stop.questions.forEach { question ->
                                    PullRequestMarkdownText(markdown = question)
                                }
                            }
                        }
                    }

                    item(key = "stop:footer") {
                        val hasNext = guide != null && position < guide.stops.lastIndex
                        val nextRoute = if (hasNext) {
                            PullRequestRoutes.guideStop(
                                target = target,
                                position = stepTourPosition(position, 1, guide!!.stops.size),
                                guideHeadSha = guideHeadSha,
                                guideGeneratedAt = guideGeneratedAt,
                            )
                        } else {
                            null
                        }
                        val canPushNext = nextRoute != null && navigator.canDraw(nextRoute)
                        val footerAction: (() -> Unit)? = when {
                            hasNext && canPushNext -> {
                                { navigator.push(nextRoute!!) }
                            }
                            !hasNext && canReview -> {
                                { navigator.navigate(reviewRoute) }
                            }
                            !hasNext -> onFinishTour
                            else -> null
                        }
                        if (footerAction != null) {
                            val footerA11y = when {
                                hasNext -> tr("Next stop")
                                canReview -> tr("Finish review")
                                else -> tr("Finish tour")
                            }
                            val overline = if (hasNext) {
                                tr("Next · ${position + 2} of ${guide!!.stops.size}")
                            } else {
                                tr("End of guide")
                            }
                            val headline = when {
                                hasNext -> guide!!.stops[position + 1].title
                                canReview -> tr("Finish review")
                                else -> tr("Finish tour")
                            }
                            Column(modifier = Modifier.fillMaxWidth()) {
                                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .semantics(mergeDescendants = true) { contentDescription = footerA11y }
                                        .clickable(role = Role.Button, onClick = footerAction)
                                        .padding(top = 18.dp, bottom = 8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(16.dp),
                                ) {
                                    Column(
                                        modifier = Modifier.weight(1f),
                                        verticalArrangement = Arrangement.spacedBy(4.dp),
                                    ) {
                                        Text(
                                            text = overline,
                                            style = MaterialTheme.typography.bodySmall,
                                            color = colors.foregroundMuted,
                                        )
                                        Text(
                                            text = headline,
                                            style = MaterialTheme.typography.titleMedium,
                                            color = colors.foreground,
                                        )
                                    }
                                    Box(
                                        modifier = Modifier
                                            .size(44.dp)
                                            .clip(CircleShape)
                                            .background(colors.primary),
                                        contentAlignment = Alignment.Center,
                                    ) {
                                        Icon(
                                            imageVector = if (hasNext) {
                                                Icons.AutoMirrored.Rounded.ArrowForward
                                            } else {
                                                Icons.Rounded.Check
                                            },
                                            contentDescription = null,
                                            tint = colors.onPrimary,
                                            modifier = Modifier.size(20.dp),
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
