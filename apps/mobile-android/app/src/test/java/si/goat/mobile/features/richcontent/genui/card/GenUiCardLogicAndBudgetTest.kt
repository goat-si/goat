package si.goat.mobile.features.richcontent.genui.card

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.richcontent.genui.GenUiCardSpec
import si.goat.mobile.features.richcontent.genui.GenUiIntent
import si.goat.mobile.features.richcontent.genui.GenUiNode
import si.goat.mobile.features.richcontent.genui.GenUiParseResult
import si.goat.mobile.features.richcontent.genui.GenUiStateValue
import si.goat.mobile.features.richcontent.genui.parseGenUiCard
import si.goat.mobile.features.richcontent.livehtml.GENUI_MESSAGE_BUDGET
import si.goat.mobile.features.richcontent.livehtml.GenUiBudget
import si.goat.mobile.features.richcontent.livehtml.MAX_GENUI_SOURCE_BYTES_PER_MESSAGE
import si.goat.mobile.features.richcontent.livehtml.splitLiveVisualBlocks

/**
 * Pure-Kotlin unit tests for GenUI card presentation logic and per-message GenUI budget
 * enforcement across `<details>` folds (porting RN `assistantMarkdownGenUi.test.ts` plus
 * grid clamping, slider stepping, intent gating, and UTF-8 byte budget edge cases).
 */
class GenUiCardLogicAndBudgetTest {

    private val englishCopy = GenUiCardCopy(
        streamingLabel = "Preparing",
        dismissedLabel = "Dismissed",
        restoreLabel = "Restore",
        dismissLabel = "Dismiss",
        copiedLabel = "Copied",
        copyLabel = "Copy",
        resetLabel = "Reset",
        expandLabel = "Show",
        collapseLabel = "Hide",
    )

    private fun cardFence(id: String, bodyText: String = "x", lang: String = "genui"): String =
        "```$lang\n{\"version\":1,\"cardId\":\"$id\",\"root\":{\"type\":\"text\",\"id\":\"t\",\"text\":\"$bodyText\"}}\n```\n"

    // --- RN assistantMarkdownGenUi.test.ts parity ---

    @Test
    fun givesFoldAfterEightTopLevelCardsNoRoom() {
        val eight = { from: Int -> (0 until 8).joinToString("\n") { n -> cardFence("c${from + n}") } }
        val markdown = eight(0) + "\n<details>\n<summary>More</summary>\n\n" + eight(8) + "\n</details>\n"

        val plan = planAssistantMarkdownGenUiBudget(markdown, streaming = false, initialBudget = GENUI_MESSAGE_BUDGET)
        assertEquals(0, plan.remaining.cards)
        assertEquals(8, plan.budgetedFenceOffsets.size)

        val foldStart = markdown.indexOf("<details>")
        assertTrue(
            "All 8 budgeted cards must come before the details fold",
            plan.budgetedFenceOffsets.all { it < foldStart },
        )
        assertEquals(0, spendAssistantMarkdownGenUi(markdown, streaming = false, budget = GENUI_MESSAGE_BUDGET).cards)
        assertTrue(
            splitLiveVisualBlocks(eight(0), streaming = false, budget = NO_GENUI_BUDGET)
                .none { it is si.goat.mobile.features.richcontent.livehtml.LiveVisualBlockSegment.GenUi },
        )
    }

    @Test
    fun boundsCountingThroughHostileFoldNestingWithoutThrowingAndKeepsCap() {
        val depth = 3_200
        val nested = "<details>\n<summary>x</summary>\n\n".repeat(depth) +
            "deep" +
            "\n</details>\n".repeat(depth) +
            "\nafter"

        val plan = planAssistantMarkdownGenUiBudget(nested, streaming = false, initialBudget = GENUI_MESSAGE_BUDGET)
        assertTrue(MAX_GENUI_FOLD_DEPTH < depth)
        assertEquals(NO_GENUI_BUDGET, plan.remaining)
    }

