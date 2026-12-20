package si.goat.mobile.features.pullrequests.sheets

import si.goat.mobile.features.pullrequests.previewClientWithOfflineMachine
import android.app.Activity
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.View
import android.view.WindowManager
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import java.io.File
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.resetMain
import org.junit.Assume
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.app.MainActivity
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PendingReviewComment
import si.goat.mobile.features.prs.data.PullRequestActor
import si.goat.mobile.features.prs.data.PullRequestEditField
import si.goat.mobile.features.prs.data.PullRequestLabelCandidate
import si.goat.mobile.features.prs.data.PullRequestReviewMode
import si.goat.mobile.features.prs.data.PullRequestReviewPosition
import si.goat.mobile.features.prs.data.PullRequestReviewVerdict
import si.goat.mobile.features.prs.data.PullRequestReviewerCandidate
import si.goat.mobile.features.prs.data.PullRequestReviewerKind
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.prs.sheets.PullRequestEditSheetBody
import si.goat.mobile.features.prs.sheets.PullRequestEditUiState
import si.goat.mobile.features.prs.sheets.PullRequestInlineCommentArgs
import si.goat.mobile.features.prs.sheets.PullRequestInlineCommentBody
import si.goat.mobile.features.prs.sheets.PullRequestInlineCommentUiState
import si.goat.mobile.features.prs.sheets.PullRequestLabelsBody
import si.goat.mobile.features.prs.sheets.PullRequestLabelsUiState
import si.goat.mobile.features.prs.sheets.PullRequestMentionsUiState
import si.goat.mobile.features.prs.sheets.PullRequestReviewSheetBody
import si.goat.mobile.features.prs.sheets.PullRequestReviewUiState
import si.goat.mobile.features.prs.sheets.PullRequestReviewersBody
import si.goat.mobile.features.prs.sheets.PullRequestReviewersUiState
import si.goat.mobile.features.prs.sheets.ReviewerTruncation
import si.goat.mobile.features.prs.sheets.pendingCommentRoute

