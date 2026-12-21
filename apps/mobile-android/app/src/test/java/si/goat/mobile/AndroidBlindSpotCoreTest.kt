package si.goat.mobile

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp
import java.util.Calendar
import java.util.Locale
import java.util.TimeZone
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.CyclicBarrier
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFINativeClientParsers
import si.goat.mobile.core.ffi.UniFFIReflectionSupport
import si.goat.mobile.features.richcontent.markdown.InlineMarkdownColors
import si.goat.mobile.features.richcontent.markdown.LINK_TAG
import si.goat.mobile.features.richcontent.markdown.RichBlock
import si.goat.mobile.features.richcontent.markdown.TableColumnAlignment
import si.goat.mobile.features.richcontent.markdown.inlineMarkdown
import si.goat.mobile.features.richcontent.markdown.parseRichBlocks
import si.goat.mobile.features.richcontent.markdown.parseTableAlignments
import si.goat.mobile.features.richcontent.markdown.tableCells
import si.goat.mobile.app.GoatAndroidLifecycleDriver
import si.goat.mobile.app.GoatLifecycleParticipant
import si.goat.mobile.app.ProcessAppState
import si.goat.mobile.navigation.IME_MIN_EXPANDED_FRACTION
import si.goat.mobile.navigation.SheetAnchor
import si.goat.mobile.navigation.computeDetentSheetImeGeometry
import si.goat.mobile.designsystem.components.GoatDateFormats
import si.goat.mobile.features.inbox.snooze.CustomSnoozeModel
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatThemePalettes
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow

/**
 * Focused regression suite for Android Blind-Spot Audit #3/#4 P0s + LANE-RS-3 UniFFI Kotlin
 * lockstep prerequisite (AND-P0-1, P0-03/04/05, P0-09, P0-13, P0-14, P0-16, LANE-RS-3, P1-22).
 */
class AndroidBlindSpotCoreTest {

    // -------------------------------------------------------------------------
    // 1. AND-P0-1: Out-of-Order FIFO Lifecycle Quiesce Lockout
    // -------------------------------------------------------------------------

    @Test
    fun lifecycleCatchUpNeverQuiescesForegroundAppAfterStartAndResume() {
        val queued = ArrayDeque<Runnable>()
        val manualExecutor = Executor { queued.addLast(it) }
        val driver = GoatAndroidLifecycleDriver(executor = manualExecutor)
        val events = mutableListOf<String>()
        val participant = object : GoatLifecycleParticipant {
            override fun willResignActive() { events += "willResignActive" }
            override fun didEnterBackground() { events += "didEnterBackground" }
            override fun willEnterForeground() { events += "willEnterForeground" }
            override fun didBecomeActive() { events += "didBecomeActive" }
        }

        // Simulate cold-start race: participant registers while driver is BACKGROUND, then
        // ProcessLifecycleOwner transitions ON_START -> ON_RESUME before the executor drains.
        assertTrue(driver.registerLifecycleParticipant(participant))
        val fakeOwner = FakeLifecycleOwner()
        driver.onStart(fakeOwner)
        driver.onResume(fakeOwner)
        assertEquals(ProcessAppState.ACTIVE, driver.currentState)

        while (queued.isNotEmpty()) {
            queued.removeFirst().run()
        }
        assertFalse(
            "Stale BACKGROUND catch-up must never fire once app is ACTIVE; got $events",
            events.contains("didEnterBackground"),
        )
        assertEquals("didBecomeActive", events.lastOrNull())
    }

    @Test
    fun concurrentRegisterAndForegroundResumeNeverEndsInQuiescedState() {
        val lifecycleExec = Executors.newSingleThreadExecutor()
        val racers = Executors.newFixedThreadPool(2)
        try {
            repeat(50) { iteration ->
                val driver = GoatAndroidLifecycleDriver(executor = lifecycleExec)
                val events = CopyOnWriteArrayList<String>()
                val participant = object : GoatLifecycleParticipant {
                    override fun willResignActive() { events += "willResignActive" }
                    override fun didEnterBackground() { events += "didEnterBackground" }
                    override fun willEnterForeground() { events += "willEnterForeground" }
                    override fun didBecomeActive() { events += "didBecomeActive" }
                }
                val owner = FakeLifecycleOwner()
                val barrier = CyclicBarrier(2)
                val done = CountDownLatch(2)

                racers.execute {
                    barrier.await(5, TimeUnit.SECONDS)
                    driver.registerLifecycleParticipant(participant)
                    done.countDown()
                }
                racers.execute {
                    barrier.await(5, TimeUnit.SECONDS)
                    driver.onStart(owner)
                    driver.onResume(owner)
                    done.countDown()
                }
                assertTrue("Racers timed out at iteration $iteration", done.await(5, TimeUnit.SECONDS))

                val drained = CountDownLatch(1)
                lifecycleExec.execute { drained.countDown() }
                assertTrue("Lifecycle executor timed out at iteration $iteration", drained.await(5, TimeUnit.SECONDS))

                assertEquals(ProcessAppState.ACTIVE, driver.currentState)
                assertFalse(
                    "Iteration $iteration left active foreground app quiesced: $events",
                    events.lastOrNull() == "didEnterBackground",
                )
            }
        } finally {
            racers.shutdownNow()
            lifecycleExec.shutdownNow()
        }
    }