    @Test
    fun depthEightFoldStillCountsSpendWhileDepthNineStopsCountingAfterIt() {
        // 8 nested folds (outermost at depth 0 .. innermost at depth 7):
        // innermost fold body runs at depth 8, has no nested fold, so its 1 card is counted and 7 remain after.
        val depth8 = "<details>\n<summary>d</summary>\n\n".repeat(8) +
            cardFence("inside8") +
            "\n</details>\n".repeat(8) +
            "\n" + cardFence("after8")
        val plan8 = planAssistantMarkdownGenUiBudget(depth8, streaming = false, initialBudget = GENUI_MESSAGE_BUDGET)
        assertEquals(6, plan8.remaining.cards)
        assertEquals(2, plan8.budgetedFenceOffsets.size)
        assertTrue(depth8.indexOf("```genui") in plan8.budgetedFenceOffsets)
        assertTrue(depth8.lastIndexOf("```genui") in plan8.budgetedFenceOffsets)

        // 9 nested folds: the 9th fold is encountered at depth 8 (>= MAX_GENUI_FOLD_DEPTH).
        // The 9th fold keeps what was left, and everything AFTER it gets zero budget.
        val depth9 = "<details>\n<summary>d</summary>\n\n".repeat(9) +
            cardFence("inside9") +
            "\n</details>\n".repeat(9) +
            "\n" + cardFence("after9")
        val plan9 = planAssistantMarkdownGenUiBudget(depth9, streaming = false, initialBudget = GENUI_MESSAGE_BUDGET)
        assertEquals(NO_GENUI_BUDGET, plan9.remaining)
        val after9Offset = depth9.lastIndexOf("```genui")
        assertFalse("Card after a depth-9 fold must be over budget", after9Offset in plan9.budgetedFenceOffsets)
        // Review 8 round 2: the 9th fold itself still renders with the budget it was handed
        // (assistantMarkdownGenUi.ts:40-47, AssistantMarkdownBlocks.tsx:165-180), so its card is a card.
        assertTrue(
            "The card inside the depth-9 fold keeps the fold's budget",
            depth9.indexOf("```genui") in plan9.budgetedFenceOffsets,
        )
    }

    @Test
    fun enforces256KiBUtf8ByteBudgetAcrossTopLevelAndDetailsFolds() {
        // Each card body is ~40 KiB of 3-byte UTF-8 CJK characters (so ~13,300 chars = ~40,000 bytes).
        val cjkPayload = "\uAC00".repeat(13_500) // 40,500 UTF-8 bytes
        val sixTop = (0 until 6).joinToString("\n") { i -> cardFence("b$i", bodyText = cjkPayload) }
        val markdown = sixTop + "\n<details>\n<summary>Fold</summary>\n\n" +
            cardFence("b6", bodyText = cjkPayload) +
            "\n</details>\n"
        // 6 cards * ~40,570 bytes = ~243,420 bytes <= 262,144; 7th card pushes over 262,144 bytes.
        val plan = planAssistantMarkdownGenUiBudget(markdown, streaming = false, initialBudget = GENUI_MESSAGE_BUDGET)
        assertEquals(6, plan.budgetedFenceOffsets.size)
        assertTrue(plan.remaining.bytes in 0 until MAX_GENUI_SOURCE_BYTES_PER_MESSAGE)
        val foldCardOffset = markdown.lastIndexOf("```genui")
        assertFalse("7th card exceeding 256 KiB UTF-8 must stay a code block", foldCardOffset in plan.budgetedFenceOffsets)
    }

    @Test
    fun budgetedOffsetsMatchInteractiveCardAndIgnoreOverBudgetNinthCard() {
        val nine = (0 until 9).joinToString("\n") { i ->
            cardFence("n$i", lang = if (i % 2 == 0) "genui" else "interactive-card")
        }
        val offsets = budgetedGenUiFenceOffsets(nine, streaming = false)
        assertEquals(8, offsets.size)
        assertFalse(nine.lastIndexOf("```genui") in offsets)
    }