/**
 * Headless Light and Dark Robolectric renders for every screen and primary state in the A7 sheets slice.
 * Skipped unless `A7_RENDER_DIR` is set.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi")
class PullRequestSheetsHeadlessRenderTest {

    private val target = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
    private val headSha = "a66bf5f200006537"

    private fun idle() {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(2))
    }

    private fun screens(): List<Pair<String, () -> (@Composable () -> Unit)>> {
        val client = previewClientWithOfflineMachine()
        val detail = kotlinx.coroutines.runBlocking {
            (client.loadPullRequestDetail(target.ref) as CoreValueResult.Success).value
        }
        val currentDraft = PendingReviewComment(
            id = "c-1",
            path = "app/src/main/java/si/goat/mobile/review/ReviewWordDiff.kt",
            position = PullRequestReviewPosition.Added(12),
            body = "Consider guarding against whitespace-only strings before tokenizing.",
            headSha = headSha,
            code = "+        val tokens = tokenize(new)",
        )
        val staleDraft = currentDraft.copy(
            id = "c-stale",
            headSha = "old0000000000001",
            body = "Check prefix bounds after the refactor.",
        )
        val mentionState = PullRequestMentionsUiState(
            active = true,
            candidates = listOf(
                PullRequestActor("mina", "Mina Choi"),
                PullRequestActor("leo", "Leo Martin"),
            ),
            isLoading = false,
            failed = false,
            incomplete = false,
        )

        return listOf(
            "review-default" to {
                val state = PullRequestReviewUiState(
                    mode = PullRequestReviewMode.REVIEW,
                    target = target,
                    detail = detail,
                    isLoading = false,
                    draftReady = true,
                    body = "Looks clean overall, left one note for @mi",
                    pendingComments = listOf(currentDraft),
                    offeredVerdicts = listOf(
                        PullRequestReviewVerdict.COMMENT,
                        PullRequestReviewVerdict.APPROVE,
                        PullRequestReviewVerdict.REQUEST_CHANGES,
                    ),
                    selectedVerdict = PullRequestReviewVerdict.APPROVE,
                    canSubmit = true,
                    terminology = ChangeRequestTerminology.forProvider("github"),
                )
                val content: @Composable () -> Unit = {
                    Box(Modifier.fillMaxSize().statusBarsPadding()) {
                        PullRequestReviewSheetBody(
                            state = state,
                            mentionState = mentionState,
                            onClose = {},
                            onSelectVerdict = {},
                            onBodyChange = {},
                            onBlurInput = {},
                            onSelectMention = { null },
                            onSubmit = {},
                            resolvePendingRoute = { draft, outdated ->
                                pendingCommentRoute(target, draft, outdated)
                            },
                            onOpenPendingRoute = {},
                        )
                    }
                }
                content
            },
            "review-comment" to {
                val state = PullRequestReviewUiState(
                    mode = PullRequestReviewMode.COMMENT,
                    target = target,
                    detail = detail,
                    isLoading = false,
                    draftReady = true,
                    body = "Verified on Pixel 8a; ready once CI is green.",
                    canSubmit = true,
                    terminology = ChangeRequestTerminology.forProvider("github"),
                )
                val content: @Composable () -> Unit = {
                    Box(Modifier.fillMaxSize().statusBarsPadding()) {
                        PullRequestReviewSheetBody(
                            state = state,
                            mentionState = PullRequestMentionsUiState(),
                            onClose = {},
                            onSelectVerdict = {},
                            onBodyChange = {},
                            onBlurInput = {},
                            onSelectMention = { null },
                            onSubmit = {},
                            resolvePendingRoute = { _, _ -> null },
                            onOpenPendingRoute = {},
                        )
                    }
                }
                content
            },
            "review-stale" to {
                val state = PullRequestReviewUiState(
                    mode = PullRequestReviewMode.REVIEW,
                    target = target,
                    detail = detail,
                    isLoading = false,
                    draftReady = true,
                    body = "Re-checking after force push.",
                    pendingComments = listOf(staleDraft),
                    offeredVerdicts = listOf(
                        PullRequestReviewVerdict.COMMENT,
                        PullRequestReviewVerdict.APPROVE,
                        PullRequestReviewVerdict.REQUEST_CHANGES,
                    ),
                    selectedVerdict = PullRequestReviewVerdict.COMMENT,
                    stale = true,
                    canSubmit = false,
                    terminology = ChangeRequestTerminology.forProvider("github"),
                )
                val content: @Composable () -> Unit = {
                    Box(Modifier.fillMaxSize().statusBarsPadding()) {
                        PullRequestReviewSheetBody(
                            state = state,
                            mentionState = PullRequestMentionsUiState(),
                            onClose = {},
                            onSelectVerdict = {},
                            onBodyChange = {},
                            onBlurInput = {},
                            onSelectMention = { null },
                            onSubmit = {},
                            resolvePendingRoute = { draft, outdated ->
                                pendingCommentRoute(target, draft, outdated)
                            },
                            onOpenPendingRoute = {},
                        )
                    }
                }
                content
            },
            "edit-title" to {
                val state = PullRequestEditUiState(
                    target = target,
                    field = PullRequestEditField.TITLE,
                    detail = detail,
                    original = detail.title,
                    value = "Android inline review and decision history",
                    allowed = true,
                    unchanged = false,
                    terminology = ChangeRequestTerminology.forProvider("github"),
                )
                val content: @Composable () -> Unit = {
                    Box(Modifier.fillMaxSize().statusBarsPadding()) {
                        PullRequestEditSheetBody(
                            state = state,
                            mentionState = PullRequestMentionsUiState(),
                            onClose = {},
                            onValueChange = {},
                            onBlurInput = {},
                            onSelectMention = { null },
                            onSave = {},
                        )
                    }
                }
                content
            },
            "edit-body" to {
                val state = PullRequestEditUiState(
                    target = target,
                    field = PullRequestEditField.BODY,
                    detail = detail,
                    original = detail.body,
                    value = detail.body + "\n\ncc @mina",
                    allowed = true,
                    unchanged = false,
                    terminology = ChangeRequestTerminology.forProvider("github"),
                )
                val content: @Composable () -> Unit = {
                    Box(Modifier.fillMaxSize().statusBarsPadding()) {
                        PullRequestEditSheetBody(
                            state = state,
                            mentionState = PullRequestMentionsUiState(),
                            onClose = {},
                            onValueChange = {},
                            onBlurInput = {},
                            onSelectMention = { null },
                            onSave = {},
                        )
                    }
                }
                content
            },
            "reviewers-list" to {
                val state = PullRequestReviewersUiState(
                    target = target,
                    detail = detail,
                    detailLoading = false,
                    listCandidates = true,
                    allowed = true,
                    candidates = listOf(
                        PullRequestReviewerCandidate("leo", PullRequestReviewerKind.USER, "leo", "Leo Martin", null, true),
                        PullRequestReviewerCandidate("team-mobile", PullRequestReviewerKind.TEAM, "goat-si/mobile", "Mobile", null, false),
                        PullRequestReviewerCandidate("jun", PullRequestReviewerKind.USER, "jun", "Jun Park", null, false),
                    ),
                    isLoadingCandidates = false,
                    truncation = ReviewerTruncation.SEARCHABLE,
                    terminology = ChangeRequestTerminology.forProvider("github"),
                )
                val content: @Composable () -> Unit = {
                    Box(Modifier.fillMaxSize().statusBarsPadding()) {
                        PullRequestReviewersBody(
                            state = state,
                            onClose = {},
                            onQueryChange = {},
                            onToggleReviewer = {},
                            onSubmitManual = {},
                            onRetry = {},
                        )
                    }
                }
                content
            },
            "reviewers-manual" to {
                val state = PullRequestReviewersUiState(
                    target = target,
                    detail = detail,
                    detailLoading = false,
                    listCandidates = false,
                    allowed = true,
                    query = "leo",
                    isLoadingCandidates = false,
                    terminology = ChangeRequestTerminology.forProvider("github"),
                )
                val content: @Composable () -> Unit = {
                    Box(Modifier.fillMaxSize().statusBarsPadding()) {
                        PullRequestReviewersBody(
                            state = state,
                            onClose = {},
                            onQueryChange = {},
                            onToggleReviewer = {},
                            onSubmitManual = {},
                            onRetry = {},
                        )
                    }
                }
                content
            },
            "labels-default" to {
                val state = PullRequestLabelsUiState(
                    target = target,
                    candidates = listOf(
                        PullRequestLabelCandidate("android", "3DDC84", "Native Android app", isApplied = true),
                        PullRequestLabelCandidate("needs review", "FBCA04", null, isApplied = true),
                        PullRequestLabelCandidate("pen", "1D76DB", "Pen relay", isApplied = false),
                        PullRequestLabelCandidate("dependencies", "0366D6", null, isApplied = false),
                    ),
                    truncated = true,
                    isLoading = false,
                    allowed = true,
                )
                val content: @Composable () -> Unit = {
                    PullRequestLabelsBody(
                        state = state,
                        onBack = {},
                        onQueryChange = {},
                        onToggleLabel = {},
                        onRetry = {},
                    )
                }
                content
            },
            "inline-comment-new" to {
                val state = PullRequestInlineCommentUiState(
                    params = PullRequestInlineCommentArgs(
                        target = target,
                        path = currentDraft.path,
                        oldPath = null,
                        position = currentDraft.position,
                        headSha = headSha,
                        code = currentDraft.code,
                        draftId = null,
                    ),
                    detail = detail,
                    isLoading = false,
                    draftReady = true,
                    isEditing = false,
                    body = "Should we reuse the regex matcher across calls?",
                    canInlineComment = true,
                    canSave = true,
                )
                val content: @Composable () -> Unit = {
                    PullRequestInlineCommentBody(
                        state = state,
                        mentionState = PullRequestMentionsUiState(),
                        onClose = {},
                        onBodyChange = {},
                        onBlurInput = {},
                        onSelectMention = { null },
                        onSave = {},
                        onDeleteDraft = {},
                    )
                }
                content
            },
            "inline-comment-edit" to {
                val state = PullRequestInlineCommentUiState(
                    params = PullRequestInlineCommentArgs(
                        target = target,
                        path = currentDraft.path,
                        oldPath = null,
                        position = currentDraft.position,
                        headSha = headSha,
                        code = currentDraft.code,
                        draftId = currentDraft.id,
                    ),
                    detail = detail,
                    isLoading = false,
                    draftReady = true,
                    isEditing = true,
                    body = currentDraft.body,
                    canInlineComment = true,
                    canSave = true,
                )
                val content: @Composable () -> Unit = {
                    PullRequestInlineCommentBody(
                        state = state,
                        mentionState = PullRequestMentionsUiState(),
                        onClose = {},
                        onBodyChange = {},
                        onBlurInput = {},
                        onSelectMention = { null },
                        onSave = {},
                        onDeleteDraft = {},
                    )
                }
                content
            },
        )
    }

    @Test
    fun rendersEverySheetScreenInLightAndDark() {
        val outDir = System.getenv("A7_RENDER_DIR")?.takeIf { it.isNotBlank() }?.let(::File)
        Assume.assumeTrue("set A7_RENDER_DIR to write headless renders", outDir != null)
        outDir!!.mkdirs()
        Dispatchers.resetMain()
        screens().forEach { (name, factory) ->
            listOf(false to "light", true to "dark").forEach { (dark, suffix) ->
                val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
                val activity = controller.get()
                val content = factory()
                activity.setContent {
                    GoatNativeTheme(darkTheme = dark) {
                        Surface(modifier = Modifier.fillMaxSize(), color = GoatTheme.colors.card) {
                            content()
                        }
                    }
                }
                idle()
                val bitmap = captureAllWindows(activity)
                File(outDir, "a7-sheets-$name-$suffix.png").outputStream().use {
                    bitmap.compress(Bitmap.CompressFormat.PNG, 100, it)
                }
                controller.pause().stop().destroy()
                idle()
            }
        }
    }

    private fun captureAllWindows(activity: Activity): Bitmap {
        val decor = activity.window.decorView
        val width = decor.width
        val height = decor.height
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        rootViews().filter { it.isAttachedToWindow && it.width > 0 && it.height > 0 }.forEach { view ->
            val params = view.layoutParams as? WindowManager.LayoutParams
            if (view !== decor && params != null && (params.flags and WindowManager.LayoutParams.FLAG_DIM_BEHIND) != 0) {
                canvas.drawColor(android.graphics.Color.argb((params.dimAmount * 255).toInt(), 0, 0, 0))
            }
            val dx = if (view.width < width) (width - view.width) / 2f else 0f
            val dy = if (view.height < height) (height - view.height) / 2f else 0f
            canvas.save()
            canvas.translate(dx, dy)
            view.draw(canvas)
            canvas.restore()
        }
        return bitmap
    }

    @Suppress("UNCHECKED_CAST")
    private fun rootViews(): List<View> {
        val global = Class.forName("android.view.WindowManagerGlobal")
        val instance = global.getMethod("getInstance").invoke(null)
        val views = global.getDeclaredField("mViews").apply { isAccessible = true }.get(instance) as List<View>
        return views.toList()
    }
}
