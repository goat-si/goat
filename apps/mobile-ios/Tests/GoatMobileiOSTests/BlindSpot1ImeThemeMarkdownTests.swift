import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class BlindSpot1ImeThemeMarkdownTests: XCTestCase {
    private static var sourcesRootURL: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
            .appendingPathComponent("Sources")
    }

    private func readSource(_ relativePath: String) throws -> String {
        let url = Self.sourcesRootURL.appendingPathComponent(relativePath)
        return try String(contentsOf: url, encoding: .utf8)
    }

    // MARK: - 1. P0-01 Korean Hangul IME Send Syllable Drop & Placeholder Overlap

    func testP001KoreanHangulImeSyncNeverDropsSyllableOrOverlapsPlaceholder() throws {
        // Active Hangul composition ("네" and "확인" with marked final syllable) must immediately
        // hide the placeholder and sync text so Send enables and never truncates "확인" -> "확".
        let singleSyllable = ComposerIMESyncEngine.handleTextChange(viewText: "네", hasMarkedText: true)
        XCTAssertEqual(singleSyllable.syncedText, "네")
        XCTAssertTrue(singleSyllable.hidePlaceholder)

        let twoSyllable = ComposerIMESyncEngine.handleTextChange(viewText: "확인", hasMarkedText: true)
        XCTAssertEqual(twoSyllable.syncedText, "확인")
        XCTAssertTrue(twoSyllable.hidePlaceholder)

        // SwiftUI re-render with unchanged lastSyncedText must NOT overwrite active IME composition.
        let rerenderAction = ComposerIMESyncEngine.resolveExternalTextUpdate(
            bindingText: "확인",
            viewText: "확인",
            lastSyncedText: "확인",
            hasMarkedText: true
        )
        XCTAssertEqual(rerenderAction, .noop)

        // When Send clears draftText to "" while markedTextRange != nil, the editor must unmark and clear.
        let clearAfterSend = ComposerIMESyncEngine.resolveExternalTextUpdate(
            bindingText: "",
            viewText: "확인",
            lastSyncedText: "확인",
            hasMarkedText: true
        )
        XCTAssertEqual(clearAfterSend, .unmarkAndSetText(""))

        // Pressing hardware Return in `.send` mode with active Hangul composition commits "확인"
        // instead of dropping the final syllable.
        let commitSend = ComposerIMESyncEngine.commitOnSend(viewText: "확인", hasMarkedText: true)
        XCTAssertEqual(commitSend.committedText, "확인")
        XCTAssertTrue(commitSend.shouldUnmark)

        // Placeholder must stay hidden whenever viewText is non-empty or IME text is marked.
        XCTAssertTrue(ComposerIMESyncEngine.shouldHidePlaceholder(viewText: "네", bindingText: "", hasMarkedText: true))
        XCTAssertFalse(ComposerIMESyncEngine.shouldHidePlaceholder(viewText: "", bindingText: "", hasMarkedText: false))

        // Verify ComposerTextEditor.swift no longer early-returns before syncing text/placeholder.
        let source = try readSource("Features/Thread/ComposerTextEditor.swift")
        XCTAssertTrue(source.contains("ComposerIMESyncEngine"))
        XCTAssertFalse(
            source.contains("func textViewDidChange(_ textView: UITextView) {\n            guard textView.markedTextRange == nil else { return }"),
            "textViewDidChange must not return early while markedTextRange != nil"
        )
    }

    // MARK: - 2. P0-02 Dark-Mode Invisible Bot User Bubble Across All 6 Palettes

    func testP002GoatBotPersonMessageColorsPassWCAGAAAcrossAllSixDarkAndLightPalettes() {
        for theme in GoatThemePaletteID.allCases {
            let darkPalette = theme.darkPalette
            XCTAssertTrue(darkPalette.isDark, "\(theme.rawValue) dark palette must report isDark == true")
            let darkColors = GoatBotPersonMessageColors(palette: darkPalette)
            XCTAssertEqual(darkColors.fillHex.hexString, "#3B3C3F", "\(theme.rawValue) dark bubble fill must not fall back to light #15171B")
            XCTAssertEqual(darkColors.inkHex.hexString, "#F1F2F5", "\(theme.rawValue) dark bubble ink")
            XCTAssertGreaterThanOrEqual(
                darkColors.inkHex.contrastRatio(against: darkColors.fillHex),
                4.5,
                "\(theme.rawValue) dark user bubble ink/fill contrast must pass WCAG AA"
            )
            XCTAssertGreaterThan(
                darkColors.fillHex.contrastRatio(against: theme.darkQuad.canvas),
                1.3,
                "\(theme.rawValue) dark user bubble must be clearly distinct from dark canvas (not 1.00:1 invisible)"
            )

            let lightPalette = theme.lightPalette
            XCTAssertFalse(lightPalette.isDark, "\(theme.rawValue) light palette must report isDark == false")
            let lightColors = GoatBotPersonMessageColors(palette: lightPalette)
            XCTAssertEqual(lightColors.fillHex.hexString, "#15171B", "\(theme.rawValue) light bubble fill")
            XCTAssertEqual(lightColors.inkHex.hexString, "#FBFCFD", "\(theme.rawValue) light bubble ink")
            XCTAssertGreaterThanOrEqual(
                lightColors.inkHex.contrastRatio(against: lightColors.fillHex),
                4.5,
                "\(theme.rawValue) light user bubble ink/fill contrast must pass WCAG AA"
            )
        }

        // Base palettes
        let baseDark = GoatBotPersonMessageColors(palette: .dark)
        XCTAssertEqual(baseDark.fillHex.hexString, "#3B3C3F")
        XCTAssertGreaterThanOrEqual(baseDark.inkHex.contrastRatio(against: baseDark.fillHex), 4.5)

        let baseLight = GoatBotPersonMessageColors(palette: .light)
        XCTAssertEqual(baseLight.fillHex.hexString, "#15171B")
        XCTAssertGreaterThanOrEqual(baseLight.inkHex.contrastRatio(against: baseLight.fillHex), 4.5)
    }

    // MARK: - 3. P0-11 ThreadReviewCommentSheet Keyboard Avoidance & Scrollability

    func testP011ThreadReviewCommentSheetIsScrollableWithLargeDetentAndSafeAreaSubmitBar() throws {
        XCTAssertGreaterThanOrEqual(ThreadReviewCommentSheetLayout.defaultFraction, 0.75)
        XCTAssertTrue(ThreadReviewCommentSheetLayout.supportsLargeDetent)

        let source = try readSource("Features/Review/ThreadReviewCommentSheet.swift")
        XCTAssertTrue(source.contains("ScrollView"), "ThreadReviewCommentSheet must wrap composer body in a ScrollView")
        XCTAssertTrue(source.contains(".scrollDismissesKeyboard(.interactively)"), "Sheet must support interactive keyboard dismissal")
        XCTAssertTrue(source.contains(".safeAreaInset(edge: .bottom"), "Submit bottom bar must be pinned via safeAreaInset so keyboard never traps it")
        XCTAssertTrue(source.contains(".presentationDetents("), "Sheet must declare large detent support")
    }

    // MARK: - 4. P0-06 LiveHtmlDocumentBuilder Bridge, Chart, KitCSS & P0-04 Details + Currency-Safe Math

    func testP006LiveHtmlDocumentBuilderWiresWindowGoatBridgeChartRuntimeAndKitCSS() {
        let chartFragment = """
        <script src="https://cdn.jsdelivr.net/npm/chart.js"></script>
        <div class="viz-grid"><div class="viz-kpi"><span class="viz-badge">OK</span></div></div>
        <div class="viz-table-wrap"><table class="viz-table"><tr><th>항목</th><th>값</th></tr></table></div>
        <details open><summary>세부 내역</summary><p>가격은 $100-$200 입니다.</p></details>
        <canvas id="c"></canvas>
        <script>new Chart(document.getElementById('c'), { type: 'bar', data: { labels: ['A'], datasets: [{ data: [1] }] } });</script>
        """

        XCTAssertTrue(LiveHtmlDocumentBuilder.needsChartRuntime(chartFragment))
        let rewritten = LiveHtmlDocumentBuilder.rewriteExternalChartScripts(chartFragment)
        XCTAssertFalse(rewritten.contains("cdn.jsdelivr.net/npm/chart.js"), "External Chart.js CDN tag must be stripped")

        let secret = "deadbeef0123456789abcdef01234567"
        let doc = LiveHtmlDocumentBuilder.buildDocument(
            fragment: chartFragment,
            mode: .liveHtml,
            palette: GoatThemePaletteID.stock.darkPalette,
            colorScheme: .dark,
            bridgeSecret: secret,
            isFinal: true
        )

        // Security invariant: secret and messageHandlers must NEVER leak into page world document
        XCTAssertFalse(doc.contains(secret))
        XCTAssertFalse(doc.contains("webkit.messageHandlers"))

        // window.goat bridge present in page world
        XCTAssertTrue(doc.contains("window.goat") || doc.contains("\"goat\""), "window.goat bridge must be installed")
        XCTAssertTrue(doc.contains("sendPrompt"))
        XCTAssertTrue(doc.contains("openLink"))

        // Offline Chart + GoatViz runtime injected lazily
        XCTAssertTrue(doc.contains("goat-viz-chart-runtime"))
        XCTAssertTrue(doc.contains("GoatViz"))

        // Full KitCSS classes + details/summary + horizontal scroll support
        XCTAssertTrue(doc.contains(".viz-table"))
        XCTAssertTrue(doc.contains(".viz-kpi"))
        XCTAssertTrue(doc.contains(".viz-badge"))
        XCTAssertTrue(doc.contains(".viz-tabs"))
        XCTAssertTrue(doc.contains("details"))
        XCTAssertTrue(doc.contains("summary"))
        XCTAssertTrue(doc.contains("word-break:keep-all"))

        // Plain HTML without Chart/GoatViz must NOT inject the 13KB chart runtime
        let plainDoc = LiveHtmlDocumentBuilder.buildDocument(
            fragment: "<p>Hello $100-$200</p>",
            mode: .liveHtml,
            palette: .light,
            colorScheme: .light,
            bridgeSecret: secret,
            isFinal: true
        )
        XCTAssertFalse(plainDoc.contains("goat-viz-chart-runtime"))

        // SVG mode stays 100% script-free
        let svgDoc = LiveHtmlDocumentBuilder.buildDocument(
            fragment: "<svg viewBox=\"0 0 10 10\"><rect width=\"10\" height=\"10\"/></svg>",
            mode: .svg,
            palette: .light,
            colorScheme: .light,
            bridgeSecret: secret,
            isFinal: true
        )
        XCTAssertFalse(svgDoc.contains("<script"))

        // Isolated bridge relays window.goat messages securely
        let bridge = LiveHtmlDocumentBuilder.buildIsolatedBridgeScript(bridgeSecret: secret, enableMcpRelay: true)
        XCTAssertTrue(bridge.contains("goat/open-link"))
        XCTAssertTrue(bridge.contains("goat/send-prompt"))

        // Patch script also injects offline Chart runtime when finalizing chart fragments
        let patch = LiveHtmlDocumentBuilder.buildFragmentPatchScript(
            fragment: chartFragment,
            mode: .liveHtml,
            isFinal: true
        )
        XCTAssertTrue(patch.contains("goat-viz-chart-runtime"))
    }

    func testP004DetailsFoldingAndCurrencySafeMathParsing() {
        let md = """
        <details>
        <summary>상세 로그 보기</summary>
        내부 **중요)**한 내용입니다.
        </details>

        $$
        E = mc^2
        $$

        \\[
        \\sum_{i=1}^{n} i
        \\]

        인라인 수식 $x^2 + y^2$은 성립하고 \\(a + b\\)도 됩니다.

        가격은 $100-$200 사이이고 옵션은 $10/$20 또는 $5 and $10 입니다.
        """

        let blocks = MarkdownBlockParser.parse(md)
        let hasDetails = blocks.contains { block in
            if case .details(_, let summary, let body, _) = block {
                return summary == "상세 로그 보기" && body.contains("**중요)**한")
            }
            return false
        }
        XCTAssertTrue(hasDetails, "MarkdownBlockParser must parse <details><summary> blocks")

        let mathBlocks = blocks.compactMap { block -> String? in
            if case .mathBlock(_, let latex) = block { return latex }
            return nil
        }
        XCTAssertEqual(mathBlocks.count, 2, "Both $$...$$ and \\[...\\] display math blocks must parse")
        XCTAssertTrue(mathBlocks[0].contains("E = mc^2"))
        XCTAssertTrue(mathBlocks[1].contains("\\sum_{i=1}^{n} i"))

        // Inline math with Korean particle
        let mathSpans = InlineMarkdownParser.parse("인라인 수식 $x^2 + y^2$은 성립하고 \\(a + b\\)도 됩니다.")
        XCTAssertTrue(mathSpans.contains(.inlineMath("x^2 + y^2")), "Inline $...$ followed by Korean particle must parse as math")
        XCTAssertTrue(mathSpans.contains(.inlineMath("a + b")), "Inline \\(...\\) followed by Korean particle must parse as math")

        // Currency safety: $100-$200, $10/$20, $5 and $10 must NEVER become inlineMath
        for currencySample in ["가격은 $100-$200 입니다.", "비용 $10/$20", "Between $5 and $10 total", "Total $42.50 only"] {
            let spans = InlineMarkdownParser.parse(currencySample)
            let hasMath = spans.contains { if case .inlineMath = $0 { return true } else { return false } }
            XCTAssertFalse(hasMath, "Currency sample must NOT be parsed as math: \(currencySample) -> \(spans)")
        }
    }

    // MARK: - 5. P0-12/13/14 Dynamic Type, >=12pt Floor & Korean Date Formatters

    func testP012AndP013TypographyFloorAndZeroSub12ptViolationsInOwnedViews() throws {
        // Every GoatTypographyRole must never scale below 12pt at any DynamicTypeSize
        for role in GoatTypographyRole.allCases {
            for dt in DynamicTypeSize.allCases {
                let pt = GoatTypography.scaledPointSize(for: role, dynamicTypeSize: dt)
                XCTAssertGreaterThanOrEqual(pt, 12, "\(role) at \(dt) must stay >= 12pt")
            }
        }
        // Korean locale promotes medium -> semibold (>= 600) and keeps 0 tracking
        let ko = Locale(identifier: "ko_KR")
        XCTAssertEqual(GoatTypography.resolvedWeight(for: .rowTitle, locale: ko), .semibold)
        XCTAssertEqual(GoatTypography.resolvedWeight(for: .pill, locale: ko), .semibold)
        XCTAssertEqual(GoatTypography.tracking(for: .body, locale: ko), 0)

        // GoatTokens.Typography must use Dynamic Type text styles (not hardcoded fixed Font.system(size:))
        let tokensSource = try readSource("DesignSystem/GoatTokens.swift")
        XCTAssertFalse(tokensSource.contains("public static let body = Font.system(size: 15"), "GoatTokens.Typography must use Dynamic Type scaling")

        // INV-07: Owned views must have zero sub-12pt (.system(size: 8..11) or .caption2) text violations
        let auditedFiles = [
            "DesignSystem/GoatBrandGlyph.swift",
            "Features/Usage/UsageChartViews.swift",
            "Features/Review/ThreadReviewCommentSheet.swift",
            "Features/Library/NoteDetailView.swift",
            "Features/PullRequests/PullRequestActivityContentView.swift",
            "Features/PullRequests/PullRequestIdentityHeaderView.swift",
            "Features/PullRequests/PullRequestOverviewContentView.swift",
            "Features/PullRequests/PullRequestsListFiltersView.swift",
            "Features/PullRequests/PullRequestFilesSheetView.swift",
        ]
        let sub12Regex = try NSRegularExpression(pattern: #"\.font\(\.system\(size:\s*(?:[0-9]|1[01])\b|\.font\(\.caption2\)"#)
        for file in auditedFiles {
            let content = try readSource(file)
            let range = NSRange(content.startIndex..<content.endIndex, in: content)
            let matches = sub12Regex.matches(in: content, range: range)
            XCTAssertEqual(matches.count, 0, "INV-07 sub-12pt violation found in \(file)")
        }
    }

    func testP014KoreanDateFormattersEliminateMixedKoreanEnglishStrings() {
        let ko = Locale(identifier: "ko_KR")
        let en = Locale(identifier: "en_US")
        var gmtCal = Calendar(identifier: .gregorian)
        gmtCal.timeZone = TimeZone(secondsFromGMT: 0)!
        let refDate = gmtCal.date(from: DateComponents(year: 2026, month: 12, day: 20, hour: 15, minute: 20))!
        let yesterday = gmtCal.date(byAdding: .day, value: -1, to: refDate)!

        // GoatBotClock dayLabel localized in Korean vs English
        let koClock = GoatBotClock(calendar: gmtCal, locale: ko)
        XCTAssertEqual(koClock.dayLabel(refDate, now: refDate), "오늘")
        XCTAssertEqual(koClock.dayLabel(yesterday, now: refDate), "어제")

        let enClock = GoatBotClock(calendar: gmtCal, locale: en)
        XCTAssertEqual(enClock.dayLabel(refDate, now: refDate), "Today")
        XCTAssertEqual(enClock.dayLabel(yesterday, now: refDate), "Yesterday")

        // UsageFormatting locale-aware dates (never "Sun, Dec 20, 2026" in Korean)
        let koLong = UsageFormatting.formatDayLong("2026-12-20", locale: ko)
        XCTAssertFalse(koLong.contains("Dec"), "Korean long date must not use English month name: \(koLong)")
        XCTAssertFalse(koLong.contains("Sun"), "Korean long date must not use English weekday: \(koLong)")
        XCTAssertTrue(koLong.contains("2026") && koLong.contains("20"))

        let koShort = UsageFormatting.formatDayShort("2026-12-20", locale: ko)
        XCTAssertFalse(koShort.contains("Dec"), "Korean short date must not use English month name: \(koShort)")
        XCTAssertTrue(koShort.contains("12") && koShort.contains("20"))

        // English default preserved
        XCTAssertEqual(UsageFormatting.formatDayShort("2026-12-20", locale: en), "Dec 20")
        XCTAssertEqual(UsageFormatting.formatDayLong("2026-12-20", locale: en), "Sun, Dec 20, 2026")

        // Usage hour label localized in Korean vs English
        let koHour = GoatDateFormatters.shortHour(refDate, locale: ko, timeZone: gmtCal.timeZone)
        XCTAssertFalse(koHour.contains("PM"), "Korean hour must not contain English PM: \(koHour)")

        // Updated relative label never concatenates English "Updated " with Korean text
        let koUpdated = GoatDateFormatters.updatedRelativeLabel("5분 전", locale: ko)
        XCTAssertFalse(koUpdated.contains("Updated"), "Korean updated label must not mix English 'Updated': \(koUpdated)")
        XCTAssertTrue(koUpdated.contains("5분 전"))
    }

    // MARK: - 6. P0-15/16 & P0-03/05 Attachments, Notes/PR Markdown, Table Alignment & PR Dark Badges

    func testP015AssistantAndToolAttachmentsAreRenderedInThreadMessageComponents() throws {
        let imageAtt = ThreadMessageAttachment(
            id: "att_1",
            kind: .image,
            name: "diagram.png",
            mimeType: "image/png",
            sizeBytes: 4096
        )
        let inlineAtt = ThreadMessageAttachment(
            id: "att_inline",
            kind: .image,
            name: "inline.png",
            mimeType: "image/png",
            sizeBytes: 1024
        )
        for role in [ThreadMessageRole.assistant, .tool, .system, .user] {
            let msg = ThreadMessageItem(
                id: "m_\(role.rawValue)",
                role: role,
                authorLabel: role.rawValue,
                body: "See attached",
                timestampLabel: "10:00",
                isStreaming: false,
                attachments: [imageAtt, inlineAtt],
                inlineAttachmentIDs: ["att_inline"]
            )
            let visible = ThreadMessageCardView.visibleAttachments(for: msg)
            XCTAssertEqual(visible.map(\.id), ["att_1"], "Role \(role) must render non-inline attachments")
        }

        let source = try readSource("Features/Thread/ThreadMessageComponents.swift")
        XCTAssertFalse(
            source.contains("if message.role == .system {\n                messageBodyContent(isMutedProse: true, insideBorderedSurface: false)\n                    .threadMessageAttachments(message.attachments, threadRef: activeThreadRef)\n            } else {\n                messageBodyContent(isMutedProse: false, insideBorderedSurface: false)\n            }"),
            "flatCanvasBody must attach .threadMessageAttachments for assistant and tool messages too"
        )
    }

    func testP003NotesAndPRViewsUseKoreanSafeMarkdownNotLocalizedStringKey() throws {
        // Notes must render Markdown via ThreadMarkdownRendererView, not plain Text(viewModel.body)
        let noteSource = try readSource("Features/Library/NoteDetailView.swift")
        XCTAssertTrue(noteSource.contains("ThreadMarkdownRendererView"), "NoteDetailView must render markdown")
        XCTAssertFalse(noteSource.contains("Text(viewModel.body)"), "NoteDetailView must not render raw plain text")

        // PR views must NOT pass untrusted markdown through LocalizedStringKey or Foundation AttributedString(markdown:)
        let prFiles = [
            "Features/PullRequests/PullRequestActivityContentView.swift",
            "Features/PullRequests/PullRequestOverviewContentView.swift",
            "Features/PullRequests/PullRequestReviewRouteScreens.swift",
            "Features/PullRequests/PullRequestGuideView.swift",
        ]
        for file in prFiles {
            let content = try readSource(file)
            XCTAssertFalse(content.contains("LocalizedStringKey("), "\(file) must not use LocalizedStringKey for Markdown")
            XCTAssertFalse(content.contains("AttributedString(markdown:"), "\(file) must not use strict CommonMark AttributedString(markdown:)")
        }

        // Korean particles directly after punctuation inside bold/underscore/URL must parse cleanly
        let cjkCases = [
            "**하느냐?**가 중요합니다",
            "**장점)**은 명확합니다",
            "**12시...:**가 시작입니다",
            "__결론__은 간단합니다",
        ]
        for sample in cjkCases {
            let spans = InlineMarkdownParser.parse(sample)
            let hasBold = spans.contains { if case .bold = $0 { return true } else { return false } }
            let joined = spans.map { span -> String in
                switch span {
                case .text(let s), .bold(let s), .italic(let s), .boldItalic(let s),
                     .strikethrough(let s), .inlineCode(let s), .inlineMath(let s): return s
                case .link(let l, _), .boldLink(let l, _), .threadReference(let l, _): return l
                }
            }.joined()
            XCTAssertTrue(hasBold, "Expected bold span for Korean particle case: \(sample) -> \(spans)")
            XCTAssertFalse(joined.contains("**") || joined.contains("__"), "Raw emphasis markers leaked for: \(sample) -> \(joined)")
        }

        // Bare URL must stop before trailing Korean particle ("에서")
        let urlSpans = InlineMarkdownParser.parse("문서는 https://goat.si/docs에서 확인하세요.")
        XCTAssertTrue(
            urlSpans.contains(.link(label: "https://goat.si/docs", urlString: "https://goat.si/docs")),
            "Bare URL must stop before Hangul particle: \(urlSpans)"
        )

        // PR description parser must ignore task checkboxes inside fenced code blocks
        let prBody = """
        - [ ] **확인)**은 필수
        ```markdown
        - [ ] 코드 블록 안의 체크박스
        ```
        - [x] 완료됨
        """
        let segments = PullRequestMarkdownDescriptionParser.parse(prBody)
        let taskIndices = segments.compactMap { seg -> Int? in
            if case .taskItem(let lineIndex, _, _) = seg { return lineIndex }
            return nil
        }
        XCTAssertEqual(taskIndices, [0, 4], "Only checkboxes outside code fences may be toggleable task items")
    }

    func testP005MarkdownTablePipeInCodeAlignmentsAndSynchronizedColumnWidths() {
        let md = """
        | 항목 | 타입 | 점수 |
        | :--- | :---: | ---: |
        | 길이 긴 한국어 셀 이름 | `string | number` | 99.5 |
        | 짧음 | `bool` | 100 |
        """

        let blocks = MarkdownBlockParser.parse(md)
        guard case .table(_, let headers, let rows)? = blocks.first else {
            return XCTFail("Expected .table block, got: \(blocks)")
        }
        let alignments = MarkdownBlockParser.parseTableAlignments(in: md).first ?? []
        XCTAssertEqual(headers, ["항목", "타입", "점수"])
        XCTAssertEqual(alignments, [.leading, .center, .trailing])
        XCTAssertEqual(rows.count, 2)
        XCTAssertEqual(rows[0].count, 3, "Pipe inside inline backticks must NOT split table cells")
        XCTAssertEqual(rows[0][1], "`string | number`")

        // Synchronized column widths must produce one shared width per column in [96, 220]
        let widths = MarkdownTableColumnLayout.columnWidths(headers: headers, rows: rows)
        XCTAssertEqual(widths.count, 3)
        for w in widths {
            XCTAssertGreaterThanOrEqual(w, MarkdownTableColumnLayout.minColumnWidth)
            XCTAssertLessThanOrEqual(w, MarkdownTableColumnLayout.maxColumnWidth)
        }
        XCTAssertGreaterThan(widths[0], widths[2], "Wide Korean text column should be wider than short numeric column")
    }

    func testP016PullRequestDarkAndLightTintedBadgesPassWCAGAAAcrossAllSixPalettes() throws {
        let states: [(PrState, Bool)] = [
            (.open, false),
            (.open, true),
            (.draft, true),
            (.merged, false),
            (.closed, false),
        ]

        let allPalettes: [(String, GoatColorPalette)] =
            GoatThemePaletteID.allCases.flatMap { theme in
                [("\(theme.rawValue).light", theme.lightPalette), ("\(theme.rawValue).dark", theme.darkPalette)]
            } + [("base.light", .light), ("base.dark", .dark)]

        for (label, palette) in allPalettes {
            for (state, isDraft) in states {
                let colors = palette.prStatusBadgeColors(state: state, isDraft: isDraft)
                let ratio = colors.foreground.contrastRatio(against: colors.background)
                XCTAssertGreaterThanOrEqual(
                    ratio,
                    4.5,
                    "\(label) PR badge (\(state.rawValue), draft=\(isDraft)) contrast \(ratio) < 4.5:1 (fg=\(colors.foreground.hexString), bg=\(colors.background.hexString))"
                )
            }

            // Label pills must also keep foreground readable against pill background
            for hex in [nil, "FF7B86", "115EA6", "FCD34D", "0F6D43", "C1AFFF"] {
                let dotHex = hex.flatMap { UInt32($0, radix: 16).map(GoatHexColor.init(hex:)) }
                let bg = palette.prLabelBadgeBackground(dotHex: dotHex)
                let ratio = palette.foreground.contrastRatio(against: bg)
                XCTAssertGreaterThanOrEqual(
                    ratio,
                    4.5,
                    "\(label) PR label pill (dot=\(hex ?? "nil")) contrast \(ratio) < 4.5:1"
                )
            }
        }

        // Source verification: PR status & label badges must not use raw failing 0.14 opacity washes
        let identitySource = try readSource("Features/PullRequests/PullRequestIdentityHeaderView.swift")
        XCTAssertFalse(identitySource.contains(".background(tint.opacity(0.14))"))
        XCTAssertTrue(identitySource.contains("prStatusBadgeColors"))

        let sharedSource = try readSource("Features/PullRequests/PullRequestsSharedComponents.swift")
        XCTAssertFalse(sharedSource.contains(".background(dotColor.opacity(0.14))"))
        XCTAssertTrue(sharedSource.contains("prLabelBadgeBackground"))
    }

    // MARK: - 7. C-Gate Round 1 Regression Proofs (Streaming Unclosed Blocks, Prefilled Drafts, Bridge & Table Cache)

    func testCGateUnclosedDetailsAndDisplayMathNeverHangAndSplitPrefixStaysBalanced() {
        // Every unclosed/malformed starter must terminate cleanly as plain paragraph(s) without infinite looping.
        let unclosedCases = [
            "<details>\n<summary>Streaming...</summary>\npartial body",
            "<details open\nunclosed tag",
            "$$\nE = mc^2",
            "\\[\n\\sum i",
            "$$$$",
            "\\[\\]",
            "$$100 budget",
            "Intro line\n<details>\nunclosed",
        ]
        for sample in unclosedCases {
            let blocks = MarkdownBlockParser.parse(sample)
            XCTAssertFalse(blocks.isEmpty, "Unclosed sample must parse cleanly into fallback block(s): \(sample)")
        }

        // splitStablePrefixAndTail must NOT split on blank lines inside open <details> or $$ blocks.
        let multiParagraphDetails = """
        Intro

        <details>
        <summary>Logs</summary>
        First paragraph

        Second paragraph
        </details>
        """
        let split = MarkdownBlockParser.splitStablePrefixAndTail(multiParagraphDetails)
        XCTAssertFalse(
            split.stablePrefix.contains("<details>") && !split.stablePrefix.contains("</details>"),
            "splitStablePrefixAndTail must never split inside an open <details> block: prefix=\(split.stablePrefix)"
        )

        let multiLineMath = "Intro\n\n$$\na = 1\n\nb = 2\n$$"
        let mathSplit = MarkdownBlockParser.splitStablePrefixAndTail(multiLineMath)
        XCTAssertFalse(
            mathSplit.stablePrefix.contains("$$") && mathSplit.stablePrefix.components(separatedBy: "$$").count == 2,
            "splitStablePrefixAndTail must never split inside an open $$ math block"
        )
    }

    func testCGateComposerPrefilledDraftPopulatesOnMount() throws {
        // Even if lastSyncedText == bindingText, an unpopulated UITextView ("") with hasMarkedText == false
        // must receive `.setText(bindingText)` so prefilled/restored drafts are never wiped blank.
        let mountAction = ComposerIMESyncEngine.resolveExternalTextUpdate(
            bindingText: "Fix failing checks",
            viewText: "",
            lastSyncedText: "Fix failing checks",
            hasMarkedText: false
        )
        XCTAssertEqual(mountAction, .setText("Fix failing checks"))

        let source = try readSource("Features/Thread/ComposerTextEditor.swift")
        XCTAssertTrue(source.contains("view.text = text"), "makeUIView must initialize view.text from binding")
    }

    func testCGateLiveHtmlSendPromptParsingAndCrossWorldDelegation() {
        let parsed = LiveHtmlSecurityPolicy.parseMcpAppMessage([
            "jsonrpc": "2.0",
            "method": "goat/send-prompt",
            "params": ["prompt": "  Explain this chart  "],
        ])
        XCTAssertEqual(parsed, .sendPrompt("Explain this chart"))

        let emptyPrompt = LiveHtmlSecurityPolicy.parseMcpAppMessage([
            "jsonrpc": "2.0",
            "method": "goat/send-prompt",
            "params": ["prompt": "   "],
        ])
        XCTAssertNil(emptyPrompt)

        let bridgeScript = LiveHtmlDocumentBuilder.buildGoatBridgeScript(colorScheme: .dark)
        XCTAssertTrue(bridgeScript.contains("getAttribute(\"data-theme\")"), "window.goat.theme must read DOM attribute across worlds")
        XCTAssertTrue(bridgeScript.contains("document.addEventListener(\"click\""), "Tab switching must be document-delegated across worlds")
    }

    func testCGateTableAlignmentsWorkWithPrecomputedBlocksAndAfterDetailsOrCappedTables() {
        let md = """
        <details>
        <summary>Hidden table</summary>

        | Inner | Col |
        | :---: | ---: |
        | a | 1 |

        </details>

        | Metric | Score |
        | :--- | ---: |
        | Latency | 12ms |
        """
        let blocks = MarkdownBlockParser.parse(md)
        let alignments = MarkdownBlockParser.parseTableAlignments(in: md)
        XCTAssertEqual(alignments, [[.leading, .trailing]], "Table inside <details> must not shift outer table alignment ordinal")

        // Precomputed-blocks surface lookup via cachedTableAlignments
        let outerTable = blocks.compactMap { block -> ([String], [[String]])? in
            if case .table(_, let h, let r) = block { return (h, r) }
            return nil
        }.first
        XCTAssertNotNil(outerTable)
        if let (headers, rows) = outerTable {
            XCTAssertEqual(
                MarkdownBlockParser.cachedTableAlignments(headers: headers, rows: rows),
                [.leading, .trailing]
            )
        }
    }
}
