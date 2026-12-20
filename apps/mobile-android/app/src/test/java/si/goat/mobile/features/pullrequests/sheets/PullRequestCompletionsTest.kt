package si.goat.mobile.features.pullrequests.sheets

import si.goat.mobile.features.pullrequests.previewClientWithOfflineMachine
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestActor
import si.goat.mobile.features.prs.data.PullRequestFilterOptionKind
import si.goat.mobile.features.prs.data.PullRequestFilterOptions
import si.goat.mobile.features.prs.data.PullRequestFilterOptionsInput
import si.goat.mobile.features.prs.sheets.PullRequestMentionTrigger
import si.goat.mobile.features.prs.sheets.PullRequestMentionsStateHolder
import si.goat.mobile.features.prs.sheets.detectPullRequestMentionTrigger
import si.goat.mobile.features.prs.sheets.insertPullRequestMention
import si.goat.mobile.features.prs.sheets.narrowPullRequestMentions

@OptIn(ExperimentalCoroutinesApi::class)
class PullRequestCompletionsTest {

    @Test
    fun detectsMentionTriggerOnlyWhenSupportedAndAtTokenEnd() {
        assertNull(detectPullRequestMentionTrigger("hi @mi", 6, mentionsSupported = false))
        assertEquals(
            PullRequestMentionTrigger(query = "mi", rangeStart = 3, rangeEnd = 6),
            detectPullRequestMentionTrigger("hi @mi", 6, mentionsSupported = true),
        )
        assertEquals(
            PullRequestMentionTrigger(query = "", rangeStart = 0, rangeEnd = 1),
            detectPullRequestMentionTrigger("@", 1, mentionsSupported = true),
        )
        assertNull(detectPullRequestMentionTrigger("email@domain", 12, mentionsSupported = true))
        assertNull(detectPullRequestMentionTrigger("hi @mina", 5, mentionsSupported = true))
        assertEquals(
            PullRequestMentionTrigger(query = "mi", rangeStart = 3, rangeEnd = 6),
            detectPullRequestMentionTrigger("hi @mi there", 6, mentionsSupported = true),
        )
    }

    @Test
    fun insertsMentionAndAdvancesCursorPastTrailingSpace() {
        val withoutSpace = detectPullRequestMentionTrigger("cc @mi", 6, mentionsSupported = true)!!
        assertEquals("cc @mina " to 9, insertPullRequestMention("cc @mi", withoutSpace, "mina"))

        val withSpace = detectPullRequestMentionTrigger("cc @mi please", 6, mentionsSupported = true)!!
        assertEquals("cc @mina please" to 9, insertPullRequestMention("cc @mi please", withSpace, "mina"))
    }

    @Test
    fun narrowsActorsByLoginOrNameAndCapsAtSix() {
        val actors = (1..8).map { PullRequestActor(login = "dev$it", name = "Developer $it") } +
            PullRequestActor(login = "mina", name = "Mina Choi")
        assertEquals(6, narrowPullRequestMentions(actors, "dev", 6).size)
        assertEquals(listOf("mina"), narrowPullRequestMentions(actors, "choi", 6).map { it.login })
    }

    @Test
    fun stateHolderDebouncesAuthorQueriesAndHonorsFailureAndTruncation() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val calls = mutableListOf<PullRequestFilterOptionsInput>()
        val delegate = previewClientWithOfflineMachine()
        val client = object : GoatCoreClient by delegate {
            override suspend fun loadPullRequestFilterOptions(
                environmentId: String,
                input: PullRequestFilterOptionsInput,
            ): CoreValueResult<PullRequestFilterOptions> {
                calls += input
                return CoreValueResult.Success(
                    PullRequestFilterOptions(
                        labels = emptyList(),
                        authors = listOf(
                            PullRequestActor("mina", "Mina Choi"),
                            PullRequestActor("leo", "Leo Martin"),
                        ),
                        truncated = true,
                    ),
                )
            }
        }
        val holder = PullRequestMentionsStateHolder(
            coreClient = client,
            environmentId = "host-mac-lan",
            projectId = "proj-goat",
            repository = "goat-si/goat",
            host = null,
            scope = backgroundScope,
            dispatcher = dispatcher,
        )

        holder.update(
            text = "ping @mi",
            cursor = 8,
            mentionsSupported = true,
            changeRequestUrl = "https://github.com/goat-si/goat/pull/6537",
        )
        runCurrent()
        assertTrue(holder.uiState.value.active)
        assertTrue(holder.uiState.value.isLoading)

        advanceTimeBy(250)
        runCurrent()
        assertFalse(holder.uiState.value.isLoading)
        assertTrue(holder.uiState.value.incomplete)
        assertEquals(listOf("mina"), holder.uiState.value.candidates.map { it.login })
        assertEquals(PullRequestFilterOptionKind.AUTHORS, calls.last().kind)
        assertEquals("github.com", calls.last().host)
        assertEquals("mi", calls.last().query)

        val inserted = holder.select(holder.uiState.value.candidates.first())
        assertEquals("ping @mina " to 11, inserted)
        assertFalse(holder.uiState.value.active)
    }
}
