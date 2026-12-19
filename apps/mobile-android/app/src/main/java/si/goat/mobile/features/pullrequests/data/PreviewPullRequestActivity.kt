package si.goat.mobile.features.pullrequests.data

import si.goat.mobile.features.pullrequests.data.PreviewPullRequestFixtures as Fx

/** Demo activity, guide and thread links for [PreviewPullRequestCalls]. Preview builds and tests only. */
internal object PreviewPullRequestActivity {
    private const val NOW = "2026-12-19T01:00:00Z"
    private val viewer = PullRequestActor(Fx.VIEWER, "Jun Park")

    fun initial(entry: PullRequestListEntry): PullRequestActivity {
        val author = entry.author
        val reviewer = PullRequestActor("leo", "Leo Martin")
        val comments = listOf(
            PullRequestComment(
                id = "c-${entry.number}-1",
                kind = PullRequestCommentKind.ISSUE_COMMENT,
                author = reviewer,
                body = "Could the word diff skip whitespace-only changes?",
                createdAt = "2026-12-18T10:12:00Z",
                url = entry.url + "#issuecomment-1",
                path = null,
                reviewState = null,
                reactions = listOf(PullRequestReaction(PullRequestReactionContent.THUMBS_UP, 2, listOf("mina", "leo"), false)),
                canEdit = false,
            ),
            PullRequestComment(
                id = "c-${entry.number}-2",
                kind = PullRequestCommentKind.REVIEW,
                author = reviewer,
                body = "Looks good once the empty-text case is covered.",
                createdAt = "2026-12-18T12:40:00Z",
                url = entry.url + "#pullrequestreview-2",
                path = null,
                reviewState = "COMMENTED",
            ),
        )
        val thread = PullRequestReviewThread(
            id = "thread-${entry.number}-1",
            path = "app/src/main/java/si/goat/mobile/review/ReviewWordDiff.kt",
            line = 13,
            side = PullRequestDiffSide.RIGHT,
            isResolved = false,
            isOutdated = false,
            comments = listOf(
                PullRequestThreadComment(
                    id = "tc-${entry.number}-1",
                    author = reviewer,
                    body = "This drops the prefix ranges. Is that intended?",
                    createdAt = "2026-12-18T12:38:00Z",
                    url = entry.url + "#discussion_r1",
                    diffHunk = "@@ -10,7 +10,9 @@ object ReviewWordDiff {",
                    originalLine = 13,
                ),
                PullRequestThreadComment(
                    id = "tc-${entry.number}-2",
                    author = author,
                    body = "Yes, ranges before the common prefix never change.",
                    createdAt = "2026-12-18T13:05:00Z",
                    url = entry.url + "#discussion_r2",
                ),
            ),
            commentCount = 2,
        )
        val commits = listOf(
            PullRequestCommit("1f2e3d4c", "feat: unified diff parser", "2026-12-17T16:00:00Z", 820, 40, listOfNotNull(author)),
            PullRequestCommit("5a6b7c8d", "fix: word diff for empty text", "2026-12-18T13:10:00Z", 12, 3, listOfNotNull(author)),
        )
        return PullRequestActivity(
            comments = comments,
            commentCount = comments.size,
            commentsTruncated = false,
            reviewThreads = listOf(thread),
            commits = commits,
            reactions = listOf(PullRequestReaction(PullRequestReactionContent.ROCKET, 1, listOf("mina"), false)),
            author = author,
        )
    }

    fun withComment(activity: PullRequestActivity, id: String, body: String): PullRequestActivity {
        val comment = PullRequestComment(
            id = id,
            kind = PullRequestCommentKind.ISSUE_COMMENT,
            author = viewer,
            body = body,
            createdAt = NOW,
            url = null,
            path = null,
            reviewState = null,
            canEdit = true,
        )
        return activity.copy(comments = activity.comments + comment, commentCount = activity.commentCount + 1)
    }

    fun editComment(activity: PullRequestActivity, commentId: String, body: String): PullRequestActivity = activity.copy(
        comments = activity.comments.map { if (it.id == commentId) it.copy(body = body, editedAt = NOW) else it },
        reviewThreads = activity.reviewThreads.map { thread ->
            thread.copy(comments = thread.comments.map { if (it.id == commentId) it.copy(body = body, editedAt = NOW) else it })
        },
    )

    fun withReview(activity: PullRequestActivity, id: String, input: PullRequestSubmitReviewInput): PullRequestActivity {
        val state = when (input.verdict) {
            PullRequestReviewVerdict.APPROVE -> "APPROVED"
            PullRequestReviewVerdict.REQUEST_CHANGES -> "CHANGES_REQUESTED"
            PullRequestReviewVerdict.COMMENT -> "COMMENTED"
        }
        val review = PullRequestComment(id, PullRequestCommentKind.REVIEW, viewer, input.body, NOW, null, null, state, canEdit = false)
        val threads = input.comments.mapIndexed { index, draft ->
            val (line, side) = when (val position = draft.position) {
                is PullRequestReviewPosition.Added -> position.newLine to PullRequestDiffSide.RIGHT
                is PullRequestReviewPosition.Deleted -> position.oldLine to PullRequestDiffSide.LEFT
                is PullRequestReviewPosition.Context -> position.newLine to position.side
            }
            PullRequestReviewThread(
                id = "${id}-thread-${index}",
                path = draft.path,
                line = line,
                side = side,
                isResolved = false,
                isOutdated = false,
                comments = listOf(PullRequestThreadComment("${id}-c-${index}", viewer, draft.body, NOW, null, canEdit = true)),
                commentCount = 1,
            )
        }
        return activity.copy(
            comments = activity.comments + review,
            commentCount = activity.commentCount + 1,
            reviewThreads = activity.reviewThreads + threads,
        )
    }

