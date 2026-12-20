package si.goat.mobile.features.richcontent.markdown

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.core.media.HeldThreadRef
import si.goat.mobile.features.threads.board.encodeRemoteMachineThreadId

/**
 * Audit N10-201: thread links resolve as RN's `resolveMobileThreadLink` does. These are the cases of RN's
 * apps/mobile/src/lib/mobileThreadLinks.test.ts, one for one.
 */
class ThreadLinkResolverTest {
    private val env = "macbook"
    private val raw = "thr_38a707d8"
    private val cc03 = "node-cc-03"
    private val cc08 = "node-cc-08"
    private val coordinator = "thr_coordinator"
    private val onCc03 = encodeRemoteMachineThreadId(cc03, "thr_parent")

    private fun remote(nodeId: String, threadId: String = raw) = HeldThreadRef(env, encodeRemoteMachineThreadId(nodeId, threadId))
    private fun local(threadId: String) = HeldThreadRef(env, threadId)
    private fun thread(ref: HeldThreadRef, held: Boolean, node: String?) = ThreadLinkTarget.Thread(ref, held, node)

    private fun resolve(
        threadId: String = raw,
        contextThreadId: String? = coordinator,
        refs: List<HeldThreadRef>,
        place: ((String) -> ThreadLinkPlacement?)? = null,
    ) = resolveThreadLink(env, threadId, contextThreadId, refs, place)

    @Test
    fun aLinkToAThreadRelayedFromAnotherMachineOpensOnThatMachine() {
        assertEquals(thread(remote(cc03), true, cc03), resolve(refs = listOf(local(coordinator), remote(cc03))))
    }

    @Test
    fun aLinkInsideAThreadOnCc03OpensOnCc03() {
        assertEquals(
            thread(remote(cc03), true, cc03),
            resolve(contextThreadId = onCc03, refs = listOf(remote(cc08), remote(cc03), remote(cc03, "thr_parent"))),
        )
        assertEquals(thread(remote(cc03), false, cc03), resolve(contextThreadId = onCc03, refs = listOf(remote(cc03, "thr_parent"))))
    }

    @Test
    fun twoOtherMachinesHoldingTheIdIsAmbiguousUnlessATurnSettlesIt() {
        assertEquals(ThreadLinkTarget.Ambiguous, resolve(refs = listOf(remote(cc03), remote(cc08))))
        assertEquals(
            thread(remote(cc08), true, cc08),
            resolve(refs = listOf(remote(cc03), remote(cc08))) { id ->
                if (id == raw) ThreadLinkPlacement.Placed(encodeRemoteMachineThreadId(cc08, raw)) else null
            },
        )
    }

    @Test
    fun aThreadOfThisMachineComesFirst() {
        assertEquals(thread(local(raw), true, null), resolve(refs = listOf(remote(cc03), local(raw))))
    }

    @Test
    fun anUnheldThreadOpensWhereItsTurnPlacesIt() {
        assertEquals(
            thread(remote(cc03), false, cc03),
            resolve(refs = listOf(local(coordinator))) { ThreadLinkPlacement.Placed(encodeRemoteMachineThreadId(cc03, raw)) },
        )
        assertEquals(thread(local(raw), false, null), resolve(refs = emptyList()) { null })
    }

    @Test
    fun anUnsettledPlacementOpensNothingButAHeldThreadStillOpens() {
        assertEquals(ThreadLinkTarget.Unplaced, resolve(refs = emptyList()) { ThreadLinkPlacement.Unresolved })
        assertEquals(thread(remote(cc03), true, cc03), resolve(refs = listOf(remote(cc03))) { ThreadLinkPlacement.Unresolved })
    }

    @Test
    fun aMachineScopedLinkOpensAsWrittenAlsoPercentEscaped() {
        val scoped = encodeRemoteMachineThreadId(cc08, raw)
        for (refs in listOf(listOf(remote(cc08)), emptyList())) {
            assertEquals(thread(remote(cc08), refs.isNotEmpty(), cc08), resolve(threadId = scoped, contextThreadId = onCc03, refs = refs))
        }
        assertEquals(
            thread(remote(cc08), false, cc08),
            resolve(threadId = scoped.replaceFirst(":", "%3A"), contextThreadId = onCc03, refs = emptyList()),
        )
    }

    @Test
    fun aPercentEscapedIdMatchesOnAnotherMachine() {
        assertEquals(
            thread(remote(cc03, "thr space"), true, cc03),
            resolve(threadId = "thr%20space", contextThreadId = null, refs = listOf(remote(cc03, "thr space"))),
        )
    }

    @Test
    fun percentDecodingFollowsDecodeUriComponent() {
        assertEquals("thr space", percentDecodedThreadLinkId("thr%20space"))
        assertNull("no escapes", percentDecodedThreadLinkId("thr_1"))
        assertNull("bad escape", percentDecodedThreadLinkId("thr%2"))
        assertNull("not hex", percentDecodedThreadLinkId("thr%+1"))
        assertNull("not UTF-8", percentDecodedThreadLinkId("thr%FF"))
        assertEquals("thr+1", percentDecodedThreadLinkId("thr%2B1"))
    }
}
