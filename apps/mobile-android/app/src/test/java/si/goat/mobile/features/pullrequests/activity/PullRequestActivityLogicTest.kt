package si.goat.mobile.features.pullrequests.activity

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.prs.data.PullRequestActivity
import si.goat.mobile.features.prs.data.PullRequestActor
import si.goat.mobile.features.prs.data.PullRequestComment
import si.goat.mobile.features.prs.data.PullRequestCommentKind
import si.goat.mobile.features.prs.data.PullRequestCommit
import si.goat.mobile.features.prs.data.PullRequestDiffSide
import si.goat.mobile.features.prs.data.PullRequestReaction
import si.goat.mobile.features.prs.data.PullRequestReactionContent
import si.goat.mobile.features.prs.data.PullRequestReviewThread
import si.goat.mobile.features.prs.data.PullRequestThreadComment
import si.goat.mobile.features.prs.activity.ActivityFilter
import si.goat.mobile.features.prs.activity.ActivityFilterKind
import si.goat.mobile.features.prs.activity.DEFAULT_ACTIVITY_FILTER
import si.goat.mobile.features.prs.activity.PendingPullRequestReaction
import si.goat.mobile.features.prs.activity.TimelineRowItem
import si.goat.mobile.features.prs.activity.applyPendingPullRequestReactions
import si.goat.mobile.features.prs.activity.buildTimelineRows
import si.goat.mobile.features.prs.activity.collapsedTimelineCommentMarkdown
import si.goat.mobile.features.prs.activity.discussionCommentCountLabel
import si.goat.mobile.features.prs.activity.filterPullRequestActivity
import si.goat.mobile.features.prs.activity.isLongTimelineComment
import si.goat.mobile.features.prs.activity.pullRequestReactionTooltip
import si.goat.mobile.features.prs.activity.pullRequestReactionsSignature

class PullRequestActivityLogicTest {
    private val human = PullRequestActor(login = "reader", name = null, avatarUrl = null, isBot = false)
    private val bot = PullRequestActor(login = "reviewer[bot]", name = null, avatarUrl = null, isBot = true)

    private fun comment(
        id: String,
        author: PullRequestActor? = human,
        reviewState: String? = null,
        createdAt: String = "2026-10-11T00:00:00Z",
        kind: PullRequestCommentKind = PullRequestCommentKind.ISSUE_COMMENT,
    ) = PullRequestComment(
        id = id,
        kind = kind,
        author = author,
        body = "A comment",
        createdAt = createdAt,
        url = null,
        path = null,
        reviewState = reviewState,
    )

    private fun threadComment(
        id: String,
        author: PullRequestActor? = human,
        createdAt: String = "2026-10-11T00:00:00Z",
    ) = PullRequestThreadComment(
        id = id,
        author = author,
        body = "A reply",
        createdAt = createdAt,
        url = null,
    )

    private val baseActivity = PullRequestActivity(
        comments = listOf(
            comment("human", createdAt = "2026-10-11T01:00:00Z"),
            comment("bot", author = bot, createdAt = "2026-10-11T02:00:00Z"),
            comment("dismissed", author = human, reviewState = "DISMISSED", createdAt = "2026-10-11T03:00:00Z"),
            comment("reply", createdAt = "2026-10-11T04:00:00Z"),
        ),
        commentCount = 4,
        commentsTruncated = false,
        commits = listOf(
            PullRequestCommit("abcdef1234", "A change", "2026-10-11T05:00:00Z"),
        ),
        reviewThreads = listOf(
            PullRequestReviewThread(
                id = "thread",
                path = "file.ts",
                line = 1,
                side = PullRequestDiffSide.RIGHT,
                isResolved = true,
                isOutdated = false,
                comments = listOf(threadComment("reply", createdAt = "2026-10-11T04:00:00Z")),
            ),
        ),
    )

    @Test
    fun keepsPartiallyLoadedBotDiscussionsVisible() {
        val thread = baseActivity.reviewThreads.first().copy(
            isResolved = false,
            comments = listOf(threadComment("bot-reply", author = bot)),
        )
        val withHigherCount = filterPullRequestActivity(
            baseActivity.copy(reviewThreads = listOf(thread.copy(commentCount = 2))),
            DEFAULT_ACTIVITY_FILTER,
        )
        assertEquals(1, withHigherCount.activity.reviewThreads.size)

        val withNextCursor = filterPullRequestActivity(
            baseActivity.copy(reviewThreads = listOf(thread.copy(nextCommentsCursor = "next"))),
            DEFAULT_ACTIVITY_FILTER,
        )
        assertEquals(1, withNextCursor.activity.reviewThreads.size)

        val completeBotOnly = filterPullRequestActivity(
            baseActivity.copy(reviewThreads = listOf(thread)),
            DEFAULT_ACTIVITY_FILTER,
        )
        assertEquals(emptyList<PullRequestReviewThread>(), completeBotOnly.activity.reviewThreads)
    }

