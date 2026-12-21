import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class Build17MermaidSubgraphTests: XCTestCase {
    /// Exact Mermaid diagram from JUN's Build 16 real-device screenshot.
    static let junScreenshotWebhookComparison = """
    flowchart TB
      subgraph GROK["Grok Bot (v1.12.1) – 대화형"]
        G1["채팅: '웹훅 만들어줘'"] --> G2["즉시 URL 생성"]
        G2 --> G3["구조화 필터 OR<br/>자연어 LLM"]
        G3 --> G4["외부 POST → 즉시 200 ACK<br/>비동기 처리"]
        G4 --> G5["봇 런 실행 + Run History"]
      end

      subgraph MAUS["MausBot (v0.1.210) – 비개발자"]
        M1["'누가 / 무엇을' 2칸 폼<br/>(웹훅 용어 숨김)"] --> M2["URL 복사"]
        M2 --> M3["첫 요청 무료 캡처 검증<br/>+ 1회 테스트"]
        M3 --> M4{"전달 모드"}
        M4 -->|run| M5["봇 실행 (대기열 캡)"]
        M4 -->|post| M6["0-LLM 채팅/룸 직접 게시"]
      end

      subgraph OPEN["OpenBot (v0.92.0) – 표준"]
        O1["3단계 셋업<br/>주소 복사→시크릿→테스트"] --> O2["서명 검증"]
        O2 --> O3["Standard Webhooks(svix-*)"]
        O3 --> O4["저장 즉시 200 ACK<br/>(지연 최소화)"]
        O4 --> O5["루틴 또는 비주얼 워크플로<br/>+ 실행 로그"]
      end

      subgraph GOAT["GOAT 2 현재 (aaf8b74f35f)"]
        T1["웹 UI: Webhook 탭 숨김<br/>모바일 UI 없음"] --> T3["로컬 루프백 주소만 존재<br/>(GOAT Connect 대기)"]
        T3 --> T5["내부 구현 완료:<br/>/v1/hooks/{id} 핸들러"]
      end
    """

    // MARK: - 1. Exact Real-Device Regression (JUN Build 16 Screenshot)

    func testJunScreenshotSubgraphFlowchartParsesAllSubgraphsNodesEdgesAndBreaks() {
        let diagram = MermaidParser.parse(Self.junScreenshotWebhookComparison)
        XCTAssertEqual(diagram.diagramType, .flowchart)
        XCTAssertEqual(diagram.direction, .topDown)
        XCTAssertFalse(diagram.isFallback, "Subgraph flowchart must not fall back to source preview")

        XCTAssertEqual(diagram.subgraphs.count, 4)
        XCTAssertEqual(diagram.subgraphs.map(\.id), ["GROK", "MAUS", "OPEN", "GOAT"])
        XCTAssertEqual(diagram.subgraphs[0].title, "Grok Bot (v1.12.1) – 대화형")
        XCTAssertEqual(diagram.subgraphs[1].title, "MausBot (v0.1.210) – 비개발자")
        XCTAssertEqual(diagram.subgraphs[2].title, "OpenBot (v0.92.0) – 표준")
        XCTAssertEqual(diagram.subgraphs[3].title, "GOAT 2 현재 (aaf8b74f35f)")
        XCTAssertTrue(diagram.subgraphs.allSatisfy { $0.parentSubgraphID == nil })

        XCTAssertEqual(diagram.subgraphs[0].memberNodeIDs, ["G1", "G2", "G3", "G4", "G5"])
        XCTAssertEqual(diagram.subgraphs[1].memberNodeIDs, ["M1", "M2", "M3", "M4", "M5", "M6"])
        XCTAssertEqual(diagram.subgraphs[2].memberNodeIDs, ["O1", "O2", "O3", "O4", "O5"])
        XCTAssertEqual(diagram.subgraphs[3].memberNodeIDs, ["T1", "T3", "T5"])

        XCTAssertEqual(diagram.nodes.count, 19)
        XCTAssertEqual(diagram.edges.count, 15)
        XCTAssertFalse(diagram.nodes.contains { $0.id.lowercased() == "end" || $0.id.lowercased().hasPrefix("subgraph") })

        let byID = Dictionary(uniqueKeysWithValues: diagram.nodes.map { ($0.id, $0) })
        XCTAssertEqual(byID["G1"]?.label, "채팅: '웹훅 만들어줘'")
        XCTAssertEqual(byID["G3"]?.label, "구조화 필터 OR\n자연어 LLM")
        XCTAssertEqual(byID["G4"]?.label, "외부 POST → 즉시 200 ACK\n비동기 처리")
        XCTAssertEqual(byID["M1"]?.label, "'누가 / 무엇을' 2칸 폼\n(웹훅 용어 숨김)")
        XCTAssertEqual(byID["M4"]?.shape, .diamond)
        XCTAssertEqual(byID["M4"]?.label, "전달 모드")
        XCTAssertEqual(byID["M5"]?.label, "봇 실행 (대기열 캡)")
        XCTAssertEqual(byID["M6"]?.label, "0-LLM 채팅/룸 직접 게시")
        XCTAssertEqual(byID["O1"]?.label, "3단계 셋업\n주소 복사→시크릿→테스트")
        XCTAssertEqual(byID["O3"]?.label, "Standard Webhooks(svix-*)")
        XCTAssertEqual(byID["T5"]?.label, "내부 구현 완료:\n/v1/hooks/{id} 핸들러")
        XCTAssertFalse(diagram.nodes.contains { $0.label.lowercased().contains("<br") })

        let runEdge = diagram.edges.first { $0.fromID == "M4" && $0.toID == "M5" }
        let postEdge = diagram.edges.first { $0.fromID == "M4" && $0.toID == "M6" }
        XCTAssertEqual(runEdge?.label, "run")
        XCTAssertEqual(postEdge?.label, "post")
    }

    func testJunScreenshotSubgraphLayoutHasNonOverlappingBoxesAndContainment() throws {
        let diagram = MermaidParser.parse(Self.junScreenshotWebhookComparison)
        let layout = MermaidGraphLayoutEngine.layoutGraph(diagram)

        XCTAssertEqual(layout.subgraphs.count, 4)
        XCTAssertEqual(layout.nodes.count, 19)
        XCTAssertEqual(layout.edges.count, 15)
        XCTAssertGreaterThan(layout.width, 600)
        XCTAssertGreaterThan(layout.height, 400)

        // Pairwise non-overlap across all 4 sibling subgraph boxes.
        for i in 0..<layout.subgraphs.count {
            for j in (i + 1)..<layout.subgraphs.count {
                XCTAssertFalse(
                    layout.subgraphs[i].rect.intersects(layout.subgraphs[j].rect),
                    "Subgraphs \(layout.subgraphs[i].id) and \(layout.subgraphs[j].id) overlap"
                )
            }
        }

        // Pairwise non-overlap across all 19 nodes.
        for i in 0..<layout.nodes.count {
            for j in (i + 1)..<layout.nodes.count {
                XCTAssertFalse(
                    layout.nodes[i].rect.intersects(layout.nodes[j].rect),
                    "Nodes \(layout.nodes[i].id) and \(layout.nodes[j].id) overlap"
                )
            }
        }

        // Every member node sits strictly inside its parent subgraph box, below the header.
        let sgRectByID = Dictionary(uniqueKeysWithValues: layout.subgraphs.map { ($0.id, $0) })
        let nodeByID = Dictionary(uniqueKeysWithValues: layout.nodes.map { ($0.id, $0) })
        for sg in diagram.subgraphs {
            let positionedSG = try XCTUnwrap(sgRectByID[sg.id])
            for memberID in sg.memberNodeIDs {
                let positionedNode = try XCTUnwrap(nodeByID[memberID])
                XCTAssertTrue(
                    positionedSG.rect.contains(positionedNode.rect),
                    "Subgraph \(sg.id) rect \(positionedSG.rect) must contain member \(memberID) rect \(positionedNode.rect)"
                )
                XCTAssertGreaterThanOrEqual(
                    positionedNode.rect.minY,
                    positionedSG.rect.minY + positionedSG.headerHeight,
                    "Node \(memberID) must sit below subgraph header"
                )
            }
        }

        // Multiline <br/> nodes expand in height and keep multiple wrapped lines.
        let g3 = try XCTUnwrap(nodeByID["G3"])
        let g2 = try XCTUnwrap(nodeByID["G2"])
        XCTAssertGreaterThanOrEqual(g3.wrappedLines.count, 2)
        XCTAssertGreaterThan(g3.rect.height, g2.rect.height)

        // Diamond branches M5 and M6 sit side by side without overlap below M4.
        let m4 = try XCTUnwrap(nodeByID["M4"])
        let m5 = try XCTUnwrap(nodeByID["M5"])
        let m6 = try XCTUnwrap(nodeByID["M6"])
        XCTAssertLessThan(m4.rect.maxY, m5.rect.minY)
        XCTAssertLessThan(m4.rect.maxY, m6.rect.minY)
        XCTAssertFalse(m5.rect.intersects(m6.rect))
    }

    // MARK: - 2. All Subgraph Header Variants, Nesting, Direction, Cross-Edges & Directives

    func testAllSubgraphHeaderFormsNestedDirectionAndDirectives() throws {
        let source = """
        flowchart TB
          subgraph Outer["Outer Layer"]
            subgraph "Quoted Inner"
              direction LR
              A["Line 1<br>Line 2"] -->|ok<br />fast| B["Line A<BR/>Line B"]
            end
            subgraph BareID
              C["Step C"]
            end
            B --> C
          end
          subgraph Multi Word Title
            D["Sink"]
          end
          C --> D
          style A fill:#eef,stroke:#333
          classDef accent stroke:#115EA6
          class B accent
          linkStyle 0 stroke:#0a0
          click D "https://example.com"
        """
        let diagram = MermaidParser.parse(source)
        XCTAssertFalse(diagram.isFallback)
        XCTAssertEqual(diagram.subgraphs.count, 4)

        let sgByTitle = Dictionary(uniqueKeysWithValues: diagram.subgraphs.map { ($0.title, $0) })
        let outer = try XCTUnwrap(sgByTitle["Outer Layer"])
        let inner = try XCTUnwrap(sgByTitle["Quoted Inner"])
        let bare = try XCTUnwrap(sgByTitle["BareID"])
        let multi = try XCTUnwrap(sgByTitle["Multi Word Title"])

        XCTAssertEqual(outer.id, "Outer")
        XCTAssertNil(outer.parentSubgraphID)
        XCTAssertEqual(inner.parentSubgraphID, "Outer")
        XCTAssertEqual(inner.direction, .leftRight)
        XCTAssertEqual(inner.memberNodeIDs, ["A", "B"])
        XCTAssertEqual(bare.id, "BareID")
        XCTAssertEqual(bare.parentSubgraphID, "Outer")
        XCTAssertEqual(bare.memberNodeIDs, ["C"])
        XCTAssertNil(multi.parentSubgraphID)
        XCTAssertEqual(multi.memberNodeIDs, ["D"])

        let nodesByID = Dictionary(uniqueKeysWithValues: diagram.nodes.map { ($0.id, $0) })
        XCTAssertEqual(nodesByID["A"]?.label, "Line 1\nLine 2")
        XCTAssertEqual(nodesByID["B"]?.label, "Line A\nLine B")
        XCTAssertEqual(diagram.edges.first { $0.fromID == "A" && $0.toID == "B" }?.label, "ok\nfast")

        let layout = MermaidGraphLayoutEngine.layoutGraph(diagram)
        let posSGByID = Dictionary(uniqueKeysWithValues: layout.subgraphs.map { ($0.id, $0) })
        let posNodeByID = Dictionary(uniqueKeysWithValues: layout.nodes.map { ($0.id, $0) })

        // Outer subgraph strictly encloses both nested subgraphs.
        let outerRect = try XCTUnwrap(posSGByID[outer.id]?.rect)
        let innerRect = try XCTUnwrap(posSGByID[inner.id]?.rect)
        let bareRect = try XCTUnwrap(posSGByID[bare.id]?.rect)
        let multiRect = try XCTUnwrap(posSGByID[multi.id]?.rect)
        XCTAssertTrue(outerRect.contains(innerRect))
        XCTAssertTrue(outerRect.contains(bareRect))
        XCTAssertFalse(innerRect.intersects(bareRect))
        XCTAssertFalse(outerRect.intersects(multiRect))

        // Inner LR direction lays A to the left of B.
        let aRect = try XCTUnwrap(posNodeByID["A"]?.rect)
        let bRect = try XCTUnwrap(posNodeByID["B"]?.rect)
        XCTAssertLessThan(aRect.midX, bRect.midX)

        // Cross-subgraph edge C -> D is routed with finite endpoints.
        let crossEdge = try XCTUnwrap(layout.edges.first { $0.edge.fromID == "C" && $0.edge.toID == "D" })
        XCTAssertTrue(crossEdge.start.x.isFinite && crossEdge.end.y.isFinite)
    }

    func testSubgraphToSubgraphEdgeDoesNotFabricatePhantomNodes() {
        let source = """
        flowchart TB
          subgraph S1["Stage 1"]
            A1["Init"] --> A2["Ready"]
          end
          subgraph S2["Stage 2"]
            B1["Run"]
          end
          S1 --> S2
        """
        let diagram = MermaidParser.parse(source)
        XCTAssertFalse(diagram.isFallback)
        XCTAssertEqual(diagram.nodes.map(\.id), ["A1", "A2", "B1"])
        XCTAssertEqual(diagram.edges.count, 2)

        let layout = MermaidGraphLayoutEngine.layoutGraph(diagram)
        XCTAssertEqual(layout.subgraphs.count, 2)
        XCTAssertEqual(layout.edges.count, 2)
        XCTAssertFalse(layout.subgraphs[0].rect.intersects(layout.subgraphs[1].rect))
    }

    func testSubgraphBudgetCapFallsBackCleanly() {
        let blocks = (0..<65).map { i in "subgraph S\(i)\nN\(i)\nend" }.joined(separator: "\n")
        let diagram = MermaidParser.parse("flowchart TB\n" + blocks)
        XCTAssertTrue(diagram.isFallback)
        XCTAssertTrue(diagram.subgraphs.isEmpty)
    }

    // MARK: - 3. Sequence Diagram Control Blocks & Notes

    func testSequenceDiagramControlBlocksAndNotesParseAndLayout() throws {
        let source = """
        sequenceDiagram
          autonumber
          participant Client
          participant Host
          participant Worker
          Client->>+Host: POST /v1/hooks/123
          alt valid signature
            Host->>Worker: enqueue run
            opt verbose logging
              Note over Worker: Record payload<br/>in audit log
            end
          else invalid signature
            Host-->>-Client: 401 Unauthorized
          end
          par notify
            Worker->>Host: report status
          and metrics
            Note right of Worker: Increment counter
          end
          loop retry up to 3x
            Worker->>Host: heartbeat
          end
          rect rgba(0, 0, 255, 0.05)
            critical persist
              Note left of Client: Local cache
            option timeout
              Host-->>Client: retry later
            end
          end
        """
        let diagram = MermaidParser.parse(source)
        XCTAssertEqual(diagram.diagramType, .sequence)
        XCTAssertFalse(diagram.isFallback, "Sequence diagram with alt/opt/par/loop/rect/critical/note must not fall back")
        XCTAssertEqual(diagram.participants, ["Client", "Host", "Worker"])
        XCTAssertEqual(diagram.sequenceMessages.count, 6)
        XCTAssertEqual(diagram.sequenceBlocks.count, 6)
        XCTAssertEqual(diagram.sequenceNotes.count, 3)

        let altBlock = try XCTUnwrap(diagram.sequenceBlocks.first { $0.kind == "alt" })
        XCTAssertEqual(altBlock.label, "valid signature")
        XCTAssertEqual(altBlock.dividers.count, 1)
        XCTAssertEqual(altBlock.dividers[0].kind, "else")
        XCTAssertEqual(altBlock.dividers[0].label, "invalid signature")

        let parBlock = try XCTUnwrap(diagram.sequenceBlocks.first { $0.kind == "par" })
        XCTAssertEqual(parBlock.dividers.first?.kind, "and")

        XCTAssertEqual(diagram.sequenceNotes[0].text, "Record payload\nin audit log")
        XCTAssertEqual(diagram.sequenceNotes[0].position, .over)
        XCTAssertEqual(diagram.sequenceNotes[1].position, .rightOf)
        XCTAssertEqual(diagram.sequenceNotes[2].position, .leftOf)

        let layout = MermaidGraphLayoutEngine.layoutSequence(diagram)
        XCTAssertEqual(layout.participants.count, 3)
        XCTAssertEqual(layout.messages.count, 6)
        XCTAssertEqual(layout.blocks.count, 6)
        XCTAssertEqual(layout.notes.count, 3)
        XCTAssertGreaterThan(layout.width, 300)
        XCTAssertGreaterThan(layout.height, 400)
        for note in layout.notes {
            XCTAssertGreaterThanOrEqual(note.rect.minX, 0)
        }
        for block in layout.blocks {
            XCTAssertGreaterThan(block.rect.width, 100)
            XCTAssertGreaterThan(block.rect.height, 30)
        }
        // `Note left of Client: Local cache` sits inside both `rect` and `critical` without protruding past their borders.
        let leftNote = try XCTUnwrap(layout.notes.first { $0.text == "Local cache" })
        let rectBlock = try XCTUnwrap(layout.blocks.first { $0.kind == "rect" })
        let criticalBlock = try XCTUnwrap(layout.blocks.first { $0.kind == "critical" })
        XCTAssertTrue(criticalBlock.rect.contains(leftNote.rect))
        XCTAssertTrue(rectBlock.rect.contains(criticalBlock.rect))
    }

    // MARK: - 4. C-Gate Edge Cases (Headers, Ownership, Cycles, Empty/Nested Sequence Blocks & Budgets)

    func testSubgraphSpaceBracketSingleQuotedDuplicatesEmptyAndTopLevelOwnership() throws {
        let source = """
        flowchart TB
          Top["Top Level"]
          subgraph Spaced [Spaced Title]
            Top --> S1A["Inside Spaced"]
          end
          subgraph 'Single Quoted'
            S1A["Re-declared Ignored"] --> SQ1["Single Member"]
          end
          subgraph Dup["First Dup"]
            D1["One"]
          end
          subgraph Dup["Second Dup"]
          end
        """
        let diagram = MermaidParser.parse(source)
        XCTAssertFalse(diagram.isFallback)
        XCTAssertEqual(diagram.subgraphs.count, 4)

        let spaced = try XCTUnwrap(diagram.subgraphs.first { $0.id == "Spaced" })
        XCTAssertEqual(spaced.title, "Spaced Title")
        // Top was explicitly declared at root and must NOT be stolen into Spaced.
        XCTAssertFalse(spaced.memberNodeIDs.contains("Top"))
        XCTAssertEqual(spaced.memberNodeIDs, ["S1A"])

        let singleQuoted = try XCTUnwrap(diagram.subgraphs.first { $0.title == "Single Quoted" })
        // S1A was already explicitly declared in Spaced; re-declaring it in Single Quoted must not steal ownership.
        XCTAssertFalse(singleQuoted.memberNodeIDs.contains("S1A"))
        XCTAssertEqual(singleQuoted.memberNodeIDs, ["SQ1"])

        // Duplicate subgraph IDs are disambiguated so Identifiable IDs remain unique, and empty subgraphs render cleanly.
        let uniqueSGIDs = Set(diagram.subgraphs.map(\.id))
        XCTAssertEqual(uniqueSGIDs.count, 4)
        let emptySG = try XCTUnwrap(diagram.subgraphs.first { $0.title == "Second Dup" })
        XCTAssertTrue(emptySG.memberNodeIDs.isEmpty)

        let layout = MermaidGraphLayoutEngine.layoutGraph(diagram)
        XCTAssertEqual(layout.subgraphs.count, 4)
        for i in 0..<layout.subgraphs.count {
            for j in (i + 1)..<layout.subgraphs.count {
                XCTAssertFalse(layout.subgraphs[i].rect.intersects(layout.subgraphs[j].rect))
            }
        }
    }

    func testIntraSubgraphCycleSelfLoopAndCrossSubgraphBackwardEdgeStayClean() throws {
        let source = """
        flowchart TB
          subgraph Left["Cycle Group"]
            A["Start"] --> B["Process"]
            B -->|retry| A
            B --> B
          end
          subgraph Right["Downstream"]
            C["Finish"]
          end
          B --> C
          C --> A
        """
        let diagram = MermaidParser.parse(source)
        XCTAssertFalse(diagram.isFallback)

        let layout = MermaidGraphLayoutEngine.layoutGraph(diagram)
        let sgByID = Dictionary(layout.subgraphs.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let leftRect = try XCTUnwrap(sgByID["Left"]?.rect)
        let rightRect = try XCTUnwrap(sgByID["Right"]?.rect)
        XCTAssertFalse(leftRect.intersects(rightRect))

        // Intra-subgraph back-edge (B -> A) arches cleanly inside Left's expanded container.
        let intraBack = try XCTUnwrap(layout.edges.first { $0.edge.fromID == "B" && $0.edge.toID == "A" })
        XCTAssertTrue(intraBack.isBackward)
        let intraBackMid = MermaidGraphLayoutEngine.cubicPoint(
            t: 0.5,
            p0: intraBack.start,
            c1: intraBack.control1,
            c2: intraBack.control2,
            p3: intraBack.end
        )
        XCTAssertLessThanOrEqual(intraBackMid.x, leftRect.maxX)

        // Cross-subgraph backward edge (C -> A) in TB stays on vertical axis arching around the right side, not above minY.
        let crossBack = try XCTUnwrap(layout.edges.first { $0.edge.fromID == "C" && $0.edge.toID == "A" })
        XCTAssertTrue(crossBack.isBackward)
        XCTAssertGreaterThan(crossBack.control1.x, max(leftRect.maxX, rightRect.maxX))
    }

    func testSequenceEmptyBlocksDividerBeforeNestedBlockBreakUnclosedAndBudgets() throws {
        let source = """
        sequenceDiagram
          opt empty at start
          end
          A->>B: first
          loop empty in middle
          end
          alt primary
            A->>B: step 1
          else fallback path with a reasonably wide divider label
            opt nested right after else
              B-->>A: nested reply
            end
          else third branch
            break abort early
              A->>B: cancel
            end
          end
          opt unclosed tail
            B-->>A: final
        """
        let diagram = MermaidParser.parse(source)
        XCTAssertFalse(diagram.isFallback)
        XCTAssertEqual(diagram.sequenceBlocks.count, 6)

        let layout = MermaidGraphLayoutEngine.layoutSequence(diagram)
        XCTAssertEqual(layout.blocks.count, 6)
        let blockByLabel = Dictionary(layout.blocks.map { ($0.label, $0) }, uniquingKeysWith: { first, _ in first })

        let emptyStart = try XCTUnwrap(blockByLabel["empty at start"])
        let firstMsg = try XCTUnwrap(layout.messages.first { $0.message.label == "first" })
        XCTAssertLessThan(emptyStart.rect.maxY, firstMsg.y, "Empty block at start must close above first message")

        let emptyMid = try XCTUnwrap(blockByLabel["empty in middle"])
        XCTAssertGreaterThan(emptyMid.rect.minY, firstMsg.y)
        XCTAssertGreaterThanOrEqual(emptyMid.rect.height, 36)

        let altBlock = try XCTUnwrap(blockByLabel["primary"])
        let nestedOpt = try XCTUnwrap(blockByLabel["nested right after else"])
        let firstElse = try XCTUnwrap(altBlock.dividers.first)
        XCTAssertEqual(altBlock.dividers.count, 2)
        XCTAssertLessThan(firstElse.y, nestedOpt.rect.minY, "Outer else divider must appear above nested opt frame")
        XCTAssertTrue(altBlock.rect.contains(nestedOpt.rect))

        // Budget caps: >64 blocks, >128 notes, >128 dividers all fall back cleanly.
        let tooManyBlocks = (0..<65).map { "opt b\($0)\nend" }.joined(separator: "\n")
        XCTAssertTrue(MermaidParser.parse("sequenceDiagram\nA->>B: x\n" + tooManyBlocks).isFallback)

        let tooManyNotes = (0..<129).map { "Note over A: n\($0)" }.joined(separator: "\n")
        XCTAssertTrue(MermaidParser.parse("sequenceDiagram\n" + tooManyNotes).isFallback)

        let tooManyDividers = "alt start\n" + (0..<129).map { "else b\($0)" }.joined(separator: "\n") + "\nend"
        XCTAssertTrue(MermaidParser.parse("sequenceDiagram\nA->>B: x\n" + tooManyDividers).isFallback)
    }

    func testPublicLayoutAPIsHandleDuplicateTimelineIndicesAndDuplicateIDsSafely() {
        // Manually constructed sequence diagram with duplicate default timelineIndex == 0 plus a note and block.
        let manualSeq = ParsedMermaidDiagram(
            diagramType: .sequence,
            participants: ["A", "B", "A"],
            sequenceMessages: [
                MermaidSequenceMessage(id: "m1", sender: "A", receiver: "B", label: "one"),
                MermaidSequenceMessage(id: "m2", sender: "B", receiver: "A", label: "two"),
            ],
            sequenceBlocks: [
                MermaidSequenceBlock(id: "b1", kind: "alt", label: "check", startMessageIndex: 0, endMessageIndex: 2),
            ],
            sequenceNotes: [
                MermaidSequenceNote(id: "n1", position: .over, participants: ["A"], text: "note", beforeMessageIndex: 0),
            ],
            rawSource: "",
            isFallback: false
        )
        let seqLayout = MermaidGraphLayoutEngine.layoutSequence(manualSeq)
        XCTAssertEqual(seqLayout.messages.count, 2)
        XCTAssertEqual(seqLayout.notes.count, 1)
        XCTAssertEqual(seqLayout.blocks.count, 1)

        // Manually constructed subgraph diagram with duplicate node and subgraph IDs.
        let manualGraph = ParsedMermaidDiagram(
            diagramType: .flowchart,
            nodes: [
                MermaidNode(id: "N1", label: "First"),
                MermaidNode(id: "N1", label: "Duplicate"),
            ],
            edges: [MermaidEdge(id: "e1", fromID: "N1", toID: "N1")],
            subgraphs: [
                MermaidSubgraph(id: "S1", title: "One", memberNodeIDs: ["N1"]),
                MermaidSubgraph(id: "S1", title: "Dup", memberNodeIDs: ["N1"]),
            ],
            rawSource: "",
            isFallback: false
        )
        let graphLayout = MermaidGraphLayoutEngine.layoutGraph(manualGraph)
        XCTAssertGreaterThan(graphLayout.width, 0)
        XCTAssertGreaterThan(graphLayout.height, 0)
    }

    // MARK: - 5. Light & Dark Canvas Rendering + Artifact Viewer Markdown Route

    @MainActor
    func testJunSubgraphAndSequenceControlBlocksRenderInLightAndDarkAndArtifactMarkdown() throws {
        let diagram = MermaidParser.parse(Self.junScreenshotWebhookComparison)
        let layout = MermaidGraphLayoutEngine.layoutGraph(diagram)

        for (palette, scheme) in [(GoatColorPalette.light, ColorScheme.light), (.dark, .dark)] {
            let canvas = MermaidGraphCanvasView(
                layout: layout,
                palette: palette,
                colorScheme: scheme,
                fitToContainer: false
            )
            .background(palette.card.color)
            let renderer = ImageRenderer(content: canvas)
            renderer.scale = 2
            let image = try XCTUnwrap(renderer.cgImage)
            XCTAssertGreaterThan(image.width, 800)
            XCTAssertGreaterThan(image.height, 400)
            if let dir = ProcessInfo.processInfo.environment["MERMAID_BUILD17_EVIDENCE_DIR"] {
                let name = scheme == .light ? "jun-subgraph-light.png" : "jun-subgraph-dark.png"
                let url = URL(fileURLWithPath: dir).appendingPathComponent(name)
                let output = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(output, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(output))
            }
        }

        let seqDiagram = MermaidParser.parse("""
        sequenceDiagram
          Client->>Host: POST /hook
          alt valid
            Host->>Worker: run
            Note over Worker: queued
          else invalid
            Host-->>Client: 401
          end
        """)
        let seqLayout = MermaidGraphLayoutEngine.layoutSequence(seqDiagram)
        for (palette, scheme) in [(GoatColorPalette.light, ColorScheme.light), (.dark, .dark)] {
            let seqCanvas = MermaidSequenceCanvasView(
                layout: seqLayout,
                palette: palette,
                colorScheme: scheme,
                fitToContainer: false
            )
            .background(palette.card.color)
            let renderer = ImageRenderer(content: seqCanvas)
            renderer.scale = 2
            let image = try XCTUnwrap(renderer.cgImage)
            XCTAssertGreaterThan(image.width, 400)
            XCTAssertGreaterThan(image.height, 300)
            if let dir = ProcessInfo.processInfo.environment["MERMAID_BUILD17_EVIDENCE_DIR"] {
                let name = scheme == .light ? "seq-blocks-light.png" : "seq-blocks-dark.png"
                let url = URL(fileURLWithPath: dir).appendingPathComponent(name)
                let output = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(output, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(output))
            }
        }

        // Verify Artifact Viewer markdown rendering path (`ThreadMarkdownRendererView`) renders non-fallback Mermaid card.
        let markdown = "# Webhook 비교\n\n```mermaid\n\(Self.junScreenshotWebhookComparison)\n```\n"
        let artifactView = ThreadMarkdownRendererView(markdown: markdown)
            .padding(12)
            .frame(width: 393, alignment: .leading)
            .fixedSize(horizontal: false, vertical: true)
            .background(GoatColorPalette.light.card.color)
            .environment(\.goatPalette, .light)
            .environment(\.colorScheme, .light)
            .environment(\.threadFeedStaticRendering, true)
        let artifactRenderer = ImageRenderer(content: artifactView)
        let artifactImage = try XCTUnwrap(artifactRenderer.cgImage)
        XCTAssertGreaterThan(artifactImage.width, 350)
        XCTAssertGreaterThan(artifactImage.height, 200)
    }
}
