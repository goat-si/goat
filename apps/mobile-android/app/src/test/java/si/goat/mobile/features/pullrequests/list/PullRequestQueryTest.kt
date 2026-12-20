package si.goat.mobile.features.pullrequests.list

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.features.prs.data.PullRequestChecksFilter
import si.goat.mobile.features.prs.data.PullRequestDraftFilter
import si.goat.mobile.features.prs.data.PullRequestListFilters
import si.goat.mobile.features.prs.data.PullRequestReviewFilter
import si.goat.mobile.features.prs.list.PullRequestQuery

/**
 * Red-first unit tests for [PullRequestQuery] ported from
 * packages/goat2-client/src/shared/pullRequestQuery.test.ts and
 * packages/contracts/src/pullRequest.test.ts (resolvePullRequestAuthorFilter).
 */
class PullRequestQueryTest {

    @Test
    fun parsesLabelsNegationsDraftReviewChecksAndText() {
        val quoted = PullRequestQuery.parse("label:\"needs design\" -label:wip Fix the parser")
        assertEquals("Fix the parser", quoted.text)
        assertEquals(listOf(listOf("needs design")), quoted.filters.labels)
        assertEquals(listOf("wip"), quoted.filters.excludedLabels)

        val commaQuoted = PullRequestQuery.parse("label:\"needs design\",\"wip\"")
        assertEquals(listOf(listOf("needs design", "wip")), commaQuoted.filters.labels)

        val emptyComma = PullRequestQuery.parse("label:a,,b")
        assertEquals(listOf(listOf("a", "b")), emptyComma.filters.labels)

        val multiGroup = PullRequestQuery.parse("label:bug label:a,b")
        assertEquals(listOf(listOf("bug"), listOf("a", "b")), multiGroup.filters.labels)

        val quotedComma = PullRequestQuery.parse("label:\"needs,triage\",wip")
        assertEquals(listOf(listOf("needs,triage", "wip")), quotedComma.filters.labels)

        val excludedQuotedComma = PullRequestQuery.parse("-label:\"needs,triage\"")
        assertEquals(listOf("needs,triage"), excludedQuotedComma.filters.excludedLabels)
    }

    @Test
    fun parsesAuthorDraftReviewStatusQualifiersAndIgnoresGithubScopeTokens() {
        val full = PullRequestQuery.parse("author:octocat DRAFT:false review:changes_requested status:failure")
        assertEquals("", full.text)
        assertEquals("octocat", full.filters.author)
        assertEquals(PullRequestDraftFilter.HIDE, full.filters.draft)
        assertEquals(PullRequestReviewFilter.CHANGES_REQUESTED, full.filters.review)
        assertEquals(PullRequestChecksFilter.FAILING, full.filters.checks)

        val negatedDraft = PullRequestQuery.parse("-draft:true")
        assertEquals(PullRequestDraftFilter.HIDE, negatedDraft.filters.draft)

        val typePr = PullRequestQuery.parse("type:pr is:open bug")
        assertEquals(PullRequestQuery.parse("is:pr is:open bug"), typePr)
        assertEquals("bug", PullRequestQuery.parse("TYPE:PR bug").text)

        val conflictingAuthors = PullRequestQuery.parse("author:alice author:bob")
        assertNull(conflictingAuthors.filters.author)

        val sameMeAuthor = PullRequestQuery.parse("author:me author:@me")
        assertEquals("me", sameMeAuthor.filters.author)

        val namespaced = PullRequestQuery.parse("size:XXL vouch:trusted")
        assertEquals(listOf(listOf("size:XXL"), listOf("vouch:trusted")), namespaced.filters.labels)
    }

    @Test
    fun mergesMenuFiltersAndRewritesTypedQueryOnMenuChange() {
        val typed = PullRequestQuery.parse("draft:true review:approved fix").filters
        val menu = PullRequestListFilters(
            draft = PullRequestDraftFilter.HIDE,
            checks = PullRequestChecksFilter.PASSING,
        )
        val merged = PullRequestQuery.menuFilters(typed, menu)
        assertEquals(PullRequestDraftFilter.ONLY, merged.draft)
        assertEquals(PullRequestReviewFilter.APPROVED, merged.review)
        assertEquals(PullRequestChecksFilter.PASSING, merged.checks)

        val updated = PullRequestQuery.applyFilterChange(
            query = "draft:true review:approved fix",
            menuFilters = menu,
            next = merged.copy(draft = PullRequestDraftFilter.HIDE),
        )
        assertEquals("review:approved fix", updated.query)
        assertEquals(PullRequestDraftFilter.HIDE, updated.filters.draft)
        assertNull(updated.filters.review)
    }

    @Test
    fun resolvesMeAndAtMeAuthorFiltersAgainstViewer() {
        assertEquals("bilal", PullRequestQuery.resolveAuthorFilter("me", "bilal"))
        assertEquals("bilal", PullRequestQuery.resolveAuthorFilter(" @Me ", "bilal"))
        assertEquals("me", PullRequestQuery.resolveAuthorFilter("me", null))
        assertEquals("@me", PullRequestQuery.resolveAuthorFilter("@me", " "))
        assertEquals("ana", PullRequestQuery.resolveAuthorFilter(" ana ", "bilal"))
    }
}