    @Test
    fun keepsBotReviewVerdictsWhenBotsAreHidden() {
        val result = filterPullRequestActivity(
            baseActivity.copy(
                comments = listOf(
                    comment("approved", author = bot, reviewState = "APPROVED"),
                    comment("changes", author = bot, reviewState = "CHANGES_REQUESTED"),
                    comment("commented", author = bot, reviewState = "COMMENTED"),
                ),
            ),
            DEFAULT_ACTIVITY_FILTER,
        )
        assertEquals(listOf("approved", "changes"), result.activity.comments.map { it.id })
    }

    @Test
    fun countsHiddenEventsAcrossCommentsThreadsAndCommits() {
        val defaultResult = filterPullRequestActivity(baseActivity, DEFAULT_ACTIVITY_FILTER)
        // Total unique events: human, bot, dismissed, thread (reply is deduplicated), commit = 5
        // Visible by default: human, commit = 2 -> hidden = 3
        assertEquals(3, defaultResult.hiddenCount)
        assertEquals(listOf("human"), defaultResult.activity.comments.map { it.id })
        assertEquals(1, defaultResult.activity.commits.size)
        assertTrue(defaultResult.activity.reviewThreads.isEmpty())

        val commitsOnly = filterPullRequestActivity(
            baseActivity,
            DEFAULT_ACTIVITY_FILTER.copy(kind = ActivityFilterKind.COMMITS),
        )
        assertEquals(4, commitsOnly.hiddenCount)
        assertTrue(commitsOnly.activity.comments.isEmpty())
        assertEquals(1, commitsOnly.activity.commits.size)
    }

    @Test
    fun timelineOrderPutsNewestFirstAndKeepsTruncatedNoticeLast() {
        val activity = baseActivity.copy(commentsTruncated = true)
        val rows = buildTimelineRows(
            activity,
            ActivityFilter(kind = ActivityFilterKind.ALL, bots = true, resolved = true, newestFirst = true),
        )
        assertEquals(
            listOf("commit:abcdef1234", "discussion:thread", "comment:dismissed", "comment:bot", "comment:human", "truncated"),
            rows.map { it.key },
        )

        val oldest = buildTimelineRows(
            activity,
            ActivityFilter(kind = ActivityFilterKind.ALL, bots = true, resolved = true, newestFirst = false),
        )
        assertEquals(
            listOf("comment:human", "comment:bot", "comment:dismissed", "discussion:thread", "commit:abcdef1234", "truncated"),
            oldest.map { it.key },
        )
    }

    @Test
    fun collapsedTimelineCommentAvoidsSplittingSurrogatePair() {
        val prefix = "a".repeat(1199)
        val emoji = "\uD83D\uDE80" // 2 UTF-16 code units: indices 1199 and 1200
        val body = prefix + emoji + "tail"
        val collapsed = collapsedTimelineCommentMarkdown(body)
        assertEquals(1199, collapsed.length)
        assertFalse(Character.isHighSurrogate(collapsed.last()))
    }

    @Test
    fun longTimelineCommentMatchesLengthAndLineThresholds() {
        assertFalse(isLongTimelineComment("a".repeat(450)))
        assertTrue(isLongTimelineComment("a".repeat(451)))
        assertFalse(isLongTimelineComment((1..8).joinToString("\n") { "line $it" }))
        assertTrue(isLongTimelineComment((1..9).joinToString("\n") { "line $it" }))
    }

    @Test
    fun discussionCommentCountPluralizesCorrectly() {
        assertEquals("1 comment", discussionCommentCountLabel(1))
        assertEquals("0 comments", discussionCommentCountLabel(0))
        assertEquals("3 comments", discussionCommentCountLabel(3))
    }

