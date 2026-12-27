import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// An artifact a bot made or linked stands as a card under the reply, also when the reply is long and folded.
@MainActor
final class BotReplyArtifactTests: XCTestCase {
    private let artifact = "art_6a9f8182af4c420dad47c960ae206bd1"

    private func line(_ seq: Int, _ type: String, _ fields: [String: Any]) -> [String: Any] {
        ["seq": seq, "at": "2026-12-26T07:03:\(10 + seq)Z", "type": type].merging(fields) { $1 }
    }

    private func called(_ seq: Int, _ path: String, status: String = "completed") -> [String: Any] {
        line(seq, "item.completed", ["runId": "r", "item": [
            "id": "tool-\(seq)", "type": "dynamic_tool", "status": status, "toolName": "goat.goat_call", "input": ["path": path], "outputOmitted": true,
            "outputMeta": ["artifact": ["artifactId": artifact, "version": 1, "kind": "markdown", "title": "OpenGame 마스터 블루프린트 (1~13번)"]],
        ] as [String: Any]])
    }

    private func said(_ seq: Int, _ text: String) -> [String: Any] {
        line(seq, "item.completed", ["runId": "r", "item": [
            "id": "said-\(seq)", "messageId": "said-\(seq)", "type": "assistant_message", "phase": "final_answer", "text": text, "streaming": false,
        ] as [String: Any]])
    }

    private func rows(_ lines: [[String: Any]]) -> [GoatBotChatRow] {
        let page = LiveGoatCoreClientProjections.encodeJSON(["page": ["lines": lines, "hasMore": false] as [String: Any]])
        return GoatBotPageProjection.project(pageJSON: page, activeMarkdownOverride: nil, botID: "env::bot", chatID: "chat", canOperate: true).rows
    }

    private func refs(_ rows: [GoatBotChatRow]) -> [GoatBotArtifactRef] {
        rows.compactMap { if case .artifact(let ref) = $0.kind { ref } else { nil } }
    }

    private var longReply: String {
        "5개 분야 조사를 통합해 **마스터 아티팩트**를 완성했습니다.\n\n### 1. 통합 연구 & 설계 아티팩트\n아래 아티팩트에서 바로 보실 수 있습니다.\n"
            + "- [OpenGame 마스터 블루프린트](goat-artifact://v1/\(artifact)?host=3c8c75d1-921f-40c9-9642-4a7c436875bf)\n\n---\n\n"
            + String(repeating: "구조 설명이 이어집니다.\n", count: 40)
    }

    func testAFoldedReplyKeepsItsArtifactInARowOfItsOwn() throws {
        XCTAssertTrue(GoatBotBubbleCollapseRules.shouldCollapse(text: longReply, isStreaming: false))
        let rows = rows([line(1, "run.started", ["runId": "r"]), called(2, "artifact.create"), said(3, longReply), line(4, "run.finished", ["runId": "r"])])
        XCTAssertEqual(rows.map(\.kind).count, 2)
        XCTAssertEqual(rows.first?.kind, .bot)
        let ref = try XCTUnwrap(refs(rows).first)
        XCTAssertEqual(rows.last?.kind, .artifact(ref))
        XCTAssertEqual(ref.artifactID, artifact)
        XCTAssertEqual(ref.title, "OpenGame 마스터 블루프린트 (1~13번)")
        XCTAssertEqual(ref.kind, "markdown")
        XCTAssertEqual(ref.machineID, "env")
        XCTAssertNil(ref.host)
    }

    /// Files whose words are hidden are a reply too, so the card of the run stands under them.
    func testAReplyOfOnlyFilesKeepsTheArtifactOfItsRunBelowIt() throws {
        var files = said(3, "NO_REPLY")
        var item = try XCTUnwrap(files["item"] as? [String: Any])
        item["attachments"] = [["type": "file", "id": "att_1", "name": "a.docx", "mimeType": "application/octet-stream", "sizeBytes": 3] as [String: Any]]
        files["item"] = item
        let rows = rows([line(1, "run.started", ["runId": "r"]), called(2, "artifact.create"), files, line(4, "run.finished", ["runId": "r"])])
        XCTAssertEqual(rows.first?.kind, .bot)
        XCTAssertEqual(rows.first?.showsText, false)
        XCTAssertEqual(rows.first?.attachments.map(\.name), ["a.docx"])
        XCTAssertEqual(refs(Array(rows.dropFirst())).map(\.artifactID), [artifact])
    }

    func testReadingOrDeletingAnArtifactGivesNoCard() {
        XCTAssertTrue(refs(rows([called(1, "artifact.read"), called(2, "artifact.delete"), called(3, "artifact.create", status: "failed"), said(4, "Done.")])).isEmpty)
    }

    func testALinkToAnotherComputerOpensThroughTheLink() throws {
        let ref = try XCTUnwrap(refs(rows([said(1, "[Plan](goat-artifact://v1/\(artifact)?version=3&host=peer-b)")])).first)
        XCTAssertEqual(ref.host, "peer-b")
        XCTAssertNil(ref.machineID)
        var opened: [String] = []
        let model = GoatBotFullViewModel(
            service: PreviewGoatBotFullService(), navigation: GoatBotFullNavigation(openURL: { opened.append($0.absoluteString) })
        )
        model.openArtifact(ref)
        XCTAssertEqual(opened, ["goat-artifact://v1/\(artifact)?version=3&host=peer-b"])
    }