    fun withReply(activity: PullRequestActivity, threadId: String, id: String, body: String): PullRequestActivity = activity.copy(
        reviewThreads = activity.reviewThreads.map { thread ->
            if (thread.id != threadId) {
                thread
            } else {
                val reply = PullRequestThreadComment(id, viewer, body, NOW, null, canEdit = true)
                thread.copy(comments = thread.comments + reply, commentCount = (thread.commentCount ?: thread.comments.size) + 1)
            }
        },
    )

    fun withReaction(activity: PullRequestActivity, input: PullRequestReactionInput): PullRequestActivity {
        fun toggle(reactions: List<PullRequestReaction>): List<PullRequestReaction> {
            val existing = reactions.firstOrNull { it.content == input.content }
            val others = reactions.filter { it.content != input.content }
            return when {
                input.reacted && existing == null -> others + PullRequestReaction(input.content, 1, emptyList(), true)
                input.reacted && existing != null && !existing.viewerHasReacted ->
                    others + existing.copy(count = existing.count + 1, viewerHasReacted = true)
                !input.reacted && existing != null && existing.viewerHasReacted ->
                    if (existing.count <= 1) others else others + existing.copy(count = existing.count - 1, viewerHasReacted = false)
                else -> reactions
            }.sortedBy { it.content.ordinal }
        }
        val subject = input.subjectId ?: return activity.copy(reactions = toggle(activity.reactions))
        return activity.copy(
            comments = activity.comments.map { if (it.id == subject) it.copy(reactions = toggle(it.reactions)) else it },
            reviewThreads = activity.reviewThreads.map { thread ->
                thread.copy(comments = thread.comments.map { if (it.id == subject) it.copy(reactions = toggle(it.reactions)) else it })
            },
        )
    }

    fun guide(entry: PullRequestListEntry, headSha: String): PullRequestReviewGuideResult {
        if (entry.number != 6537) return PullRequestReviewGuideResult(guide = null, run = null, currentHeadSha = headSha)
        val path = "app/src/main/java/si/goat/mobile/review/ReviewWordDiff.kt"
        val stops = listOf(
            PullRequestReviewGuideStop(
                title = "Word diff ranges",
                summary = "The word diff now ignores empty old text and returns token ranges after the common prefix.",
                attention = PullRequestReviewGuideStop.Attention(
                    PullRequestReviewGuideAttentionKind.CONTRACT,
                    "Callers that expected one range now get one per token.",
                ),
                excerpts = listOf(PullRequestReviewGuideExcerpt(path, "new", 11, 15, "The new early return and token filter.")),
                files = listOf(PullRequestReviewGuideFile(path, "Range calculation")),
                notes = listOf(PullRequestReviewGuideNote(path, 13, "Tokenizer", "Splits on word boundaries.")),
                questions = listOf("Should whitespace-only changes produce ranges?"),
            ),
            PullRequestReviewGuideStop(
                title = "Tests",
                summary = "One new test covers empty old text.",
                attention = null,
                excerpts = emptyList(),
                files = listOf(PullRequestReviewGuideFile("app/src/test/java/si/goat/mobile/review/ReviewWordDiffTest.kt")),
                notes = emptyList(),
                questions = emptyList(),
            ),
        )
        return PullRequestReviewGuideResult(
            guide = PullRequestReviewGuide(headSha, "2026-12-18T23:00:00Z", "Claude Sonnet 4", stops),
            run = null,
            currentHeadSha = headSha,
        )
    }

    fun link(entry: PullRequestListEntry, source: ThreadPullRequestLinkSource, watching: Boolean = false) = ThreadPullRequestLink(
        url = entry.url,
        provider = entry.provider,
        repository = entry.repository,
        number = entry.number,
        projectId = entry.projectId,
        source = source,
        watching = watching,
        snapshot = ThreadPullRequestSnapshot(
            title = entry.title,
            state = entry.state,
            isDraft = entry.isDraft,
            author = entry.author,
            additions = entry.additions,
            deletions = entry.deletions,
            updatedAt = entry.updatedAt,
            checksState = entry.checksState,
            reviewDecision = entry.reviewDecision,
            mergeability = entry.mergeability,
        ),
    )

    fun threadLinks(entries: List<PullRequestListEntry>): List<ThreadPullRequestLink> = listOfNotNull(
        entries.firstOrNull { it.number == 6537 }?.let { link(it, ThreadPullRequestLinkSource.DETECTED, watching = true) },
        entries.firstOrNull { it.number == 6520 }?.let { link(it, ThreadPullRequestLinkSource.MANUAL) },
    )
}