    @Test
    fun reactionTooltipsAndPendingOverlaysMatchSharedContract() {
        val oneYou = PullRequestReaction(PullRequestReactionContent.THUMBS_UP, 1, emptyList(), true)
        assertEquals("You reacted with thumbs up emoji", pullRequestReactionTooltip(oneYou))

        val twoActors = PullRequestReaction(PullRequestReactionContent.HEART, 2, listOf("mina", "leo"), false)
        assertEquals("mina and leo reacted with heart emoji", pullRequestReactionTooltip(twoActors))

        val manyWithViewer = PullRequestReaction(
            PullRequestReactionContent.ROCKET,
            5,
            listOf("mina", "leo", "sam", "kai"),
            true,
        )
        assertEquals(
            "You, mina, leo, and 2 others reacted with rocket emoji",
            pullRequestReactionTooltip(manyWithViewer),
        )

        val unnamedOnly = PullRequestReaction(PullRequestReactionContent.EYES, 2, emptyList(), false)
        assertEquals("2 people reacted with eyes emoji", pullRequestReactionTooltip(unnamedOnly))

        val base = listOf(
            PullRequestReaction(PullRequestReactionContent.ROCKET, 1, listOf("mina"), false),
            PullRequestReaction(PullRequestReactionContent.THUMBS_UP, 1, emptyList(), true),
        )
        val applied = applyPendingPullRequestReactions(
            base,
            mapOf(
                PullRequestReactionContent.THUMBS_UP to PendingPullRequestReaction(false),
                PullRequestReactionContent.HOORAY to PendingPullRequestReaction(true),
                PullRequestReactionContent.ROCKET to PendingPullRequestReaction(true),
            ),
        )
        // Ordered by PULL_REQUEST_REACTION_ORDER: HOORAY before ROCKET; THUMBS_UP removed (count -> 0)
        assertEquals(
            listOf(PullRequestReactionContent.HOORAY, PullRequestReactionContent.ROCKET),
            applied.map { it.content },
        )
        assertEquals(1, applied[0].count)
        assertTrue(applied[0].viewerHasReacted)
        assertEquals(2, applied[1].count)
        assertTrue(applied[1].viewerHasReacted)
    }

    @Test
    fun reactionSignatureChangesWhenCountsOrViewerStateChange() {
        val a = listOf(PullRequestReaction(PullRequestReactionContent.THUMBS_UP, 1, emptyList(), false))
        val b = listOf(PullRequestReaction(PullRequestReactionContent.THUMBS_UP, 1, emptyList(), true))
        val c = listOf(PullRequestReaction(PullRequestReactionContent.THUMBS_UP, 2, listOf("mina"), true))
        assertEquals("thumbs-up:1:0", pullRequestReactionsSignature(a))
        assertEquals("thumbs-up:1:1", pullRequestReactionsSignature(b))
        assertEquals("thumbs-up:2:1", pullRequestReactionsSignature(c))
    }

    @Test
    fun filtersOverviewThreadsAndCommentsOnlyMode() {
        val overviewThread = PullRequestReviewThread(
            id = "overview-1",
            path = null,
            line = null,
            side = PullRequestDiffSide.RIGHT,
            isResolved = false,
            isOutdated = false,
            comments = listOf(threadComment("ov-reply", createdAt = "2026-10-11T06:00:00Z")),
        )
        val activity = baseActivity.copy(overviewThreads = listOf(overviewThread))
        val commentsOnly = filterPullRequestActivity(
            activity,
            DEFAULT_ACTIVITY_FILTER.copy(kind = ActivityFilterKind.COMMENTS),
        )
        assertTrue(commentsOnly.activity.commits.isEmpty())
        assertEquals(listOf("overview-1"), commentsOnly.activity.overviewThreads.map { it.id })

        val emptyRows = buildTimelineRows(
            baseActivity.copy(comments = emptyList(), reviewThreads = emptyList(), commits = emptyList()),
            DEFAULT_ACTIVITY_FILTER,
        )
        assertEquals(listOf(TimelineRowItem.Empty), emptyRows)
    }

    @Test
    fun reactionTooltipsHandleSingleUnnamedPersonAndSingleOther() {
        val oneUnnamed = PullRequestReaction(PullRequestReactionContent.CONFUSED, 1, emptyList(), false)
        assertEquals("1 person reacted with confused emoji", pullRequestReactionTooltip(oneUnnamed))

        val threePlusOne = PullRequestReaction(
            PullRequestReactionContent.LAUGH,
            4,
            listOf("a", "b", "c", "d"),
            false,
        )
        assertEquals("a, b, c, and 1 other reacted with laugh emoji", pullRequestReactionTooltip(threePlusOne))
    }
}