    // -------------------------------------------------------------------------
    // 2. P0-09: GoatDetentSheet IME Keyboard Trap Geometry
    // -------------------------------------------------------------------------

    @Test
    fun detentSheetExpandsPairAndKeepsContentAboveKeyboardAtEveryDetent() {
        val windowHeight = 2000f
        val imeBottom = 750
        val navBottom = 48

        // Pair route is capped at [0.55f, 0.70f] when IME is closed, but MUST expand to >= 0.92f on IME.
        val pairClosed = computeDetentSheetImeGeometry(
            windowHeightPx = windowHeight,
            fractions = listOf(0.55f, 0.70f),
            imeBottomPx = 0,
            navBottomPx = navBottom,
        )
        assertFalse(pairClosed.imeVisible)
        assertEquals(0.70f, pairClosed.effectiveTallestFraction, 0.001f)
        assertNull(pairClosed.targetImeAnchor)

        val pairImeTop = computeDetentSheetImeGeometry(
            windowHeightPx = windowHeight,
            fractions = listOf(0.55f, 0.70f),
            imeBottomPx = imeBottom,
            navBottomPx = navBottom,
            currentOffsetPx = 0f,
        )
        assertTrue(pairImeTop.imeVisible)
        assertTrue(pairImeTop.effectiveTallestFraction >= IME_MIN_EXPANDED_FRACTION)
        assertEquals(SheetAnchor.Detent(1), pairImeTop.targetImeAnchor)
        assertEquals(0f, pairImeTop.anchorOffsetsPx[SheetAnchor.Detent(1)]!!, 0.001f)
        assertTrue(
            "Content bottom ${pairImeTop.contentBottomWindowPx} must stay <= keyboard top ${windowHeight - imeBottom}",
            pairImeTop.contentBottomWindowPx <= windowHeight - imeBottom + 1f,
        )
        assertTrue(
            "Pair expanded under IME must keep ample height above keyboard (was ${pairImeTop.visibleContentHeightPx}px)",
            pairImeTop.visibleContentHeightPx >= 1000,
        )

        // Even while still at a partial detent (offset > 0), content bottom MUST stay strictly above keyboard!
        val partialOffset = pairImeTop.anchorOffsetsPx[SheetAnchor.Detent(0)]!!
        assertTrue(partialOffset > 0f)
        val pairImePartial = computeDetentSheetImeGeometry(
            windowHeightPx = windowHeight,
            fractions = listOf(0.55f, 0.70f),
            imeBottomPx = imeBottom,
            navBottomPx = navBottom,
            currentOffsetPx = partialOffset,
        )
        assertTrue(
            "Partial-detent content bottom ${pairImePartial.contentBottomWindowPx} must not hide behind keyboard ${windowHeight - imeBottom}",
            pairImePartial.contentBottomWindowPx <= windowHeight - imeBottom + 1f,
        )

        // Drag-to-dismiss / Hidden offset beyond Detent(0) must cap clamping at Detent(0) so
        // sheet content and primary CTAs slide smoothly off-screen instead of crushing to 0px.
        val pairDismissDragging = computeDetentSheetImeGeometry(
            windowHeightPx = windowHeight,
            fractions = listOf(0.55f, 0.70f),
            imeBottomPx = 0,
            navBottomPx = navBottom,
            currentOffsetPx = pairClosed.surfaceHeightPx,
        )
        assertTrue(
            "Hidden/dismissing sheet must keep Detent(0) visible height (> 0px), was ${pairDismissDragging.visibleContentHeightPx}",
            pairDismissDragging.visibleContentHeightPx >= 1000,
        )

        // FitToContents sheet with IME open also stays above keyboard.
        val fitIme = computeDetentSheetImeGeometry(
            windowHeightPx = windowHeight,
            fractions = emptyList(),
            imeBottomPx = imeBottom,
            navBottomPx = navBottom,
        )
        assertTrue(fitIme.contentBottomWindowPx <= windowHeight - imeBottom + 1f)
        assertEquals(imeBottom, fitIme.contentBottomReservePx)
    }