    /// The row keeps its name when the reply arrives, so the card moves and is not made anew.
    func testTheCardMovesFromTheCallToTheReply() {
        let start = line(1, "run.started", ["runId": "r"])
        let before = rows([start, called(2, "artifact.create")]), after = rows([start, called(2, "artifact.create"), said(3, "Done.")])
        XCTAssertEqual(before.map(\.id), [after.last?.id])
        XCTAssertEqual(refs(after).count, 1)
    }

    /// The card knows only the id of the bot's computer.
    func testTheViewerNamesTheComputerAndNeverShowsItsID() {
        let id = "86234cbf-b32b-4be6-afbe-7e24b639459a", english = Locale(identifier: "en")
        func computer(_ name: String) -> MachineSummary {
            MachineSummary(id: id, name: name, transportLabel: "", status: .online, activeThreadCount: 0)
        }
        func label(_ passed: String, _ machines: [MachineSummary]) -> String {
            ArtifactViewerDestination.machineLabel(
                for: ArtifactViewerRoute(machineID: id, machineLabel: passed, artifactID: artifact), machines: machines, locale: english
            )
        }
        XCTAssertEqual(label(id, [computer("jun’s MacBook Pro")]), "jun’s MacBook Pro")
        XCTAssertEqual(label("", [computer("jun’s MacBook Pro")]), "jun’s MacBook Pro")
        XCTAssertEqual(label("Studio", []), "Studio")
        for unknown in [label(id, []), label("", []), label(id, [computer("")]), label(id, [computer(id)])] {
            XCTAssertEqual(unknown, BotL10n.pairedMachine(english))
        }
    }

    func testTheCoreVectors() throws {
        let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../crates/goat2-client-core/tests/fixtures/reply-artifacts.json")
        let root = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any])
        let cases = try XCTUnwrap(root["cases"] as? [[String: Any]])
        XCTAssertFalse(cases.isEmpty)
        for test in cases {
            let entries = try XCTUnwrap(test["entries"] as? [[String: Any]]).map { entry -> FfiReplyArtifactEntry in
                let id = entry["id"] as? String ?? "", run = entry["runId"] as? String
                return entry["type"] as? String == "reply"
                    ? .reply(id: id, runId: run, markdown: entry["markdown"] as? String ?? "")
                    : .call(
                        id: id, runId: run, toolName: entry["toolName"] as? String ?? "", inputJson: entry["input"] as? String ?? "",
                        outputJson: entry["output"] as? String ?? ""
                    )
            }
            func words(_ values: [Any?]) -> String { values.map { $0.map { "\($0)" } ?? "-" }.joined(separator: "|") }
            let cards = placeReplyArtifacts(entries: entries).map { words([$0.anchorId, $0.artifactId, $0.title, $0.kind, $0.version, $0.host]) }
            let expected = try XCTUnwrap(test["cards"] as? [[String: Any]]).map { card in
                words(["anchorId", "artifactId", "title", "kind", "version", "host"].map { card[$0] is NSNull ? nil : card[$0] })
            }
            XCTAssertEqual(cards, expected, test["name"] as? String ?? "")
        }
    }

    private struct Computer: GoatArtifactsClientProtocol {
        let answer: @Sendable () throws -> ArtifactDetail
        private let none = UnattachedArtifactsClient()
        init(_ answer: @escaping @Sendable () throws -> ArtifactDetail) { self.answer = answer }
        func getArtifact(machineID: String, artifactID: String) async throws -> ArtifactDetail { try answer() }
        func listArtifacts(machineID: String) async throws -> [ArtifactRecord] { try await none.listArtifacts(machineID: machineID) }
        func readArtifactText(machineID: String, artifactID: String, version: Int) async throws -> ArtifactText {
            try await none.readArtifactText(machineID: machineID, artifactID: artifactID, version: version)
        }
        func setArtifactPinned(machineID: String, artifactID: String, version: Int, pinned: Bool) async throws -> ArtifactDetail { try answer() }
        func renameArtifact(machineID: String, artifactID: String, title: String) async throws -> ArtifactDetail { try answer() }
        func setArtifactStarred(machineID: String, artifactID: String, starred: Bool) async throws -> ArtifactDetail { try answer() }
        func deleteArtifact(machineID: String, artifactID: String, expectedVersion: Int) async throws {}
        func restoreArtifact(machineID: String, artifactID: String, version: Int, expectedVersion: Int) async throws -> ArtifactWrite {
            throw ArtifactsClientError.unavailable
        }
    }

    func testACardLearnsTheTitleAndThatAnArtifactIsGone() async {
        let states = GoatBotArtifactStates(), id = "art_00000000000000000000000000000c4d"
        defer { KnownArtifacts.shared.forget(id) }
        let record = ArtifactRecord(
            artifactId: id, title: "Plan", kind: "html", latestVersion: 1, latestVersionId: "v", updatedAt: .distantPast, createdAt: .distantPast
        )
        await states.read(id, machineID: "env", client: Computer { throw ArtifactsClientError.notConnected })
        XCTAssertNil(states.states[id], "a computer that does not answer says nothing about the artifact")
        await states.read(id, machineID: "env", client: Computer { ArtifactDetail(artifact: record, versions: []) })
        XCTAssertEqual(states.states[id], .known(title: "Plan", kind: "html"))
        await states.read(id, machineID: "env", client: Computer { throw ArtifactsClientError.notFound(message: nil) })
        XCTAssertEqual(states.states[id], .known(title: "Plan", kind: "html"), "asked a moment ago")
        KnownArtifacts.shared.forget(id)
        await states.read(id, machineID: "env", client: Computer { throw ArtifactsClientError.notFound(message: nil) })
        XCTAssertEqual(states.states[id], .gone)
    }
}
