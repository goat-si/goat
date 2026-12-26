package si.goat.mobile.features.threads

import org.json.JSONObject

data class CodeCellStep(val index: Int, val path: String, val status: String)

/** The call of a script that waits for a person (`request.opened` `codeCellApproval`, run_events.rs). */
data class CodeCellApproval(
    val blockedPath: String, val blockedStep: Int?, val blockedLine: Int?, val argsSummary: String?, val completedSteps: List<CodeCellStep>,
) {
    /** The computer cuts long arguments and says so at their end, as the web reads it (CodeCellApprovalContext.tsx). */
    val isArgumentsCut: Boolean get() = argsSummary?.trimEnd().orEmpty().let { it.endsWith("… (truncated)") || it.endsWith("... (truncated)") }
}

/** The blocked call of this request, which carries it itself or in its item. */
internal fun JSONObject.codeCellApproval(): CodeCellApproval? {
    val meta = optJSONObject("codeCellApproval") ?: optJSONObject("item")?.optJSONObject("codeCellApproval") ?: return null
    val steps = meta.optJSONArray("completedSteps")
    return CodeCellApproval(
        blockedPath = meta.text("blockedPath") ?: return null,
        blockedStep = meta.number("blockedStep"), blockedLine = meta.number("blockedLine"), argsSummary = meta.text("blockedArgsSummary"),
        completedSteps = (0 until (steps?.length() ?: 0)).mapNotNull { at ->
            val step = steps?.optJSONObject(at) ?: return@mapNotNull null
            CodeCellStep(step.number("stepIndex") ?: at, step.text("path") ?: return@mapNotNull null, step.text("status").orEmpty())
        },
    )
}

private fun JSONObject.text(key: String): String? = if (isNull(key)) null else optString(key, "").trim().ifEmpty { null }
private fun JSONObject.number(key: String): Int? = if (isNull(key) || !has(key)) null else optInt(key)