    // -------------------------------------------------------------------------
    // 3. P0-13: Typography Floor (INV-07 >= 12.sp)
    // -------------------------------------------------------------------------

    @Test
    fun typographyFloorEnforcesMinimumTwelveSpAcrossMaterialTypographyAndGoatType() {
        val typography = GoatTokens.TypographySet
        val slots = listOf(
            "headlineSmall" to typography.headlineSmall,
            "titleLarge" to typography.titleLarge,
            "titleMedium" to typography.titleMedium,
            "bodyLarge" to typography.bodyLarge,
            "bodyMedium" to typography.bodyMedium,
            "bodySmall" to typography.bodySmall,
            "labelLarge" to typography.labelLarge,
            "labelMedium" to typography.labelMedium,
            "labelSmall" to typography.labelSmall,
            "GoatType.Badge" to GoatType.Badge,
            "GoatType.Caption" to GoatType.Caption,
            "GoatType.DockLabel" to GoatType.DockLabel,
        )
        slots.forEach { (name, style) ->
            assertTrue(
                "INV-07: $name fontSize ${style.fontSize} must be >= 12.sp",
                style.fontSize >= 12.sp,
            )
        }
    }

    // -------------------------------------------------------------------------
    // 4. P0-16: Light Floor Contrast Collapse & 6-Palette Dark Badge WCAG AA
    // -------------------------------------------------------------------------

    @Test
    fun lightCuratedPalettesMaintainDistinctPorcelainFloorElevationContrast() {
        GoatThemePalettes.all.forEach { palette ->
            val light = palette.light
            val floorContrast = contrast(light.card, light.screen)
            assertTrue(
                "${palette.id.id} light card/screen contrast is ${"%.3f".format(floorContrast)}:1 " +
                    "(collapsed below 1.08:1 porcelain well floor)",
                floorContrast >= 1.08,
            )
            assertTrue(
                "${palette.id.id} light card must be lighter than screen",
                luminance(light.card) > luminance(light.screen),
            )
            assertTrue(
                "${palette.id.id} light screen must be lighter than groupedCard",
                luminance(light.screen) > luminance(light.groupedCard),
            )
        }
        assertEquals(6, GoatThemePalettes.all.map { it.light.screen }.toSet().size)
    }

