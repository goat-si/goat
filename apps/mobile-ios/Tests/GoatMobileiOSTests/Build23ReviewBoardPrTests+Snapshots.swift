import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Opt-in PNGs of the changed screens (TEST_RUNNER_GOAT_SNAPSHOT_DIR=<dir> on a simulator run). Skips everywhere else.
extension Build23ReviewBoardPrTests {
    @MainActor
    func testWriteReviewBoardAndPullRequestSnapshots() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)

        let key = try XCTUnwrap(ThreadReviewSavedComments.draftKey(for: Support.thread))
        defer { ComposerDraftStore.live.setDraft("", attachments: [], for: key) }
        let review = try await snapshotReview(files: ["Sources/App.swift", "Sources/Huge.swift"], cut: "Huge", selection: "working-tree")
        let file = try XCTUnwrap(review.visibleFiles.first)
        let target = ReviewCommentTarget(
            sectionId: "working-tree", sectionTitle: "Working tree", filePath: file.path, lines: file.lineRows, startIndex: 2, endIndex: 2
        )
        ComposerDraftStore.live.setDraft(
            ReviewCommentFormatter.formatCommentContext(target: target, comment: "Keep the old name here. Two callers outside this folder still use it, and the next release removes them."),
            attachments: [], for: key
        )
        review.draftChanged(key: key)
        let running = try await snapshotReview(files: ["a.txt"], cut: nil, selection: "run:run-3")

        let board = ThreadBoardViewModel(threadID: "thr", service: SnapshotBoardService())
        await board.load()
        board.isStaleAttentionExpanded = true

        let links = LiveGoatCoreClient.parseThreadLinkedPullRequests(
            ["pullRequests": [
                Self.pullRequest(7010, head: "ios-base", base: "goat2"), Self.pullRequest(7011, head: "ios-review", base: "ios-base"),
            ].map { $0.merging(["additions": 1_204, "deletions": 388]) { $1 } }],
            environmentID: "env-1", projectID: "p"
        )
        let gitLinks = ThreadGitLinkedPullRequest.adding(links, to: links.map {
            ThreadGitLinkedPullRequest(repository: $0.repository, number: $0.number, url: $0.url, additions: 120, deletions: 8, isWatching: true)
        })
        let screens: [(String, AnyView)] = [
            ("review-comment", AnyView(NavigationStack { ThreadReviewScreen(viewModel: review) })),
            ("review-running-turn", AnyView(NavigationStack { ThreadReviewScreen(viewModel: running) })),
            ("board-clear-all", AnyView(ThreadBoardScreenView(viewModel: board))),
            ("linked-prs", AnyView(VStack(spacing: 24) {
                ThreadPullRequestsContentView(links: links)
                GitOverviewLinkedPullRequestsSection(
                    terminology: .pullRequest, links: gitLinks, canWatch: true, onOpen: { _ in }, onToggleWatch: { _ in }
                )
                .padding(.horizontal, 16)
                Spacer()
            })),
        ]
        for (name, view) in screens {
            for (scheme, palette) in [(ColorScheme.light, GoatColorPalette.light), (.dark, .dark)] {
                for language in ["en_US", "ko_KR"] {
                    let content = view.environment(\.goatPalette, palette).environment(\.locale, Locale(identifier: language))
                        .preferredColorScheme(scheme).background(palette.screen.color)
                    let png = try await snapshot(content, style: scheme == .dark ? .dark : .light)
                    try png.write(to: directory.appendingPathComponent("\(name)-\(scheme == .dark ? "dark" : "light")-\(language.prefix(2)).png"))
                }
            }
        }
        #else
        throw XCTSkip("Simulator only")
        #endif
    }

    #if canImport(UIKit)
    @MainActor
    private func snapshotReview(files: [String], cut: String?, selection: String) async throws -> ThreadReviewViewModel {
        let (client, bridge, _) = try await Support.makeClient()
        let base = Self.host(files: files, branch: false)
        bridge.rpcStructuredResponder = { method, raw in
            guard let cut, method == "vcs_patch", raw.contains(cut) else { return base(method, raw) }
            let whole = "diff --git a/Sources/App.swift b/Sources/App.swift\n--- a/Sources/App.swift\n+++ b/Sources/App.swift\n"
                + "@@ -10,3 +10,4 @@ struct App {\n     let name: String\n-    let id: Int\n+    let id: UUID\n+    let title: String\n     let kind: Kind\n"
            return (true, Self.json(["patch": ["patch": whole + "diff --git a/Sources/Huge.swift b/Sources/Huge.swift\n+x\n\n[truncated]", "truncated": true]]), nil, nil)
        }
        let model = Support.makeReviewModel(client: await Support.gated(client))
        model.reviewSelection.select(sectionID: selection, for: Support.thread)
        await model.load()
        return model
    }

    private struct SnapshotBoardService: ThreadBoardServiceProtocol {
        func fetchBoard(threadID: String) async throws -> ThreadBoardSnapshot {
            let start = Date(timeIntervalSince1970: 1_797_900_000)
            func post(_ seq: Int, _ kind: ThreadBoardPostKind, _ author: String, _ body: String, replyTo: Int? = nil) -> ThreadBoardPost {
                ThreadBoardPost(
                    id: "ev\(seq)", seq: seq, authorID: author, authorName: "@\(author)", kind: kind, body: body,
                    createdAt: start.addingTimeInterval(Double(seq) * 600), replyToEventID: replyTo.map { "ev\($0)" }, isEmergency: false
                )
            }
            return ThreadBoardSnapshot(
                boardID: "brd", threadID: threadID, title: "Board",
                members: [
                    ThreadBoardMember(id: "ios-review", alias: "ios-review", status: .working),
                    ThreadBoardMember(id: "ios-git", alias: "ios-git", status: .departed, isActive: false),
                ],
                posts: [
                    post(1, .question, "ios-git", "Which base branch should the stack use?"),
                    post(2, .urgent, "ios-git", "The simulator lock is taken."),
                    post(3, .instruction, "ios-review", "Use goat2.", replyTo: 1),
                    post(4, .question, "ios-review", "May I change the feed file?"),
                ]
            )
        }
        func postMessage(boardID: String, draft: ThreadBoardPostDraft, clientRequestID: String) async throws -> ThreadBoardPost {
            throw ThreadBoardError.readOnly
        }
        func resolvePost(boardID: String, postID: String) async throws -> ThreadBoardPost { throw ThreadBoardError.readOnly }
    }

    @MainActor
    private func snapshot(_ view: some View, style: UIUserInterfaceStyle) async throws -> Data {
        let size = CGSize(width: 390, height: 844)
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = style
        window.rootViewController = UIHostingController(rootView: view)
        window.makeKeyAndVisible()
        defer { window.isHidden = true }
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        format.opaque = true
        var last = Data()
        // Two equal drawings in a row mean the screen is at rest. One flat colour means nothing was drawn.
        await waitUntilPolled("a settled screen") {
            window.rootViewController?.view.layoutIfNeeded()
            let image = UIGraphicsImageRenderer(size: size, format: format).image { window.layer.render(in: $0.cgContext) }
            let next = image.pngData() ?? Data()
            defer { last = next }
            return next == last && Self.colorCount(image) > 8
        }
        return last
    }

    private static func colorCount(_ image: UIImage) -> Int {
        guard let source = image.cgImage, let data = source.dataProvider?.data, let bytes = CFDataGetBytePtr(data) else { return 0 }
        var colors = Set<UInt32>()
        for offset in stride(from: 0, to: CFDataGetLength(data) - 4, by: 4 * 37) {
            colors.insert(UInt32(bytes[offset]) << 16 | UInt32(bytes[offset + 1]) << 8 | UInt32(bytes[offset + 2]))
        }
        return colors.count
    }
    #endif
}