    // --- Presentation & gating helpers ---

    @Test
    fun gridColumnsClampAt379DpAndRestoreAt380Dp() {
        assertEquals(2, genUiGridColumns(requested = 4, windowWidthDp = 379))
        assertEquals(2, genUiGridColumns(requested = 3, windowWidthDp = 379))
        assertEquals(1, genUiGridColumns(requested = 1, windowWidthDp = 379))
        assertEquals(4, genUiGridColumns(requested = 4, windowWidthDp = 380))
        assertEquals(3, genUiGridColumns(requested = 3, windowWidthDp = 400))
        assertEquals(1, genUiGridColumns(requested = 0, windowWidthDp = 400))
    }

    @Test
    fun sliderSteppingAndClampingMatchesRn() {
        assertEquals(0.0, genUiSliderStepValue(-5.0, min = 0.0, max = 5.0, step = 1.0), 0.0)
        assertEquals(5.0, genUiSliderStepValue(9.0, min = 0.0, max = 5.0, step = 1.0), 0.0)
        assertEquals(3.0, genUiSliderStepValue(2.6, min = 0.0, max = 5.0, step = 1.0), 0.0)
        assertEquals(2.5, genUiSliderStepValue(2.4, min = 0.0, max = 5.0, step = 0.5), 1e-9)
        assertEquals(10.0, genUiSliderStepValue(10.0, min = 0.0, max = 10.0, step = null), 0.0)
    }

    @Test
    fun sliderStepValueHandlesExtremeRangesNonFiniteAndDegenerateBounds() {
        // Extreme range [-1e308, 1e308]: raw - min overflows Double, must stay finite and accurate.
        assertEquals(-1e308, genUiSliderStepValue(-1e308, min = -1e308, max = 1e308, step = 1.0), 0.0)
        assertEquals(0.0, genUiSliderStepValue(0.0, min = -1e308, max = 1e308, step = 1.0), 0.0)
        assertEquals(1e308, genUiSliderStepValue(1e308, min = -1e308, max = 1e308, step = 1.0), 0.0)
        // Midpoint with tiny step: (0.0 - (-1e308)) / 1e-10 overflows to Infinity -> must not jump to max.
        assertEquals(0.0, genUiSliderStepValue(0.0, min = -1e308, max = 1e308, step = 1e-10), 0.0)
        // Step offset overflow with negative min: round(1.6) * 1e308 = Infinity -> must resolve to 1e308, not max 1.5e308.
        assertEquals(1e308, genUiSliderStepValue(0.6e308, min = -1e308, max = 1.5e308, step = 1e308), 0.0)
        // NaN raw must never survive coerceIn.
        val fromNan = genUiSliderStepValue(Double.NaN, min = 0.0, max = 5.0, step = 1.0)
        assertTrue("NaN raw must clamp to a finite value", fromNan.isFinite())
        assertEquals(0.0, fromNan, 0.0)
        // Degenerate bounds: min == max and min > max must not throw or produce NaN.
        assertEquals(5.0, genUiSliderStepValue(3.0, min = 5.0, max = 5.0, step = 1.0), 0.0)
        assertEquals(10.0, genUiSliderStepValue(7.0, min = 10.0, max = 5.0, step = 1.0), 0.0)
        // Step larger than range.
        assertEquals(0.0, genUiSliderStepValue(2.0, min = 0.0, max = 5.0, step = 10.0), 0.0)
        assertEquals(5.0, genUiSliderStepValue(10.0, min = 0.0, max = 5.0, step = 10.0), 0.0)
    }

