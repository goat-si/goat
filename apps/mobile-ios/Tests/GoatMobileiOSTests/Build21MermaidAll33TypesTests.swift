import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class Build21MermaidAll33TypesTests: XCTestCase {
    // JUN's exact Korean gantt Mermaid diagram from iOS Build 20 feedback.
    static let junKoreanGantt = """
    gantt
        title 신규 기능 출시 일정
        dateFormat YYYY-MM-DD
        section 기획 및 디자인
        요구사항 정의 :done, a1, 2026-04-01, 5d
        UI/UX 시안 완료 :done, a2, after a1, 7d
        section 개발
        백엔드 API 구축 :active, b1, after a2, 10d
        프론트엔드 연동 :b2, after b1, 8d
        section 배포
        최종 출시 :milestone, m1, after b2, 0d
    """

    static let all33DiagramSamples: [(type: MermaidDiagramType, source: String)] = [
        (.flowchart, """
        flowchart TD
            A[Start] --> B{Decision}
            B -->|Yes| C[Ship]
            B -->|No| D[Iterate]
        """),
        (.sequence, """
        sequenceDiagram
            participant Alice
            participant Bob
            Alice->>Bob: Hello Bob
            Bob-->>Alice: Hi Alice
        """),
        (.classDiagram, """
        classDiagram
            class Animal {
                +String name
                +speak()
            }
            class Dog
            Animal <|-- Dog
        """),
        (.state, """
        stateDiagram-v2
            [*] --> Idle
            Idle --> Running : start
            Running --> [*]
        """),
        (.erDiagram, """
        erDiagram
            USER ||--o{ ORDER : places
            ORDER ||--|{ LINE_ITEM : contains
        """),
        (.pie, """
        pie title Language Share
            "Swift" : 45
            "Rust" : 35
            "TypeScript" : 20
        """),
        (.gantt, junKoreanGantt),
        (.gitGraph, """
        gitGraph
            commit
            branch feature
            checkout feature
            commit
            checkout main
            merge feature
        """),
        (.mindmap, """
        mindmap
            root((GOAT 2))
                iOS
                    SwiftUI
                    JavaScriptCore
                Android
        """),
        (.timeline, """
        timeline
            title GOAT 2 Milestones
            2025 : Architecture
            2026 : Native Mobile Launch
        """),
        (.journey, """
        journey
            title Morning Routine
            section Home
                Make coffee: 5: Me
                Read threads: 4: Me
        """),
        (.xyChart, """
        xychart-beta
            title "Weekly Velocity"
            x-axis [Mon, Tue, Wed, Thu, Fri]
            bar [12, 18, 15, 22, 19]
        """),
        (.quadrantChart, """
        quadrantChart
            title Priority Matrix
            x-axis Low Effort --> High Effort
            y-axis Low Impact --> High Impact
            Pele Engine: [0.25, 0.90]
            Polish: [0.40, 0.70]
        """),
        (.requirement, """
        requirementDiagram
            requirement offline_mermaid {
                id: 1
                text: "Render all 33 Mermaid types offline."
                risk: low
                verifymethod: inspection
            }
        """),
        (.c4, """
        C4Context
            Person(user, "User")
            System(goat, "GOAT 2 Mobile")
            Rel(user, goat, "Views diagrams")
        """),
        (.sankey, """
        sankey-beta
            Source,Parser,10
            Parser,Layout,10
            Layout,SVG,10
        """),
        (.block, """
        block-beta
            a["Parser"] b["Layout"] c["SVG"]
            a --> b
            b --> c
        """),
        (.packet, """
        packet-beta
            0-15: "Source Port"
            16-31: "Destination Port"
        """),
        (.kanban, """
        kanban
            todo[Todo]
                t1[Audit Mermaid]
            done[Done]
                t2[Bundle Pele 1.8.0]
        """),
        (.architecture, """
        architecture-beta
            service app(server)[iOS App]
            service engine(database)[Pele Engine]
            app:R -- L:engine
        """),
        (.radar, """
        radar-beta
            axis speed["Speed"], coverage["Coverage"], offline["Offline"]
            curve pele{9, 10, 10}
        """),
        (.treemap, """
        treemap-beta
        "Mermaid"
            "Core": 6
            "Extended": 27
        """),
        (.info, """
        info
        """),
        (.agentflow, """
        agentflow-beta
            A[Planner] --> B[Renderer]
        """),
        (.usecase, """
        usecase-beta
            actor User
            User --> "View Gantt"
        """),
        (.railroad, """
        railroad-ebnf-beta
            expr = "a" | "b" ;
        """),
        (.treeView, """
        treeView-beta
            "Sources"
                "MermaidPeleEngine.swift"
                "MermaidDiagramView.swift"
        """),
        (.venn, """
        venn-beta
            set A["SwiftUI"]:10
            set B["JavaScriptCore"]:10
            union A,B:4
        """),
        (.cynefin, """
        cynefin-beta
            clear
                "Known syntax"
            complex
                "Custom layouts"
        """),
        (.wardley, """
        wardley-beta
            title Diagram Stack
            component UI [0.80, 0.65]
            component Pele [0.45, 0.80]
            UI -> Pele
        """),
        (.swimlane, """
        swimlane-beta
            subgraph User
                A[Open Thread]
            end
            subgraph Engine
                B[Render SVG]
            end
            A --> B
        """),
        (.ishikawa, """
        ishikawa-beta
            "Offline Preview"
                "Parser"
                    "Missing Types"
                "Renderer"
                    "No JS Engine"
        """),
        (.eventmodeling, """
        eventmodeling
            tf 01 ui ThreadView
            tf 02 cmd RenderMermaid
            tf 03 evt SvgRendered
        """),
    ]

    // MARK: - 1. Bundled Pele 1.8.0 Resource Verification

    func testBundledPeleScriptResourceExistsInModuleBundle() throws {
        let url = try XCTUnwrap(
            MermaidPeleEngine.bundledPeleScriptURL(),
            "pele-mermaid-1.8.0.js.txt must be bundled in GoatMobileiOSCore Bundle.module"
        )
        XCTAssertEqual(url.lastPathComponent, "pele-mermaid-1.8.0.js.txt")
        let contents = try String(contentsOf: url, encoding: .utf8)
        XCTAssertGreaterThan(contents.utf8.count, 600_000)
        XCTAssertTrue(contents.hasPrefix("/*! Pele 1.8.0 | MIT License"))
    }

    // MARK: - 2. JUN's Korean Gantt Regression Proof

    func testJunKoreanGanttRendersViaJavaScriptCoreWithKoreanLabels() async throws {
        // Confirm why Build 20 failed: the hand-rolled Swift parser falls back on gantt.
        let legacyParsed = MermaidParser.parse(Self.junKoreanGantt)
        XCTAssertTrue(legacyParsed.isFallback)
        XCTAssertEqual(MermaidDiagramType.detect(from: Self.junKoreanGantt), .gantt)

        let engine = MermaidPeleEngine()
        let result = await engine.render(Self.junKoreanGantt)

        guard case .ready(let diagram) = result else {
            return XCTFail("Expected Korean gantt diagram to render via Pele, got: \(result)")
        }

        XCTAssertEqual(diagram.diagramType, .gantt)
        XCTAssertEqual(diagram.mermaidType, "gantt")
        XCTAssertTrue(diagram.svg.contains("<svg"))
        XCTAssertTrue(diagram.svg.contains("</svg>"))
        XCTAssertGreaterThan(diagram.width, 0)
        XCTAssertGreaterThan(diagram.height, 0)
        XCTAssertTrue(diagram.svg.contains("신규 기능 출시 일정"))
        XCTAssertTrue(diagram.svg.contains("요구사항 정의"))
        XCTAssertTrue(diagram.svg.contains("최종 출시"))
        XCTAssertFalse(diagram.svg.contains("<foreignObject"))
        XCTAssertFalse(diagram.svg.contains("<script"))

        XCTAssertEqual(
            MermaidDiagramView.resolvedDiagramType(
                parsed: legacyParsed,
                source: Self.junKoreanGantt,
                peleResult: result
            ),
            .gantt
        )
    }

    // MARK: - 3. ALL 33 Mermaid Diagram Types Coverage

    func testAll33MermaidDiagramTypesDetectAndRenderValidSVG() async throws {
        XCTAssertEqual(MermaidDiagramType.allSupportedTypes.count, 33)
        let coveredTypes = Set(Self.all33DiagramSamples.map(\.type))
        XCTAssertEqual(coveredTypes, Set(MermaidDiagramType.allSupportedTypes))
        XCTAssertEqual(Self.all33DiagramSamples.count, 33)

        let engine = MermaidPeleEngine()

        for sample in Self.all33DiagramSamples {
            XCTAssertEqual(
                MermaidDiagramType.detect(from: sample.source),
                sample.type,
                "MermaidDiagramType.detect failed for \(sample.type.rawValue)"
            )

            let result = await engine.render(sample.source)
            guard case .ready(let diagram) = result else {
                XCTFail("Pele failed to render \(sample.type.rawValue): \(result)")
                continue
            }

            XCTAssertEqual(
                diagram.diagramType,
                sample.type,
                "Pele returned unexpected diagram type for \(sample.type.rawValue)"
            )
            XCTAssertTrue(
                diagram.svg.contains("<svg") && diagram.svg.contains("</svg>"),
                "Invalid SVG markup for \(sample.type.rawValue)"
            )
            XCTAssertGreaterThan(diagram.width, 0, "Zero width for \(sample.type.rawValue)")
            XCTAssertGreaterThan(diagram.height, 0, "Zero height for \(sample.type.rawValue)")
            XCTAssertFalse(diagram.svg.contains("<script"), "Unexpected <script> in \(sample.type.rawValue)")
            XCTAssertFalse(diagram.svg.contains("<foreignObject"), "Unexpected <foreignObject> in \(sample.type.rawValue)")

            let lightSVG = MermaidPeleEngine.themedSVG(diagram.svg, palette: .light)
            let darkSVG = MermaidPeleEngine.themedSVG(diagram.svg, palette: .dark)
            XCTAssertFalse(
                lightSVG.contains("var(--pele-") || lightSVG.contains("var(--_"),
                "Unresolved CSS variable remained in Light SVG for \(sample.type.rawValue)"
            )
            XCTAssertFalse(
                darkSVG.contains("var(--pele-") || darkSVG.contains("var(--_"),
                "Unresolved CSS variable remained in Dark SVG for \(sample.type.rawValue)"
            )
        }
    }

    // MARK: - 4. Light & Dark Theme Substitution (RN `mermaidSvg.ts` Parity)

    func testThemeVariableSubstitutionMatchesLightAndDarkPalettesAndPreservesLiteralText() async throws {
        let engine = MermaidPeleEngine()
        let result = await engine.render(Self.junKoreanGantt)
        guard case .ready(let diagram) = result else {
            return XCTFail("Expected gantt to render")
        }

        let lightSVG = MermaidPeleEngine.themedSVG(diagram.svg, palette: .light)
        let darkSVG = MermaidPeleEngine.themedSVG(diagram.svg, palette: .dark)

        XCTAssertNotEqual(lightSVG, darkSVG)
        XCTAssertTrue(lightSVG.contains(GoatColorPalette.light.foreground.hexString))
        XCTAssertTrue(lightSVG.contains(GoatColorPalette.light.focus.hexString))
        XCTAssertTrue(lightSVG.contains(GoatColorPalette.light.border.hexString))
        XCTAssertTrue(lightSVG.contains(#"font-family="Helvetica""#))
        XCTAssertTrue(lightSVG.contains(#"rx="4""#))
        XCTAssertFalse(lightSVG.contains("var(--pele-"))
        XCTAssertFalse(lightSVG.contains("var(--_"))

        XCTAssertTrue(darkSVG.contains(GoatColorPalette.dark.foreground.hexString))
        XCTAssertTrue(darkSVG.contains(GoatColorPalette.dark.focus.hexString))
        XCTAssertTrue(darkSVG.contains(GoatColorPalette.dark.border.hexString))
        XCTAssertFalse(darkSVG.contains("var(--pele-"))
        XCTAssertFalse(darkSVG.contains("var(--_"))

        // Attribute-only resolution: literal `var(--pele-fg)` inside <text> must stay untouched.
        let syntheticSVG = """
        <svg viewBox="0 0 120 40" style="--_fg:var(--pele-fg,#111);font:14px sans-serif" fill="var(--_fg)"><rect style="rx:4px" fill="var(--_fg)"/><text>var(--pele-fg)</text></svg>
        """
        let themed = MermaidPeleEngine.themedSVG(syntheticSVG, palette: .dark)
        XCTAssertTrue(themed.contains(#"fill="\#(GoatColorPalette.dark.foreground.hexString)""#))
        XCTAssertTrue(themed.contains(#"rx="4""#))
        XCTAssertTrue(themed.contains("<text>var(--pele-fg)</text>"))

        let withBg = MermaidPeleEngine.withDiagramBackground(themed, color: GoatColorPalette.dark.card.hexString)
        XCTAssertTrue(withBg.contains(#"<rect x="0" y="0" width="120" height="40" fill="\#(GoatColorPalette.dark.card.hexString)"/>"#))

        // Quoted font-family and existing XML entities must never suffer double-sanitization.
        let quotedThemeSVG = """
        <svg viewBox="0 0 120 40" style="--_fg:var(--pele-fg,#111);font:14px sans-serif;font-family:var(--pele-font,sans-serif)" fill="var(--_fg)"><g data-note="A &amp; B var(--_fg)" style="rx:4px"></g></svg>
        """
        var customTheme = MermaidThemeVariables.variables(for: .light)
        customTheme["--pele-font"] = "\"Helvetica Neue\", sans-serif"
        let customThemed = MermaidPeleEngine.mermaidSvgForNative(quotedThemeSVG, theme: customTheme)
        XCTAssertTrue(customThemed.contains(#"font-family="'Helvetica Neue', sans-serif""#))
        XCTAssertFalse(customThemed.contains("&quotHelvetica"))
        XCTAssertTrue(customThemed.contains(#"data-note="A &amp; B \#(GoatColorPalette.light.foreground.hexString)""#))

        // Tap-to-expand must be gated on active LRU slot so evicted Restore taps never hijack fullscreen.
        XCTAssertTrue(MermaidDiagramView.shouldTriggerSVGTapExpand(slotID: "mermaid-svg:1", isSlotActive: true))
        XCTAssertFalse(MermaidDiagramView.shouldTriggerSVGTapExpand(slotID: "mermaid-svg:1", isSlotActive: false))

        // YAML frontmatter and %%{init:...}%% directives must be skipped cleanly during type detection.
        let frontmatterGantt = """
        ---
        title: Release Plan
        ---
        %%{
          init: { "theme": "base" }
        }%%
        %% leading comment
        gantt
            section Launch
            Ship :a1, 2026-05-01, 3d
        """
        XCTAssertEqual(MermaidDiagramType.detect(from: frontmatterGantt), .gantt)
    }

    // MARK: - 5. Bounded LRU Cache & Concurrency

    func testLRUCacheEnforcesEntryLimitAndByteLimit() {
        var countCache = MermaidPeleCache(maxEntries: 3, maxBytes: 1_000_000)
        let makeReady: (String) -> MermaidPeleRenderResult = { body in
            .ready(MermaidPeleRenderedDiagram(svg: body, width: 100, height: 100, diagramType: .gantt, mermaidType: "gantt"))
        }

        countCache.set("k1", result: makeReady("<svg>1</svg>"))
        countCache.set("k2", result: makeReady("<svg>2</svg>"))
        countCache.set("k3", result: makeReady("<svg>3</svg>"))
        XCTAssertEqual(countCache.count, 3)

        // Touch k1 so k2 becomes the oldest.
        XCTAssertNotNil(countCache.get("k1"))
        countCache.set("k4", result: makeReady("<svg>4</svg>"))

        XCTAssertEqual(countCache.count, 3)
        XCTAssertNil(countCache.get("k2"), "Oldest unaccessed entry must be evicted")
        XCTAssertNotNil(countCache.get("k1"))
        XCTAssertNotNil(countCache.get("k3"))
        XCTAssertNotNil(countCache.get("k4"))

        // Byte budget eviction (UTF-16 count * 2 bytes).
        var byteCache = MermaidPeleCache(maxEntries: 64, maxBytes: 200)
        let chunk50Chars = "<svg>" + String(repeating: "x", count: 39) + "</svg>" // 50 chars = 100 bytes
        byteCache.set("b1", result: makeReady(chunk50Chars))
        byteCache.set("b2", result: makeReady(chunk50Chars))
        XCTAssertEqual(byteCache.totalBytes, 200)

        byteCache.set("b3", result: makeReady(chunk50Chars))
        XCTAssertLessThanOrEqual(byteCache.totalBytes, 200)
        XCTAssertNil(byteCache.get("b1"))
        XCTAssertNotNil(byteCache.get("b2"))
        XCTAssertNotNil(byteCache.get("b3"))

        // Single entry larger than maxBytes is never stored and never blows totalBytes.
        let huge = "<svg>" + String(repeating: "y", count: 150) + "</svg>" // > 300 bytes
        byteCache.set("huge", result: makeReady(huge))
        XCTAssertNil(byteCache.get("huge"))
        XCTAssertLessThanOrEqual(byteCache.totalBytes, 200)
    }

    func testEngineCachesRenderedDiagramsAndHandlesConcurrentRequestsSafely() async {
        let engine = MermaidPeleEngine()
        XCTAssertNil(engine.cachedResult(for: Self.junKoreanGantt))

        let first = await engine.render(Self.junKoreanGantt)
        guard case .ready = first else {
            return XCTFail("Expected ready diagram")
        }
        XCTAssertEqual(engine.cachedResult(for: Self.junKoreanGantt), first)
        let statsAfterFirst = engine.cacheStats()
        XCTAssertEqual(statsAfterFirst.count, 1)
        XCTAssertGreaterThan(statsAfterFirst.totalBytes, 0)

        let subset = Array(Self.all33DiagramSamples.prefix(12))
        await withTaskGroup(of: (MermaidDiagramType, MermaidPeleRenderResult).self) { group in
            for sample in subset {
                group.addTask {
                    (sample.type, await engine.render(sample.source))
                }
            }
            for await (expectedType, result) in group {
                guard case .ready(let diagram) = result else {
                    XCTFail("Concurrent render failed for \(expectedType.rawValue): \(result)")
                    continue
                }
                XCTAssertEqual(diagram.diagramType, expectedType)
            }
        }
    }

    // MARK: - 6. Invalid Syntax, Oversized Input & Missing Resource Safety

    func testInvalidSyntaxEmptyAndOver50KInputReturnCleanErrorWithoutCrashing() async {
        let engine = MermaidPeleEngine()

        let emptyResult = await engine.render("   \n\t  ")
        guard case .error(let emptyMsg) = emptyResult else {
            return XCTFail("Expected error for empty input")
        }
        XCTAssertFalse(emptyMsg.isEmpty)

        let unknownResult = await engine.render("totally-not-mermaid ???")
        guard case .error(let unknownMsg) = unknownResult else {
            return XCTFail("Expected error for unknown Mermaid syntax")
        }
        XCTAssertFalse(unknownMsg.isEmpty)

        let syntaxErrResult = await engine.render("flowchart TD\n    A --> --> B")
        guard case .error(let syntaxMsg) = syntaxErrResult else {
            return XCTFail("Expected error for malformed flowchart syntax")
        }
        XCTAssertFalse(syntaxMsg.isEmpty)

        let seqErrResult = await engine.render("sequenceDiagram\n    Alice ->>")
        guard case .error(let seqErrMsg) = seqErrResult else {
            return XCTFail("Expected error for malformed sequence syntax")
        }
        XCTAssertFalse(seqErrMsg.isEmpty)

        // Over 50,000-character source cap is rejected cleanly without running JS.
        let oversized = "flowchart TD\n" + String(repeating: "A --> B\n", count: 7_000)
        XCTAssertGreaterThan(oversized.count, MermaidPeleEngine.maxSourceCharacters)
        let oversizedResult = await engine.render(oversized)
        guard case .error(let capMsg) = oversizedResult else {
            return XCTFail("Expected error for >50,000 char diagram")
        }
        XCTAssertTrue(capMsg.contains("50000") || capMsg.contains("50,000"))

        // Context remains completely healthy after errors.
        let recovery = await engine.render(Self.junKoreanGantt)
        guard case .ready(let recovered) = recovery else {
            return XCTFail("Engine must remain healthy after syntax errors, got: \(recovery)")
        }
        XCTAssertEqual(recovered.diagramType, .gantt)

        // Missing bundle resource returns clean loader error and is NOT cached.
        let brokenBundleEngine = MermaidPeleEngine(bundle: Bundle(for: Self.self))
        let loaderResult = await brokenBundleEngine.render("info")
        guard case .error(let loaderMsg) = loaderResult else {
            return XCTFail("Expected loader error for bundle missing pele resource")
        }
        XCTAssertFalse(loaderMsg.isEmpty)
        XCTAssertNil(brokenBundleEngine.cachedResult(for: "info"))
    }

    // MARK: - 7. Anti-Regression: Legacy Offline-Unavailable Banner Removed

    func testMermaidDiagramViewRemovesLegacyOfflinePreviewUnavailableBanner() throws {
        let packageRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let viewPath = packageRoot.appendingPathComponent("Sources/Features/RichContent/Renderers/MermaidDiagramView.swift")
        let sourceText = try String(contentsOf: viewPath, encoding: .utf8)

        XCTAssertFalse(
            sourceText.contains("Showing Mermaid source (offline preview unavailable)"),
            "Legacy offline-preview-unavailable fallback copy must not remain in MermaidDiagramView.swift"
        )
        XCTAssertTrue(sourceText.contains("MermaidPeleEngine.shared"))
        XCTAssertTrue(sourceText.contains("Unable to render diagram:"))
    }
}
