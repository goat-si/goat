package si.goat.mobile.core

import java.io.File
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.DirectSharedRuleUniFfi
import si.goat.mobile.core.ffi.RustApprovalScan
import si.goat.mobile.features.library.projects.ApproveQrClassification
import si.goat.mobile.features.library.projects.ApproveQrParser

/**
 * Replays vectors of crates/goat2-client-core/tests/fixtures, as the Rust tests do. With the Rust library in the build this checks the
 * bindings. Without it, it holds the stand-ins to the same answers.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SharedRuleVectorsTest {
    private val rust = DirectSharedRuleUniFfi

    private fun cases(file: String, section: String): List<JSONObject> =
        generateSequence(File(System.getProperty("user.dir") ?: ".").canonicalFile) { it.parentFile }
            .map { File(it, "crates/goat2-client-core/tests/fixtures/$file") }.first { it.isFile }
            .let { JSONObject(it.readText()).getJSONObject("sections").getJSONArray(section).objects() }

    private fun JSONArray.objects() = List(length(), ::getJSONObject)

    @Test
    fun rowsScoreAsInTheCore() {
        val cases = cases("composer-scoring.json", "scores")
        assertTrue(cases.size > 50)
        for (case in cases) {
            val input = case.getJSONObject("input")
            val score = rust.composerScore(
                input.getString("query"),
                input.getString("primary"),
                input.getJSONArray("aliases").let { aliases -> List(aliases.length(), aliases::getString) },
                input.getJSONArray("secondary").objects().map { it.getString("text") to it.getDouble("weight") },
            )
            if (case.isNull("expect")) assertNull(case.getString("name"), score)
            else assertEquals(case.getString("name"), case.getDouble("expect"), score ?: -1.0, 1e-6)
        }
    }

    @Test
    fun codesReadAsInTheCore() {
        val cases = cases("approval-qr.json", "scan")
        assertTrue(cases.size > 50)
        for (case in cases) {
            val input = case.getJSONObject("input")
            val answer = when (val scan = rust.approvalScan(input.getString("raw"), input.getLong("nowMs"))) {
                is RustApprovalScan.MeshJoin -> mapOf("scan" to "meshJoin", "id" to scan.requestId, "expSec" to scan.expSec)
                is RustApprovalScan.TempWeb -> mapOf("scan" to "tempWeb", "id" to scan.session, "expSec" to scan.expSec)
                is RustApprovalScan.Expired ->
                    mapOf("scan" to "expired", "target" to if (scan.isMeshJoin) "meshJoin" else "tempWeb", "expSec" to scan.expSec)
                is RustApprovalScan.Invalid -> mapOf("scan" to "invalid", "reason" to scan.reason)
                RustApprovalScan.NotApproval -> mapOf("scan" to "none")
            }
            val expected = case.getJSONObject("expect")
            val wanted = expected.keys().asSequence().associateWith { key -> expected.get(key).let { if (it is Int) it.toLong() else it } }
            assertEquals(case.getString("name"), wanted, answer)
        }
    }

    @Test
    fun outsideLinksAndWebOriginsAsInTheCore() {
        for (case in cases("approval-qr.json", "blockedLink")) {
            assertEquals(case.getString("name"), case.getBoolean("expect"), rust.isBlockedApprovalLink(case.getJSONObject("input").getString("raw")))
        }
        for (case in cases("approval-qr.json", "webOrigin")) {
            val input = case.getJSONObject("input")
            val refusal = rust.webOriginRefusal(input.getString("origin"), input.getBoolean("allowLoopback"))
            assertEquals(case.getString("name"), case.getBoolean("expect"), refusal == null)
        }
    }

    /** Where the core alone would answer something else than this app always did. */
    @Test
    fun aByteOrderMarkAndANegativeClock() {
        val input = cases("approval-qr.json", "scan").first().getJSONObject("input")
        val raw = input.getString("raw")
        val nowSec = input.getLong("nowMs") / 1000L
        assertTrue(ApproveQrParser.classify(raw, nowSec) is ApproveQrClassification.Valid)
        assertNull(ApproveQrParser.classify("\uFEFF$raw", nowSec))
        assertTrue(ApproveQrParser.classify("$raw\uFEFF", nowSec) is ApproveQrClassification.Invalid)
        assertTrue(ApproveQrParser.classify(raw, -1L) is ApproveQrClassification.Invalid)
        assertNull(ApproveQrParser.classify("goat2://pair?pen=abc\uFEFF", nowSec))
        assertNull(ApproveQrParser.classify("goat2://pair?pen=abc", -1L))
    }

    /** A keyboard that deletes half of an emoji leaves text that is not valid Unicode, and the bindings cannot pass it on. */
    @Test
    fun brokenTextMatchesNothingAndApprovesNothing() {
        val half = "/\uD83D"
        rust.composerScore(half, "review", listOf(half), listOf(half to 0.5))
        val code = approvalCode()
        assertTrue(rust.approvalScan(code + half, 0L).let { it !is RustApprovalScan.TempWeb && it !is RustApprovalScan.MeshJoin })
        assertTrue(ApproveQrParser.classify(code + half, 0L) !is ApproveQrClassification.Valid)
        rust.isBlockedApprovalLink(half)
        assertTrue(rust.webOriginRefusal("https://goat.ai$half", false) != null)
    }

    @Test
    fun aClockTooLargeForMillisecondsMakesACodeExpire() {
        for (nowSec in listOf(Long.MAX_VALUE / 1000 + 1, Long.MAX_VALUE)) {
            assertTrue("$nowSec", ApproveQrParser.classify(approvalCode(), nowSec) is ApproveQrClassification.Expired)
        }
    }

    private fun approvalCode() = cases("approval-qr.json", "scan")
        .first { it.optJSONObject("expect")?.optString("scan") == "tempWeb" }.getJSONObject("input").getString("raw")
}