    @Test
    fun sliderFractionTapAndStepByNeverProduceNaNOrInfinityOnExtremeAndDegenerateRanges() {
        // Validator accepts [-1e308, 1e308] and rejects min == max / min > max (GenUiNodeValidator.kt:302-306).
        val extremeCard = """{"version":1,"cardId":"s1","initialState":{"v":1e308},"root":{"type":"slider","id":"s","label":"Wide","stateKey":"v","min":-1e308,"max":1e308,"step":1}}"""
        assertTrue(parseGenUiCard(extremeCard) is GenUiParseResult.Ok)
        val equalCard = """{"version":1,"cardId":"s2","root":{"type":"slider","id":"s","label":"Eq","stateKey":"v","min":5,"max":5}}"""
        assertTrue(parseGenUiCard(equalCard) is GenUiParseResult.Failure)
        val invertedCard = """{"version":1,"cardId":"s3","root":{"type":"slider","id":"s","label":"Inv","stateKey":"v","min":10,"max":5}}"""
        assertTrue(parseGenUiCard(invertedCard) is GenUiParseResult.Failure)

        // Extreme range [-1e308, 1e308]: min, mid, max fractions are finite and exact.
        assertEquals(0f, genUiSliderFraction(-1e308, -1e308, 1e308), 0f)
        assertEquals(0.5f, genUiSliderFraction(0.0, -1e308, 1e308), 1e-6f)
        assertEquals(1f, genUiSliderFraction(1e308, -1e308, 1e308), 0f)
        assertEquals(0.25f, genUiSliderFraction(-0.5e308, -1e308, 1e308), 1e-6f)
        assertEquals(0.5f, genUiSliderFraction(0.0, -Double.MAX_VALUE, Double.MAX_VALUE), 1e-6f)

        // Track tap at 0, 0.5, 1 and non-finite fractions on [-1e308, 1e308].
        assertEquals(-1e308, genUiSliderValueForFraction(0f, -1e308, 1e308, 1.0), 0.0)
        assertEquals(0.0, genUiSliderValueForFraction(0.5f, -1e308, 1e308, 1.0), 0.0)
        assertEquals(1e308, genUiSliderValueForFraction(1f, -1e308, 1e308, 1.0), 0.0)
        assertEquals(-1e308, genUiSliderValueForFraction(Float.NaN, -1e308, 1e308, 1.0), 0.0)
        assertEquals(-1e308, genUiSliderValueForFraction(Float.POSITIVE_INFINITY, -1e308, 1e308, 1.0), 0.0)
        assertEquals(-1e308, genUiSliderValueForFraction(Float.NEGATIVE_INFINITY, -1e308, 1e308, 1.0), 0.0)

        // min == max, min > max, non-finite inputs.
        assertEquals(0f, genUiSliderFraction(5.0, 5.0, 5.0), 0f)
        assertEquals(0f, genUiSliderFraction(7.0, 10.0, 5.0), 0f)
        assertEquals(0f, genUiSliderFraction(Double.NaN, 0.0, 5.0), 0f)
        assertEquals(0f, genUiSliderFraction(Double.POSITIVE_INFINITY, 0.0, 5.0), 0f)
        assertEquals(5.0, genUiSliderValueForFraction(0.5f, 5.0, 5.0, 1.0), 0.0)
        assertEquals(10.0, genUiSliderValueForFraction(0.5f, 10.0, 5.0, 1.0), 0.0)

        // Value outside [min, max] in state.
        assertEquals(0f, genUiSliderFraction(-50.0, 0.0, 5.0), 0f)
        assertEquals(1f, genUiSliderFraction(50.0, 0.0, 5.0), 0f)
        assertEquals(5.0, genUiSliderStepBy(50.0, -1, 0.0, 5.0, 1.0), 0.0)
        assertEquals(0.0, genUiSliderStepBy(-50.0, +1, 0.0, 5.0, 1.0), 0.0)
        assertEquals(0.0, genUiSliderDisplayValue(GenUiStateValue.Number(Double.NaN), 0.0, 5.0), 0.0)
        assertEquals(100.0, genUiSliderDisplayValue(GenUiStateValue.Number(100.0), 0.0, 5.0), 0.0)

        // Step larger than range & -/+ buttons at extreme bounds never overflow.
        assertEquals(5.0, genUiSliderStepBy(0.0, +1, 0.0, 5.0, 10.0), 0.0)
        assertEquals(0.0, genUiSliderStepBy(5.0, -1, 0.0, 5.0, 10.0), 0.0)
        assertEquals(1e308, genUiSliderStepBy(1e308, +1, -1e308, 1e308, 1e308), 0.0)
        assertEquals(0.0, genUiSliderStepBy(1e308, -1, -1e308, 1e308, 1e308), 0.0)
        assertEquals(-1e308, genUiSliderStepBy(-1e308, -1, -1e308, 1e308, 1e308), 0.0)
        assertEquals(1e308, genUiSliderStepBy(0.0, Int.MAX_VALUE, -1e308, 1e308, 1e308), 0.0)
        assertEquals(-1e308, genUiSliderStepBy(0.0, Int.MIN_VALUE, -1e308, 1e308, 1e308), 0.0)
    }

