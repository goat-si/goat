package si.goat.mobile.core.ffi

import org.json.JSONArray
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.threads.agents.ComposerTriggerMenuLogic
import si.goat.mobile.features.threads.agents.MentionKind
import si.goat.mobile.features.threads.agents.SlashCommandContext
import si.goat.mobile.features.threads.agents.TriggerCandidate

/** The vectors of crates/goat2-client-core/tests/slash_ranking_golden.rs, against the Rust library or its stand-in. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SlashRankingVectorTest {
    private val menus: JSONArray = rankingFixture("slash-ranking.json").getJSONArray("menus")

    private fun JSONArray.ints() = List(length()) { getInt(it) }

    @Test
    fun theSlashMenuHasTheOrderOfTheSharedCore() {
        assertTrue(menus.length() > 20)
        for (case in menus.objects()) {
            val input = case.getJSONObject("input")
            val order = DirectSlashRankingUniFfi.rankSlashMenu(
                input.getString("query"),
                input.getJSONArray("commands").objects().map { RustSlashCommand(it.getString("name"), it.getString("description")) },
                input.getJSONArray("skills").objects().map(::skillInputOf),
                skillContextOf(input.optJSONObject("context")),
            )
            val expect = case.getJSONObject("expect")
            assertEquals(case.getString("name"), expect.getJSONArray("commands").ints(), order.commands)
            assertEquals(case.getString("name"), expect.getJSONArray("skills").ints(), order.skills.map { it.index })
        }
    }

    @Test
    fun theMenuShowsCommandsAndThenSkillsInThatOrder() {
        val skills = listOf("revb", "reva").map { TriggerCandidate("skill:$it", MentionKind.SKILL, it, insertText = "$$it ") }
        val rows = ComposerTriggerMenuLogic.slashCommands("rev", SlashCommandContext(atMessageStart = true), skills).flatMap { it.rows }
        assertEquals(listOf("/skill:reva", "/skill:revb"), rows.map { it.title })
        val word = ComposerTriggerMenuLogic.slashCommands("switch", SlashCommandContext(atMessageStart = true)).flatMap { it.rows }
        assertEquals("a word of a description finds the command", "/model", word.first().title)
    }
}