    @Test
    fun allSixCuratedAndBasePalettesMeetWcagAaForSemanticBadgesOnAllSurfaces() {
        val allPalettes: List<Pair<String, GoatColorTokens>> = listOf(
            "base-light" to GoatTokens.LightColors,
            "base-dark" to GoatTokens.DarkColors,
        ) + GoatThemePalettes.all.flatMap { palette ->
            listOf(
                "${palette.id.id}-light" to palette.light,
                "${palette.id.id}-dark" to palette.dark,
            )
        }

        allPalettes.forEach { (name, tokens) ->
            val backdrops = listOf(
                "screen" to tokens.screen,
                "card" to tokens.card,
                "groupedCard" to tokens.groupedCard,
            )
            val badges = listOf(
                "prOpen" to (tokens.prOpen to tokens.prOpenSurface),
                "prClosed" to (tokens.prClosed to tokens.prClosedSurface),
                "prMerged" to (tokens.prMerged to tokens.prMergedSurface),
                "prDraft" to (tokens.prDraft to tokens.prDraftSurface),
                "attention" to (tokens.attention to tokens.attentionSurface),
                "statusOnline" to (tokens.statusOnline to tokens.statusOnlineSurface),
                "warning" to (tokens.warning to tokens.warningSurface),
                "danger" to (tokens.danger to tokens.dangerSurface),
            )
            badges.forEach { (badgeName, pair) ->
                val (ink, surface) = pair
                backdrops.forEach { (backdropName, backdrop) ->
                    val effectiveBg = surface.compositeOver(backdrop)
                    val ratio = contrast(ink, effectiveBg)
                    assertTrue(
                        "$name $badgeName on $backdropName is ${"%.2f".format(ratio)}:1 (< 4.5:1 WCAG AA)",
                        ratio >= 4.5,
                    )
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 5. P0-14: Unified Korean / English Date & Time Formatting
    // -------------------------------------------------------------------------

    @Test
    fun customSnoozeDayOptionsFormatKoreanCleanlyWithoutMixedEnglish() {
        val utc = TimeZone.getTimeZone("UTC")
        val nowMs = utcMs(2026, Calendar.DECEMBER, 20, 15, 20)

        val koDays = CustomSnoozeModel.buildDayOptions(nowMs, Locale.KOREA, utc)
        val today = koDays.first { it.dayOffset == 0 }
        val tomorrow = koDays.first { it.dayOffset == 1 }
        val plusTwo = koDays.first { it.dayOffset == 2 }

        assertEquals("오늘", today.label)
        assertEquals("내일", tomorrow.label)
        assertTrue("Korean non-today date must include '일' (got '${plusTwo.label}')", plusTwo.label.contains("일"))
        assertFalse(
            "Korean date must not use broken '월 12월 21' ordering (got '${plusTwo.label}')",
            plusTwo.label.matches(Regex("""^[월화수목금토일]\s+\d+월\s+\d+$""")),
        )

        val enDays = CustomSnoozeModel.buildDayOptions(nowMs, Locale.US, utc)
        assertEquals("Today", enDays.first { it.dayOffset == 0 }.label)
        assertEquals("Tomorrow", enDays.first { it.dayOffset == 1 }.label)
    }

    @Test
    fun goatDateFormatsProduceConsistentLocaleAwareKoreanAndEnglishStrings() {
        val utc = TimeZone.getTimeZone("UTC")
        val nowMs = utcMs(2026, Calendar.DECEMBER, 20, 15, 20)
        val earlierSameDay = utcMs(2026, Calendar.DECEMBER, 20, 9, 5)
        val earlierSameYear = utcMs(2026, Calendar.DECEMBER, 10, 16, 15)
        val priorYear = utcMs(2025, Calendar.DECEMBER, 20, 10, 0)

        // Korean
        val koRelToday = GoatDateFormats.formatRelativeDayTime(nowMs, nowMs, Locale.KOREA, utc, is24Hour = false)
        assertTrue("Expected '오늘 오후 ...', got '$koRelToday'", koRelToday.startsWith("오늘 "))
        assertFalse(koRelToday.contains("Today"))

        val koRelOther = GoatDateFormats.formatRelativeDayTime(earlierSameYear, nowMs, Locale.KOREA, utc, is24Hour = false)
        assertTrue("Expected '12월 10일', got '$koRelOther'", koRelOther.contains("12월 10일"))
        assertFalse("Korean relative timestamp must not mix English 'at': '$koRelOther'", koRelOther.contains(" at "))

        val koSameYearTs = GoatDateFormats.formatMessageTimestamp(earlierSameYear, nowMs, Locale.KOREA, utc)
        assertEquals("12월 10일", koSameYearTs)
        val koPriorYearTs = GoatDateFormats.formatMessageTimestamp(priorYear, nowMs, Locale.KOREA, utc)
        assertTrue(koPriorYearTs.contains("2025"))

        val koReconnect = GoatDateFormats.formatReconnectAt(nowMs, Locale.KOREA, utc, is24Hour = false)
        assertTrue(koReconnect.startsWith("다음 재연결:"))
        assertFalse(koReconnect.contains("Next reconnect"))

        // English
        val enRelToday = GoatDateFormats.formatRelativeDayTime(earlierSameDay, nowMs, Locale.US, utc, is24Hour = false)
        assertTrue(enRelToday.startsWith("Today "))
        val enReconnect = GoatDateFormats.formatReconnectAt(nowMs, Locale.US, utc, is24Hour = false)
        assertTrue(enReconnect.startsWith("Next reconnect at "))
    }

    // -------------------------------------------------------------------------
    // 6. P0-03/04/05: Shared Markdown Table Parsing & Korean Particle Bold/Links
    // -------------------------------------------------------------------------

    @Test
    fun markdownTableCellsPreserveBacktickPipesAndBackslashesAndAlignments() {
        assertEquals(
            listOf("`string | number`", "C:\\Users\\me", "a|b"),
            tableCells("| `string | number` | C:\\Users\\me | a\\|b |"),
        )
        // Unclosed / escaped backticks and even backslash runs before '|' must not swallow columns.
        assertEquals(listOf("`", "a", "b"), tableCells("| ` | a | b |"))
        assertEquals(listOf("\\`", "a", "b"), tableCells("| \\` | a | b |"))
        assertEquals(listOf("C:\\\\", "next"), tableCells("|C:\\\\|next|"))
        assertEquals(
            listOf(TableColumnAlignment.START, TableColumnAlignment.CENTER, TableColumnAlignment.END, TableColumnAlignment.START),
            parseTableAlignments("|:---|:---:|---:|---|"),
        )
    }

    @Test
    fun markdownParagraphImmediatelyFollowedByTableParsesTableWithAlignments() {
        val md = "요약입니다:\n| 항목 | 값 |\n|:---|---:|\n| 상태 | 완료 |"
        val blocks = parseRichBlocks(md)
        assertEquals(2, blocks.size)
        assertTrue(blocks[0] is RichBlock.Paragraph)
        val table = blocks[1] as RichBlock.Table
        assertEquals(listOf("항목", "값"), table.header)
        assertEquals(listOf(listOf("상태", "완료")), table.rows)
        assertEquals(listOf(TableColumnAlignment.START, TableColumnAlignment.END), table.alignments)
    }

    @Test
    fun inlineMarkdownHandlesKoreanParticleBoldItalicUnderscoreAndBareUrls() {
        val colors = InlineMarkdownColors(Color.Blue, Color.Black, Color.LightGray)

        // **하느냐?**가
        val q = inlineMarkdown("**하느냐?**가 핵심이다", colors)
        assertEquals("하느냐?가 핵심이다", q.text)
        val qBold = q.spanStyles.first { it.item.fontWeight == FontWeight.SemiBold }
        assertEquals("하느냐?", q.text.substring(qBold.start, qBold.end))

        // **결론:***참고* (must not corrupt into bold "결론:*" + raw "*")
        val adj = inlineMarkdown("**결론:***참고*", colors)
        assertEquals("결론:참고", adj.text)
        val adjBold = adj.spanStyles.first { it.item.fontWeight == FontWeight.SemiBold }
        val adjItalic = adj.spanStyles.first { it.item.fontStyle == FontStyle.Italic }
        assertEquals("결론:", adj.text.substring(adjBold.start, adjBold.end))
        assertEquals("참고", adj.text.substring(adjItalic.start, adjItalic.end))

        // **A****B**
        val dbl = inlineMarkdown("**A****B**", colors)
        assertEquals("AB", dbl.text)
        assertEquals(2, dbl.spanStyles.count { it.item.fontWeight == FontWeight.SemiBold })

        // ***강조***가 (genuine bold+italic followed by Korean particle)
        val tri = inlineMarkdown("***강조***가 필요하다", colors)
        assertEquals("강조가 필요하다", tri.text)
        val triBold = tri.spanStyles.first { it.item.fontWeight == FontWeight.SemiBold }
        val triItalic = tri.spanStyles.first { it.item.fontStyle == FontStyle.Italic }
        assertEquals("강조", tri.text.substring(triBold.start, triBold.end))
        assertEquals("강조", tri.text.substring(triItalic.start, triItalic.end))

        // **bold *and italic*** (bold ending with nested italic must not leak trailing '*')
        val endItalic = inlineMarkdown("**bold *and italic***", colors)
        assertEquals("bold and italic", endItalic.text)
        val endItalicSpan = endItalic.spanStyles.first { it.item.fontStyle == FontStyle.Italic }
        assertEquals("and italic", endItalic.text.substring(endItalicSpan.start, endItalicSpan.end))

        // __결론__은 (Korean particle after __ must still close while snake_case_name stays literal)
        val under = inlineMarkdown("__결론__은 snake_case_name이다", colors)
        assertEquals("결론은 snake_case_name이다", under.text)
        val uBold = under.spanStyles.first { it.item.fontWeight == FontWeight.SemiBold }
        assertEquals("결론", under.text.substring(uBold.start, uBold.end))

        // Bare URL must NOT swallow trailing Korean particle
        val bareUrl = inlineMarkdown("문서는 https://goat.si/docs에서 확인하세요", colors)
        assertEquals("문서는 https://goat.si/docs에서 확인하세요", bareUrl.text)
        val urlAnn = bareUrl.getStringAnnotations(LINK_TAG, 0, bareUrl.length).single()
        assertEquals("https://goat.si/docs", urlAnn.item)
        assertEquals("https://goat.si/docs", bareUrl.text.substring(urlAnn.start, urlAnn.end))

        // Balanced parentheses URL + Korean particle
        val wiki = inlineMarkdown("참고 https://en.wikipedia.org/wiki/Kotlin_(programming_language)를 보세요", colors)
        val wikiAnn = wiki.getStringAnnotations(LINK_TAG, 0, wiki.length).single()
        assertEquals("https://en.wikipedia.org/wiki/Kotlin_(programming_language)", wikiAnn.item)

        // Bold markdown link + Korean particle
        val boldLink = inlineMarkdown("**[가이드](https://goat.si/docs)**를 읽으세요", colors)
        assertEquals("가이드를 읽으세요", boldLink.text)
        val blAnn = boldLink.getStringAnnotations(LINK_TAG, 0, boldLink.length).single()
        assertEquals("https://goat.si/docs", blAnn.item)
        assertEquals("가이드", boldLink.text.substring(blAnn.start, blAnn.end))
    }

    // -------------------------------------------------------------------------
    // 7. LANE-RS-3: UniFFI Reflection $default, var-Setter Overrides & P1-22 Errors
    // -------------------------------------------------------------------------

    @Test
    fun constructRecordSupportsKotlinSyntheticDefaultArgumentConstructors() {
        UniFFIReflectionSupport.resetCachesForTest()

        val plain = UniFFIReflectionSupport.constructRecord(
            SampleDefaultedRecord::class.java,
            "env-1",
            42,
        ) as SampleDefaultedRecord
        assertEquals("env-1", plain.id)
        assertEquals(42, plain.count)
        assertEquals("/default/hints.json", plain.directHintsPath)
        assertTrue(plain.enabledByDefault)

        val withUnsigned = UniFFIReflectionSupport.constructRecord(
            SampleUnsignedDefaultedRecord::class.java,
            "release",
            64u,
        ) as SampleUnsignedDefaultedRecord
        assertEquals("release", withUnsigned.channel)
        assertEquals(64u, withUnsigned.maxActiveSockets)
        assertNull(withUnsigned.directHintsPath)
        assertEquals(10_000uL, withUnsigned.timeoutMs)

        // Trailing UInt default (JVM `int`) must select the true `$default` ctor, NOT the primary value-class ctor.
        val trailingUInt = UniFFIReflectionSupport.constructRecord(
            SampleTrailingUIntDefaultedRecord::class.java,
            "release",
            64u,
        ) as SampleTrailingUIntDefaultedRecord
        assertEquals("release", trailingUInt.channel)
        assertEquals(64u, trailingUInt.maxActiveSockets)
        assertNull(trailingUInt.directHintsPath)
        assertEquals(300u, trailingUInt.ttlSecs)

        // Value-class record with NO default arguments must throw NoSuchMethodException, never stuff 0u.
        var threwNoSuchMethod = false
        try {
            UniFFIReflectionSupport.constructRecord(
                SampleNoDefaultUIntRecord::class.java,
                "release",
                64u,
            )
        } catch (_: NoSuchMethodException) {
            threwNoSuchMethod = true
        }
        assertTrue(
            "Missing required UInt arg on non-defaulted value-class record must throw NoSuchMethodException",
            threwNoSuchMethod,
        )
    }

    @Test
    fun lifecycleDrainRecoversEvenIfErrorReporterThrows() {
        val pending = ArrayDeque<Runnable>()
        val manualExec = Executor { pending.addLast(it) }
        var throwOnce = true
        val driver = GoatAndroidLifecycleDriver(
            executor = manualExec,
            errorReporter = { _, _ ->
                if (throwOnce) {
                    throwOnce = false
                    throw RuntimeException("reporter boom")
                }
            },
        )
        val events = mutableListOf<String>()
        val broken = object : GoatLifecycleParticipant {
            override fun willResignActive() = Unit
            override fun didEnterBackground() = Unit
            override fun willEnterForeground() = error("participant boom")
            override fun didBecomeActive() = Unit
        }
        val healthy = object : GoatLifecycleParticipant {
            override fun willResignActive() { events += "willResignActive" }
            override fun didEnterBackground() { events += "didEnterBackground" }
            override fun willEnterForeground() { events += "willEnterForeground" }
            override fun didBecomeActive() { events += "didBecomeActive" }
        }
        driver.registerLifecycleParticipant(broken)
        driver.registerLifecycleParticipant(healthy)
        val owner = FakeLifecycleOwner()
        driver.onStart(owner)
        driver.onResume(owner)

        while (pending.isNotEmpty()) {
            runCatching { pending.removeFirst().run() }
        }
        assertTrue("Subsequent lifecycle dispatch must still drain after reporter throws: $events", events.contains("didBecomeActive"))
    }

    @Test
    fun applyConfigOverridesMutatesVarSettersAndSupportsImmutableDirectHintsFallback() {
        val basePen = FakeLaneRs3PenTransportConfig(
            channel = "RELEASE",
            pqMode = "HYBRID",
            enforceSocketCap = true,
            maxActiveSockets = 16u,
            maxPendingOpens = 16u,
            allowLoopbackDirect = false,
            enforceRelayAllowlist = true,
            directHintsPath = "/data/user/0/si.goat.mobile/files/direct_hints.json",
            futureKeepaliveMs = 15_000uL,
        )
        val baseCfg = FakeLaneRs3NativeClientConfig(
            conversationsDbPath = "/tmp/conversations.sqlite",
            shellStorePath = null,
            engine = "engine-default",
            conversationCache = "cache-default",
            shellCache = "shell-default",
            penTransport = basePen,
            futureExtraFlag = true,
        )

        val updated = UniFFINativeClientBridge.applyConfigOverrides(
            baseConfig = baseCfg,
            shellStorePath = "/tmp/shell-store.sqlite",
            ffiPenChannel = "DEV",
        ) as FakeLaneRs3NativeClientConfig

        assertNotNull(updated)
        assertEquals("/tmp/shell-store.sqlite", updated.shellStorePath)
        assertEquals("DEV", updated.penTransport.channel)
        assertEquals(UniFFINativeClientBridge.MIN_PEN_SOCKET_CAP.toUInt(), updated.penTransport.maxActiveSockets)
        assertEquals(UniFFINativeClientBridge.MIN_PEN_SOCKET_CAP.toUInt(), updated.penTransport.maxPendingOpens)
        assertEquals("/data/user/0/si.goat.mobile/files/direct_hints.json", updated.penTransport.directHintsPath)
        assertEquals(15_000uL, updated.penTransport.futureKeepaliveMs)
        assertTrue(updated.futureExtraFlag)

        // Explicit directHintsPath override on mutable var record
        val withNewHints = UniFFINativeClientBridge.applyConfigOverrides(
            baseConfig = baseCfg,
            shellStorePath = "/tmp/shell-store.sqlite",
            ffiPenChannel = "RELEASE",
            directHintsPath = "/tmp/new-hints.json",
        ) as FakeLaneRs3NativeClientConfig
        assertEquals("/tmp/new-hints.json", withNewHints.penTransport.directHintsPath)

        // Immutable val-only record with defaulted directHintsPath falls back via constructRecord
        val immutableCfg = FakeImmutableNativeClientConfig(
            conversationsDbPath = "/tmp/conversations.sqlite",
            shellStorePath = null,
            engine = "e",
            conversationCache = "c",
            shellCache = "s",
            penTransport = FakeImmutablePenTransportConfig(
                channel = "RELEASE",
                pqMode = "HYBRID",
                enforceSocketCap = true,
                maxActiveSockets = 8u,
                maxPendingOpens = 8u,
                allowLoopbackDirect = false,
                enforceRelayAllowlist = true,
                directHintsPath = "/immutable/hints.json",
            ),
        )
        val rebuilt = UniFFINativeClientBridge.applyConfigOverrides(
            baseConfig = immutableCfg,
            shellStorePath = "/tmp/rebuilt-shell.sqlite",
            ffiPenChannel = "DEV",
        ) as FakeImmutableNativeClientConfig
        assertEquals("DEV", rebuilt.penTransport.channel)
        assertEquals("/immutable/hints.json", rebuilt.penTransport.directHintsPath)
        assertEquals("/tmp/rebuilt-shell.sqlite", rebuilt.shellStorePath)
    }

    @Test
    fun parseClientChangePlumbsErrorMessageAndNumericOrStringErrorCode() {
        // Numeric errorCode + errorMessage (P1-22)
        val numericResp = UniFFINativeClientParsers.parseClientChange(
            RpcResponseReceived(
                environmentId = "env-1",
                requestId = "req-1",
                method = "send_input",
                ok = false,
                resultJson = null,
                errorCode = -32004L,
                errorMessage = "Thread not found on host",
                revision = 7L,
            ),
        )
        assertEquals(NativeChangeKind.RPC_RESPONSE_RECEIVED, numericResp.kind)
        assertEquals(-32004L, numericResp.errorCode)
        assertEquals("-32004", numericResp.errorCodeText)
        assertEquals("-32004", numericResp.effectiveErrorCode)
        assertEquals("Thread not found on host", numericResp.errorMessage)

        // Symbolic String errorCode + errorMessage
        val stringResp = UniFFINativeClientParsers.parseClientChange(
            RpcResponseReceivedWithStringCode(
                environmentId = "env-2",
                requestId = "req-2",
                method = "artifact_get",
                ok = false,
                resultJson = null,
                errorCode = "RATE_LIMITED",
                errorMessage = "Too many requests",
                revision = 8L,
            ),
        )
        // Class simpleName must be "RpcResponseReceived" for parseClientChange dispatch; test via inner class below.
        assertEquals(NativeChangeKind.UNKNOWN, stringResp.kind)

        val symbolic = UniFFINativeClientParsers.parseClientChange(
            SymbolicHolder.RpcResponseReceived(
                environmentId = "env-2",
                requestId = "req-2",
                method = "artifact_get",
                ok = false,
                resultJson = null,
                errorCode = "RATE_LIMITED",
                errorMessage = "Too many requests",
                revision = 8L,
            ),
        )
        assertEquals(NativeChangeKind.RPC_RESPONSE_RECEIVED, symbolic.kind)
        assertNull(symbolic.errorCode)
        assertEquals("RATE_LIMITED", symbolic.errorCodeText)
        assertEquals("RATE_LIMITED", symbolic.effectiveErrorCode)
        assertEquals("Too many requests", symbolic.errorMessage)

        // Legacy binding without errorMessage property must still parse cleanly with null errorMessage
        val legacy = UniFFINativeClientParsers.parseClientChange(
            LegacyHolder.RpcResponseReceived(
                environmentId = "env-3",
                requestId = "req-3",
                method = "read_page",
                ok = false,
                resultJson = null,
                errorCode = -32001L,
                revision = 9L,
            ),
        )
        assertEquals(-32001L, legacy.errorCode)
        assertEquals("-32001", legacy.effectiveErrorCode)
        assertNull(legacy.errorMessage)
    }

    // -------------------------------------------------------------------------
    // Helpers & Fixtures
    // -------------------------------------------------------------------------

    data class SampleDefaultedRecord(
        val id: String,
        val count: Int,
        val directHintsPath: String? = "/default/hints.json",
        val enabledByDefault: Boolean = true,
    )

    data class SampleUnsignedDefaultedRecord(
        val channel: String,
        val maxActiveSockets: UInt,
        val directHintsPath: String? = null,
        val timeoutMs: ULong = 10_000uL,
    )

    data class SampleTrailingUIntDefaultedRecord(
        val channel: String,
        val maxActiveSockets: UInt,
        val directHintsPath: String? = null,
        val ttlSecs: UInt = 300u,
    )

    data class SampleNoDefaultUIntRecord(
        val channel: String,
        val maxActiveSockets: UInt,
        val maxPendingOpens: UInt,
    )

    data class FakeLaneRs3PenTransportConfig(
        var channel: String,
        var pqMode: String,
        var enforceSocketCap: Boolean,
        var maxActiveSockets: UInt,
        var maxPendingOpens: UInt,
        var allowLoopbackDirect: Boolean,
        var enforceRelayAllowlist: Boolean,
        var directHintsPath: String? = null,
        var futureKeepaliveMs: ULong = 15_000uL,
    )

    data class FakeLaneRs3NativeClientConfig(
        var conversationsDbPath: String,
        var shellStorePath: String?,
        var engine: String,
        var conversationCache: String,
        var shellCache: String,
        var penTransport: FakeLaneRs3PenTransportConfig,
        var futureExtraFlag: Boolean = false,
    )

    data class FakeImmutablePenTransportConfig(
        val channel: String,
        val pqMode: String,
        val enforceSocketCap: Boolean,
        val maxActiveSockets: UInt,
        val maxPendingOpens: UInt,
        val allowLoopbackDirect: Boolean,
        val enforceRelayAllowlist: Boolean,
        val directHintsPath: String? = null,
    )

    data class FakeImmutableNativeClientConfig(
        val conversationsDbPath: String,
        val shellStorePath: String?,
        val engine: String,
        val conversationCache: String,
        val shellCache: String,
        val penTransport: FakeImmutablePenTransportConfig,
    )

    data class RpcResponseReceived(
        val environmentId: String,
        val requestId: String,
        val method: String,
        val ok: Boolean,
        val resultJson: String?,
        val errorCode: Long?,
        val errorMessage: String?,
        val revision: Long,
    )

    data class RpcResponseReceivedWithStringCode(
        val environmentId: String,
        val requestId: String,
        val method: String,
        val ok: Boolean,
        val resultJson: String?,
        val errorCode: String?,
        val errorMessage: String?,
        val revision: Long,
    )

    object SymbolicHolder {
        data class RpcResponseReceived(
            val environmentId: String,
            val requestId: String,
            val method: String,
            val ok: Boolean,
            val resultJson: String?,
            val errorCode: String?,
            val errorMessage: String?,
            val revision: Long,
        )
    }

    object LegacyHolder {
        data class RpcResponseReceived(
            val environmentId: String,
            val requestId: String,
            val method: String,
            val ok: Boolean,
            val resultJson: String?,
            val errorCode: Long?,
            val revision: Long,
        )
    }

    private class FakeLifecycleOwner : androidx.lifecycle.LifecycleOwner {
        private val registry = androidx.lifecycle.LifecycleRegistry(this)
        override val lifecycle: androidx.lifecycle.Lifecycle get() = registry
    }

    private fun utcMs(year: Int, monthZeroBased: Int, day: Int, hour: Int, minute: Int): Long =
        Calendar.getInstance(TimeZone.getTimeZone("UTC")).apply {
            clear()
            set(year, monthZeroBased, day, hour, minute, 0)
        }.timeInMillis

    private fun channel(value: Float): Double {
        val c = value.toDouble()
        return if (c <= 0.04045) c / 12.92 else ((c + 0.055) / 1.055).pow(2.4)
    }

    private fun luminance(color: Color): Double =
        0.2126 * channel(color.red) + 0.7152 * channel(color.green) + 0.0722 * channel(color.blue)

    private fun contrast(a: Color, b: Color): Double {
        val la = luminance(a)
        val lb = luminance(b)
        return (max(la, lb) + 0.05) / (min(la, lb) + 0.05)
    }
}