    @Test
    fun progressRangePercentAndTableDimensionsStayFiniteForAllExtremeInputs() {
        // Normal range preserves exact Float bounds.
        val normal = genUiSafeProgressRange(2.0, 0.0, 5.0)
        assertFalse(normal.isNormalized)
        assertEquals(0f, normal.start, 0f)
        assertEquals(5f, normal.end, 0f)
        assertEquals(2f, normal.current, 0f)

        // Extreme Double range overflows Float -> normalizes to finite 0f..1f.
        val extreme = genUiSafeProgressRange(1e308, -1e308, 1e308)
        assertTrue(extreme.isNormalized)
        assertEquals(0f, extreme.start, 0f)
        assertEquals(1f, extreme.end, 0f)
        assertEquals(1f, extreme.current, 0f)
        assertTrue(extreme.current.isFinite() && extreme.start.isFinite() && extreme.end.isFinite())

        val midExtreme = genUiSafeProgressRange(0.0, -1e308, 1e308)
        assertTrue(midExtreme.isNormalized)
        assertEquals(0.5f, midExtreme.current, 1e-6f)

        // Float-precision-collapsed range (min.toFloat() == max.toFloat()) normalizes cleanly.
        val collapsed = genUiSafeProgressRange(1e8 + 1.0, 1e8, 1e8 + 2.0)
        assertTrue(collapsed.isNormalized)
        assertEquals(0.5f, collapsed.current, 1e-6f)

        // Progress with NaN/Infinity/huge values.
        val nanProg = genUiSafeProgressRange(Double.NaN, 0.0, 100.0)
        assertEquals(0f, nanProg.current, 0f)
        assertEquals(100, genUiProgressPercent(1e308, 1e-300))
        assertEquals(100, genUiProgressPercent(1e308, 1e308))
        assertEquals(0, genUiProgressPercent(Double.NaN, 100.0))
        assertEquals(0, genUiProgressPercent(Double.POSITIVE_INFINITY, 100.0))
        assertEquals(0.5f, genUiProgressFraction(50), 0f)
        assertEquals(1f, genUiProgressFraction(999), 0f)
        assertEquals(0f, genUiProgressFraction(-5), 0f)

        // Table dimensions guard Dp.Infinity and overflow.
        val (totalNormal, colNormal) = genUiTableDimensionsDp(columnCount = 2, availableWidthDp = 400f)
        assertEquals(400f, totalNormal, 0f)
        assertEquals(200f, colNormal, 0f)
        val (totalScroll, colScroll) = genUiTableDimensionsDp(columnCount = 4, availableWidthDp = 300f)
        assertEquals(448f, totalScroll, 0f)
        assertEquals(112f, colScroll, 0f)
        val (totalInf, colInf) = genUiTableDimensionsDp(columnCount = 3, availableWidthDp = Float.POSITIVE_INFINITY)
        assertTrue(totalInf.isFinite() && colInf.isFinite())
        assertEquals(336f, totalInf, 0f)
        assertEquals(112f, colInf, 0f)
        val (totalNan, colNan) = genUiTableDimensionsDp(columnCount = 0, availableWidthDp = Float.NaN)
        assertTrue(totalNan.isFinite() && colNan.isFinite())
        assertEquals(112f, totalNan, 0f)
        assertEquals(112f, colNan, 0f)
    }

