import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class S12PullRequestNumberAndDemoGitTests: XCTestCase {
    private func sourcesRoot() -> URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources", isDirectory: true)
    }

    // MARK: - Row 1 (P1): Plain-string PR & line number formatting (never locale-grouped)

    func testPullRequestTitleAndSubtitleBuildersNeverAddThousandsSeparators() {
        XCTAssertEqual(PullRequestNumberFormatting.numberTag(6599), "#6599")
        XCTAssertEqual(PullRequestNumberFormatting.numberTag(12345), "#12345")
        XCTAssertEqual(
            PullRequestNumberFormatting.targetSubtitle(number: 6528, repository: "goat-si/goat"),
            "#6528 \u{00B7} goat-si/goat"
        )
        XCTAssertEqual(
            PullRequestNumberFormatting.targetSubtitle(number: 6599, repository: "goat-si/goat"),
            "#6599 \u{00B7} goat-si/goat"
        )
        XCTAssertEqual(
            PullRequestNumberFormatting.stackLayerTitle(number: 6528, title: "Fix auth", headBranch: "fix/auth"),
            "#6528 Fix auth"
        )
        XCTAssertEqual(
            PullRequestNumberFormatting.stackLayerTitle(number: 6599, title: nil, headBranch: "feat/demo"),
            "#6599 feat/demo"
        )
        XCTAssertEqual(PullRequestNumberFormatting.lineRange(start: 1000, end: 1024), "1000\u{2013}1024")
        XCTAssertEqual(PullRequestNumberFormatting.lineLocation(path: "Sources/Foo.swift", line: 1024), "Foo.swift:1024")

        // Review sheet subtitle builders also produce plain strings with no grouping separators.
        XCTAssertEqual(PRReviewRules.reviewSubtitle(number: 6599, headSHA: "4f1c2a9e"), "#6599 \u{00B7} reviewing 4f1c2a9")
        XCTAssertEqual(
            PRReviewRules.inlineCommentSubtitle(number: 6599, position: .added(newLine: 1024)),
            "#6599 \u{00B7} Line 1024"
        )
    }

    /// Guard against reintroducing raw `Int` interpolation into SwiftUI `LocalizedStringKey` initializers
    /// (which formats `#\(number)` as `#6,599` for numbers >= 1,000).
    func testPullRequestAndReviewViewsAvoidLocalizedStringKeyNumberInterpolation() throws {
        let root = sourcesRoot()
        let pattern = try NSRegularExpression(
            pattern: #"\b(Text|Label|navigationTitle|navigationSubtitle|Button)\s*\(\s*"[^"]*#\\\("#
        )
        let linePattern = try NSRegularExpression(
            pattern: #"\bText\s*\(\s*"[^"]*\\\((excerpt\.start|excerpt\.end|note\.line)\)"#
        )
        for directory in ["Features/PullRequests", "Features/ReviewAndDecisions"] {
            let dirURL = root.appendingPathComponent(directory, isDirectory: true)
            let files = try FileManager.default.contentsOfDirectory(at: dirURL, includingPropertiesForKeys: nil)
                .filter { $0.pathExtension == "swift" }
            for file in files {
                let text = try String(contentsOf: file, encoding: .utf8)
                for (index, line) in text.components(separatedBy: .newlines).enumerated() {
                    let range = NSRange(line.startIndex..<line.endIndex, in: line)
                    XCTAssertNil(
                        pattern.firstMatch(in: line, range: range),
                        "\(file.lastPathComponent):\(index + 1) interpolates #\\(...) into a LocalizedStringKey: \(line.trimmingCharacters(in: .whitespaces))"
                    )
                    XCTAssertNil(
                        linePattern.firstMatch(in: line, range: range),
                        "\(file.lastPathComponent):\(index + 1) interpolates a line Int into a LocalizedStringKey: \(line.trimmingCharacters(in: .whitespaces))"
                    )
                }
            }
        }
    }

    // MARK: - Row 2 (P2): Demo Git created PR (#6599) loads cleanly in Preview PR V2 backing

    func testPreviewGitCreatePRLoadsInPullRequestDetailV2() async throws {
        let client = PreviewGoatCoreClient()
        let thread = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")

        let outcome = try await client.runThreadGitAction(
            thread: thread,
            input: ThreadGitActionRequest(action: .createPR, commitMessage: "Demo created PR from Git sheet")
        )
        let prURL = try XCTUnwrap(outcome.prURL, "Preview .createPR must return a prURL")
        let route = try XCTUnwrap(
            PullRequestLinkParser.route(
                fromURL: prURL,
                environmentId: thread.environmentId,
                projectId: "proj-goat",
                threadId: thread.threadId
            )
        )
        guard case .pullRequest(let envId, let projectId, let repo, let number, let host, let tid, let navUrl) = route else {
            return XCTFail("Expected .pullRequest route for created PR URL \(prURL)")
        }
        XCTAssertEqual(number, 6599)

        let target = GoatPullRequestTarget(
            environmentId: envId,
            projectId: projectId,
            repository: repo,
            number: number,
            host: host,
            threadId: tid,
            navigationUrl: navUrl
        )
        let detail = try await client.loadPullRequestDetailV2(target: target)
        XCTAssertEqual(detail.entry.number, 6599)
        XCTAssertEqual(detail.entry.repository, "goat-si/goat")
        XCTAssertEqual(detail.entry.title, "Demo created PR from Git sheet")
        XCTAssertEqual(detail.entry.state, .open)
        XCTAssertEqual(detail.entry.headBranch, outcome.updatedStatus.refName)
        XCTAssertEqual(detail.entry.url, prURL)

        let coordinator = PullRequestCoordinatorStore(
            client: client,
            preferences: PullRequestPreferencesStore(
                storage: MemoryPullRequestStorage(),
                settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
            )
        )
        let vm = PullRequestDetailViewModel(target: target, coordinator: coordinator)
        await vm.loadAll()
        XCTAssertNil(vm.loadErrorMessage)
        XCTAssertEqual(vm.detail?.entry.number, 6599)
        XCTAssertEqual(vm.detail?.entry.title, "Demo created PR from Git sheet")
        XCTAssertEqual(vm.activity?.comments.count, 0)
        XCTAssertEqual(vm.diffFiles.count, 0)
    }

    func testPreviewUnknownPullRequestStillFailsNotFound() async {
        let client = PreviewGoatCoreClient()
        let missing = GoatPullRequestTarget(
            environmentId: "mac-studio",
            projectId: "proj-goat",
            repository: "goat-si/goat",
            number: 9999
        )
        do {
            _ = try await client.loadPullRequestDetailV2(target: missing)
            XCTFail("Expected unknown PR #9999 to throw not found")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("9999") || "\(error)".contains("9999"))
        }
    }
}
