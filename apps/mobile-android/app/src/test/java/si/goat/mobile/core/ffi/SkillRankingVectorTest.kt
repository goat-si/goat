package si.goat.mobile.core.ffi

import java.io.File
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

internal fun JSONArray?.objects(): List<JSONObject> = this?.let { list -> List(list.length()) { list.getJSONObject(it) } }.orEmpty()
internal fun JSONArray?.strings(): List<String> = this?.let { list -> List(list.length()) { list.getString(it) } }.orEmpty()

internal fun rankingFixture(name: String): JSONObject = generateSequence(File(".").absoluteFile) { it.parentFile }
    .map { File(it, "crates/goat2-client-core/tests/fixtures/$name") }.first { it.isFile }
    .let { JSONObject(it.readText()).getJSONObject("sections") }

private fun JSONObject.text(key: String): String? = if (isNull(key)) null else getString(key)
private fun JSONObject.flag(key: String): Boolean? = if (isNull(key)) null else getBoolean(key)

internal fun usageOf(rows: JSONArray?): List<RustMentionUsage> = rows.objects().map { row ->
    val at = row.getJSONArray("pickedAtMs")
    RustMentionUsage(row.getString("id"), List(at.length()) { at.getLong(it) })
}

internal fun skillInputOf(row: JSONObject) = RustSkillInput(
    name = row.getString("name"),
    displayName = row.text("displayName"),
    description = row.text("description").orEmpty(),
    aliases = row.optJSONArray("aliases").strings(),
    path = row.text("path").orEmpty(),
    scope = row.text("scope"),
    source = row.text("source"),
    harnessId = row.text("harnessId"),
    alsoIn = row.optJSONArray("alsoIn").strings(),
    alsoInHarnesses = row.optJSONArray("alsoInHarnesses").strings(),
    pluginName = row.text("pluginName"),
    providerDriver = row.text("providerDriver"),
    enabled = row.flag("enabled"),
    userInvocable = row.flag("userInvocable"),
)

internal fun skillContextOf(row: JSONObject?) =
    if (row == null) RustSkillContext() else RustSkillContext(row.text("providerDriver"), usageOf(row.optJSONArray("usage")), row.optLong("nowMs"))

/** The vectors of crates/goat2-client-core/tests/skill_ranking_golden.rs, against the Rust library or its stand-in. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SkillRankingVectorTest {
    private val sections = rankingFixture("skill-ranking.json")

    @Test
    fun theSkillMenusHaveTheZonesOfTheSharedCore() {
        val cases = sections.getJSONArray("menus").objects()
        assertTrue(cases.size > 20)
        for (case in cases) {
            val input = case.getJSONObject("input")
            val rows = DirectSkillRankingUniFfi.rankSkillMenu(
                input.getString("query"), input.getJSONArray("skills").objects().map(::skillInputOf), skillContextOf(input.getJSONObject("context")),
            )
            fun lines(zone: RustSkillZone) = rows.filter { it.zone == zone }
                .map { "${it.index} ${it.id} ${it.badge ?: it.source.name.lowercase()} +${it.alsoInCount}" }
            val expect = case.getJSONObject("expect")
            assertEquals(case.getString("name"), expect.getJSONArray("available").strings(), lines(RustSkillZone.AVAILABLE))
            assertEquals(case.getString("name"), expect.getJSONArray("other").strings(), lines(RustSkillZone.OTHER))
        }
    }

    @Test
    fun recentPicksHaveTheOrderOfTheSharedCore() {
        for (case in sections.getJSONArray("recents").objects()) {
            val input = case.getJSONObject("input")
            assertEquals(
                case.getString("name"), case.getJSONArray("expect").strings(),
                DirectSkillRankingUniFfi.rankRecentMentions(usageOf(input.getJSONArray("usage")), input.getLong("nowMs")),
            )
        }
        for (case in sections.getJSONArray("picks").objects()) {
            val input = case.getJSONObject("input")
            assertEquals(
                case.getString("name"), usageOf(case.getJSONArray("expect")),
                DirectSkillRankingUniFfi.recordMentionPick(usageOf(input.getJSONArray("usage")), input.getString("id"), input.getLong("nowMs")),
            )
        }
    }
}