    @Test
    fun horizontalStackClassifiesBlockVsInlineNodesForRowWeighting() {
        assertFalse(genUiNodeExpandsInRow(GenUiNode.Button(id = "b", label = "Go", intentId = "i")))
        assertFalse(genUiNodeExpandsInRow(GenUiNode.Badge(id = "bg", label = "OK")))
        assertFalse(genUiNodeExpandsInRow(GenUiNode.Text(id = "t", text = "hi")))
        assertFalse(genUiNodeExpandsInRow(GenUiNode.Spacer(id = "sp")))

        assertTrue(genUiNodeExpandsInRow(GenUiNode.Metric(id = "m", label = "L", value = "1")))
        assertTrue(genUiNodeExpandsInRow(GenUiNode.Stack(id = "st", children = emptyList())))
        assertTrue(genUiNodeExpandsInRow(GenUiNode.Grid(id = "g", columns = 2, children = emptyList())))
        assertTrue(genUiNodeExpandsInRow(GenUiNode.TextInput(id = "ti", label = "In", stateKey = "k")))
        assertTrue(genUiNodeExpandsInRow(GenUiNode.Progress(id = "p", value = 10.0)))
        assertTrue(genUiNodeExpandsInRow(GenUiNode.Slider(id = "sl", label = "S", stateKey = "k", min = 0.0, max = 1.0)))
        assertTrue(genUiNodeExpandsInRow(GenUiNode.Heading(id = "h", text = "H")))
    }

    @Test
    fun progressPercentClampsAndFormatsNumbersCleanly() {
        assertEquals(80, genUiProgressPercent(80.0, 100.0))
        assertEquals(100, genUiProgressPercent(150.0, 100.0))
        assertEquals(0, genUiProgressPercent(-10.0, 100.0))
        assertEquals(50, genUiProgressPercent(50.0, null))
        assertEquals("2", formatGenUiNumber(2.0))
        assertEquals("2.5", formatGenUiNumber(2.5))
        assertEquals("0", formatGenUiNumber(-0.0))
    }

    @Test
    fun intentCapabilityAndDisabledGatingMatchRn() {
        val spec = GenUiCardSpec(
            version = 1,
            cardId = "gate",
            root = GenUiNode.Text(id = "t", text = "hi"),
            intents = mapOf(
                "send" to GenUiIntent.SendPrompt("go"),
                "submit" to GenUiIntent.SubmitForm(fields = emptyList()),
                "propose" to GenUiIntent.RunCommandProposal("ls"),
                "open" to GenUiIntent.OpenFile("src/app.kt"),
                "copy" to GenUiIntent.CopyText("ok"),
                "set" to GenUiIntent.SetState("a", GenUiStateValue.Bool(true)),
                "reset" to GenUiIntent.ResetState,
                "dismiss" to GenUiIntent.Dismiss,
            ),
        )

        // No host handlers -> host intents disabled, card-local intents enabled.
        val noHandlers: (GenUiIntentKind) -> Boolean = { kind ->
            genUiCanHandleIntentKind(
                kind = kind,
                canOperateHost = true,
                hasFollowUp = false,
                hasComposerPrefill = false,
                hasOpenFile = false,
            )
        }
        assertFalse(genUiCanTriggerIntent(spec, "send", noHandlers))
        assertFalse(genUiCanTriggerIntent(spec, "submit", noHandlers))
        assertFalse(genUiCanTriggerIntent(spec, "propose", noHandlers))
        assertFalse(genUiCanTriggerIntent(spec, "open", noHandlers))
        assertTrue(genUiCanTriggerIntent(spec, "copy", noHandlers))
        assertTrue(genUiCanTriggerIntent(spec, "set", noHandlers))
        assertTrue(genUiCanTriggerIntent(spec, "reset", noHandlers))
        assertTrue(genUiCanTriggerIntent(spec, "dismiss", noHandlers))
        assertFalse(genUiCanTriggerIntent(spec, "missing", noHandlers))

        // canOperateHost == false disables all host intents even when callbacks exist.
        val readOnlyHost: (GenUiIntentKind) -> Boolean = { kind ->
            genUiCanHandleIntentKind(
                kind = kind,
                canOperateHost = false,
                hasFollowUp = true,
                hasComposerPrefill = true,
                hasOpenFile = true,
            )
        }
        assertFalse(genUiCanTriggerIntent(spec, "send", readOnlyHost))
        assertFalse(genUiCanTriggerIntent(spec, "submit", readOnlyHost))
        assertFalse(genUiCanTriggerIntent(spec, "propose", readOnlyHost))
        assertFalse(genUiCanTriggerIntent(spec, "open", readOnlyHost))
        assertTrue(genUiCanTriggerIntent(spec, "copy", readOnlyHost))
    }

    @Test
    fun textInputSubmitGatingAndSkeletonCopyMatchRn() {
        assertTrue(genUiShouldSubmitTextInput(multiline = false, submitIntentId = "send", disabled = false, canTrigger = true))
        assertFalse(genUiShouldSubmitTextInput(multiline = true, submitIntentId = "send", disabled = false, canTrigger = true))
        assertFalse(genUiShouldSubmitTextInput(multiline = false, submitIntentId = null, disabled = false, canTrigger = true))
        assertFalse(genUiShouldSubmitTextInput(multiline = false, submitIntentId = "send", disabled = true, canTrigger = true))
        assertFalse(genUiShouldSubmitTextInput(multiline = false, submitIntentId = "send", disabled = false, canTrigger = false))

        assertEquals("Preparing", genUiStreamingSkeletonText(null, englishCopy))
        assertEquals("Preparing", genUiStreamingSkeletonText("   ", englishCopy))
        assertEquals("Release - Preparing", genUiStreamingSkeletonText("  Release  ", englishCopy))

        assertEquals("Release", genUiDismissedText("Release", "Fence", englishCopy))
        assertEquals("Fence", genUiDismissedText(null, "Fence", englishCopy))
        assertEquals("Dismissed", genUiDismissedText(null, null, englishCopy))

        assertEquals("src/app.kt", genUiWorkspaceRelativePathOrNull("src/app.kt"))
        assertNull(genUiWorkspaceRelativePathOrNull("../secret"))
        assertNull(genUiWorkspaceRelativePathOrNull("/etc/passwd"))
        assertNull(genUiWorkspaceRelativePathOrNull("~/file.txt"))
    }

    // N17-202: RN gates open_file on the handler only (GenUiCardHost.tsx:53-60, 81-82);
    // explicit and scope handlers work without the ThreadFile route context; only the default
    // ThreadFile navigation requires fileContext.
    @Test
    fun openFileGatesOnlyDefaultHandlerOnFileContext() {
        val explicit = "explicit"
        val fromScope = "scope"
        var defaultCalls = 0
        assertEquals(explicit, selectGenUiOpenFileHandler(false, explicit, fromScope) { defaultCalls++; "default" })
        assertEquals(fromScope, selectGenUiOpenFileHandler(false, null, fromScope) { defaultCalls++; "default" })
        assertNull(selectGenUiOpenFileHandler(false, null, null) { defaultCalls++; "default" })
        assertEquals(0, defaultCalls)
        assertEquals(explicit, selectGenUiOpenFileHandler(true, explicit, fromScope) { defaultCalls++; "default" })
        assertEquals(fromScope, selectGenUiOpenFileHandler(true, null, fromScope) { defaultCalls++; "default" })
        assertEquals("default", selectGenUiOpenFileHandler(true, null, null) { defaultCalls++; "default" })
        assertEquals(1, defaultCalls)
    }
}
