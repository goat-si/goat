import Foundation
import Observation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Build 19 P0 Live-QA regression & stress suite for `ThreadBoardScreenView` and `ThreadBoardViewModel`.
///
/// Covers a 300-member / 1,000-post coordinator board (exceeding the real Build 18 21-host board of
/// 296 members + ~800 posts that triggered a +653 MB RAM spike and >30s UI freeze):
/// 1. Member roster & composer recipient windowing + disclosure pagination.
/// 2. Activity post latest-window pagination + `jumpToPost(seq:)` window expansion.
/// 3. O(1) indexed live update bursts (no O(N^2) filter/sort blowups) + identical snapshot no-op.
/// 4. Source-level structural guard enforcing direct-child `LazyVStack` (zero eager `VStack` over
///    members/outcomes/escalations/posts and `LazyHStack` for recipients/channels) + zero design-gate
///    violations.
/// 5. Hosted UI layout smoke check proving a 300-member / 1,000-post `ThreadBoardScreenView` lays out
///    smoothly without freezing.
@MainActor
final class Build19ThreadBoardPerfTests: XCTestCase {

    // MARK: - Fixtures

    private actor StressBoardService: ThreadBoardServiceProtocol {
        private let snapshot: ThreadBoardSnapshot

        init(snapshot: ThreadBoardSnapshot) {
            self.snapshot = snapshot
        }

        func fetchBoard(threadID: String) async throws -> ThreadBoardSnapshot {
            snapshot
        }

        func postMessage(
            boardID: String,
            draft: ThreadBoardPostDraft,
            clientRequestID: String
        ) async throws -> ThreadBoardPost {
            ThreadBoardPost(
                id: "evt_posted_\(clientRequestID)",
                seq: snapshot.highWaterSeq + 1,
                authorID: "owner",
                authorName: "@owner",
                kind: draft.isUrgent ? .urgent : draft.kind,
                body: draft.body,
                channel: draft.channel,
                isUrgent: draft.isUrgent,
                isResolved: false,
                replyToSeq: draft.replyToSeq
            )
        }

        func resolvePost(boardID: String, postID: String) async throws -> ThreadBoardPost {
            if let existing = snapshot.posts.first(where: { $0.id == postID }) {
                return existing.resolving()
            }
            return ThreadBoardPost(
                id: postID,
                seq: 0,
                authorID: "owner",
                authorName: "@owner",
                kind: .urgent,
                body: "Resolved",
                isResolved: true
            )
        }
    }

    private static func makeStressSnapshot(
        memberCount: Int = 300,
        postCount: Int = 1_000,
        outcomeCount: Int = 12
    ) -> ThreadBoardSnapshot {
        let channels = ["main", "ios", "android", "backend", "infra"]
        let members: [ThreadBoardMember] = (0..<memberCount).map { idx in
            let status: ThreadBoardMemberStatus
            if idx == 250 || idx == 251 {
                status = .needsYou
            } else if idx >= 200 && idx < 204 {
                status = .working
            } else if idx % 7 == 0 {
                status = .done
            } else {
                status = .waiting
            }
            return ThreadBoardMember(
                id: "bmb_\(idx)",
                alias: "lane-\(idx)",
                threadTitle: "Lane \(idx) Worker",
                hostName: "mac-\(idx % 21)",
                status: status,
                isActive: true,
                lastReadSeq: idx
            )
        }

        let outcomes: [ThreadBoardOutcome] = (0..<outcomeCount).map { idx in
            ThreadBoardOutcome(
                id: "out_\(idx)",
                text: "Ship milestone outcome #\(idx + 1)",
                status: idx == 0 ? .working : .waiting,
                channel: channels[idx % channels.count],
                latestSeq: max(1, (idx + 1) * 50)
            )
        }

        let posts: [ThreadBoardPost] = (1...postCount).map { seq in
            let kind: ThreadBoardPostKind
            let isUrgent: Bool
            let isResolved: Bool
            if seq % 200 == 0 {
                kind = .urgent
                isUrgent = true
                isResolved = false
            } else if seq % 150 == 0 {
                kind = .question
                isUrgent = false
                isResolved = false
            } else if seq % 100 == 0 {
                kind = .urgent
                isUrgent = true
                isResolved = true
            } else {
                kind = .update
                isUrgent = false
                isResolved = false
            }
            return ThreadBoardPost(
                id: "evt_\(seq)",
                seq: seq,
                authorID: "bmb_\(seq % memberCount)",
                authorName: "Lane \(seq % memberCount) Worker",
                kind: kind,
                body: "Coordinator board update #\(seq) across 21-host swarm lane.",
                channel: channels[seq % channels.count],
                timestampLabel: "\(seq % 60)m ago",
                isUrgent: isUrgent,
                isResolved: isResolved,
                replyToSeq: seq > 50 && seq % 25 == 0 ? seq - 40 : nil
            )
        }

        return ThreadBoardSnapshot(
            boardID: "brd_stress_300_1000",
            threadID: "thr_stress_coordinator",
            title: "21-Host Coordinator Swarm",
            goal: ThreadBoardGoal(
                title: "Ship Build 19 P0 stability fixes",
                summary: "300-member / 1,000-post coordinator stress board"
            ),
            outcomes: outcomes,
            members: members,
            posts: posts,
            channels: channels,
            isReadOnly: false,
            canResolve: true,
            highWaterSeq: postCount
        )
    }

    // MARK: - 1. 300-Member / 1,000-Post Load, Prioritization & Windowing

    func testStressBoardLoadWindowsMembersRecipientsAndPostsAndStaysFast() async {
        let snapshot = Self.makeStressSnapshot(memberCount: 300, postCount: 1_000, outcomeCount: 12)
        let service = StressBoardService(snapshot: snapshot)
        let vm = ThreadBoardViewModel(threadID: snapshot.threadID, service: service)

        let loadStart = ContinuousClock.now
        await vm.load()
        let loadElapsed = ContinuousClock.now - loadStart

        XCTAssertLessThan(
            loadElapsed,
            .milliseconds(250),
            "Loading & projecting 300 members + 1,000 posts must be fast, took \(loadElapsed)"
        )

        // Outcomes collapsed to 3 initially.
        XCTAssertEqual(vm.visibleOutcomes.count, ThreadBoardViewModel.defaultVisibleOutcomeLimit)

        // Member roster prioritized (`needsYou` -> `working` -> rest) and windowed to default limit (8).
        XCTAssertEqual(vm.activeMembers.count, 300)
        XCTAssertEqual(vm.visibleMembers.count, ThreadBoardViewModel.defaultVisibleMemberLimit)
        XCTAssertEqual(vm.hiddenMemberCount, 292)
        XCTAssertTrue(vm.hasMoreMembers)
        XCTAssertFalse(vm.isMembersExpanded)
        XCTAssertEqual(vm.visibleMembers[0].status, .needsYou)
        XCTAssertEqual(vm.visibleMembers[1].status, .needsYou)
        XCTAssertEqual(vm.visibleMembers[2].status, .working)
        XCTAssertEqual(vm.visibleMembers[5].status, .working)

        // Composer recipients windowed to default limit (24).
        XCTAssertEqual(vm.visibleComposerRecipients.count, ThreadBoardViewModel.defaultComposerRecipientLimit)
        XCTAssertEqual(vm.hiddenComposerRecipientCount, 276)

        // Activity feed windowed to latest 50 posts (`#951 ... #1000`).
        XCTAssertEqual(vm.filteredPosts.count, 1_000)
        XCTAssertEqual(vm.visiblePosts.count, ThreadBoardViewModel.defaultVisiblePostLimit)
        XCTAssertEqual(vm.visiblePosts.first?.seq, 951)
        XCTAssertEqual(vm.visiblePosts.last?.seq, 1_000)
        XCTAssertEqual(vm.hiddenEarlierPostCount, 950)
        XCTAssertTrue(vm.hasEarlierPosts)

        // Repeated filter-count & projection reads must be O(1) cached (200 reads << 20ms).
        let readStart = ContinuousClock.now
        var checksum = 0
        for _ in 0..<200 {
            checksum += vm.count(for: .all)
            checksum += vm.count(for: .urgent)
            checksum += vm.count(for: .unresolved)
            checksum += vm.count(for: .resolved)
            checksum += vm.visiblePosts.count
            checksum += vm.visibleMembers.count
            checksum += vm.urgentEscalations.count
        }
        let readElapsed = ContinuousClock.now - readStart
        XCTAssertGreaterThan(checksum, 0)
        XCTAssertLessThan(
            readElapsed,
            .milliseconds(50),
            "200 repeated cached projection reads must be O(1), took \(readElapsed)"
        )
    }

    // MARK: - 2. Member Disclosure, Composer Recipients & Post Pagination / Jump

    func testMemberDisclosurePostPaginationAndJumpToEarlierSeq() async {
        let snapshot = Self.makeStressSnapshot(memberCount: 300, postCount: 1_000)
        let vm = ThreadBoardViewModel(threadID: snapshot.threadID, service: StressBoardService(snapshot: snapshot))
        await vm.load()

        // Member pagination: 8 -> 40 -> 300 -> collapse back to 8.
        vm.loadMoreMembers()
        XCTAssertEqual(vm.visibleMembers.count, 8 + ThreadBoardViewModel.memberPageSize)
        XCTAssertTrue(vm.isMembersExpanded)

        vm.showAllMembers()
        XCTAssertEqual(vm.visibleMembers.count, 300)
        XCTAssertFalse(vm.hasMoreMembers)

        vm.collapseMembers()
        XCTAssertEqual(vm.visibleMembers.count, ThreadBoardViewModel.defaultVisibleMemberLimit)
        XCTAssertFalse(vm.isMembersExpanded)

        // Selecting a recipient outside the first 24 keeps that recipient visible in the composer strip.
        vm.draft.targetMemberID = "bmb_299"
        XCTAssertTrue(vm.visibleComposerRecipients.contains(where: { $0.id == "bmb_299" }))
        let beforeMore = vm.visibleComposerRecipients.count
        vm.loadMoreComposerRecipients()
        XCTAssertGreaterThan(vm.visibleComposerRecipients.count, beforeMore)

        // Post pagination: 50 -> 100 (`#901 ... #1000`).
        vm.loadEarlierPosts()
        XCTAssertEqual(vm.visiblePosts.count, 100)
        XCTAssertEqual(vm.visiblePosts.first?.seq, 901)
        XCTAssertEqual(vm.hiddenEarlierPostCount, 900)

        // Filter change resets post window cleanly to default (50).
        vm.selectedChannel = "ios"
        XCTAssertEqual(vm.filteredPosts.count, 200)
        XCTAssertEqual(vm.visiblePosts.count, ThreadBoardViewModel.defaultVisiblePostLimit)
        XCTAssertEqual(vm.count(for: .all), 200)

        // Jumping to an early post (`seq = 12`, on a different channel `"android"`) clears the channel
        // filter AND expands `visiblePosts` so `#12` is present for `ScrollViewReader.scrollTo`.
        let nonceBefore = vm.jumpNonce
        vm.jumpToPost(seq: 12)
        XCTAssertEqual(vm.selectedChannel, "all")
        XCTAssertEqual(vm.highlightedSeq, 12)
        XCTAssertEqual(vm.jumpNonce, nonceBefore + 1)
        XCTAssertEqual(vm.visiblePosts.first?.seq, 12)
        XCTAssertTrue(vm.visiblePosts.contains(where: { $0.seq == 12 }))
    }

    // MARK: - 3. O(1) Incremental Live Updates (No O(N^2) Blowup Under 700-Update Burst)

    func testLiveUpdateBurstOn300Member1000PostBoardMaintainsExactStateWithoutQuadraticBlowup() async {
        let snapshot = Self.makeStressSnapshot(memberCount: 300, postCount: 1_000)
        let vm = ThreadBoardViewModel(threadID: snapshot.threadID, service: StressBoardService(snapshot: snapshot))
        await vm.load()

        let initialUrgentCount = vm.urgentEscalations.count
        let initialActionableCount = vm.actionableAttentionCount
        XCTAssertEqual(initialUrgentCount, 5) // seq 200, 400, 600, 800, 1000

        let burstStart = ContinuousClock.now

        // 500 monotonic new live posts (`seq` 1001...1500), including 5 new urgent posts.
        for seq in 1_001...1_500 {
            let isUrgent = (seq % 100 == 0)
            let post = ThreadBoardPost(
                id: "evt_\(seq)",
                seq: seq,
                authorID: "bmb_\(seq % 300)",
                authorName: "Lane \(seq % 300) Worker",
                kind: isUrgent ? .urgent : .update,
                body: "Live swarm update #\(seq)",
                channel: seq % 2 == 0 ? "main" : "ios",
                isUrgent: isUrgent,
                isResolved: false
            )
            vm.applyLiveUpdate(.postUpserted(post))
        }

        // 200 in-place updates (resolving 5 original urgent posts + editing 195 existing posts).
        for seq in [200, 400, 600, 800, 1_000] {
            let resolved = ThreadBoardPost(
                id: "evt_\(seq)",
                seq: seq,
                authorID: "bmb_\(seq % 300)",
                authorName: "Lane \(seq % 300) Worker",
                kind: .urgent,
                body: "Coordinator board update #\(seq) across 21-host swarm lane.",
                channel: ["main", "ios", "android", "backend", "infra"][seq % 5],
                timestampLabel: "\(seq % 60)m ago",
                isUrgent: true,
                isResolved: true
            )
            vm.applyLiveUpdate(.postUpserted(resolved))
        }
        for seq in 1...195 {
            let edited = ThreadBoardPost(
                id: "evt_\(seq)",
                seq: seq,
                authorID: "bmb_\(seq % 300)",
                authorName: "Lane \(seq % 300) Worker",
                kind: .update,
                body: "Edited update #\(seq)",
                channel: ["main", "ios", "android", "backend", "infra"][seq % 5],
                isUrgent: false,
                isResolved: false
            )
            vm.applyLiveUpdate(.postUpserted(edited))
        }

        // Out-of-order backfill post (`seq = 0`).
        vm.applyLiveUpdate(.postUpserted(
            ThreadBoardPost(
                id: "evt_backfill_0",
                seq: 0,
                authorID: "bmb_0",
                authorName: "Lane 0 Worker",
                kind: .update,
                body: "Earliest backfill update"
            )
        ))

        let burstElapsed = ContinuousClock.now - burstStart
        XCTAssertLessThan(
            burstElapsed,
            .milliseconds(600),
            "701 live updates on a 1,000-post board must avoid O(N^2) filter/sort blowups, took \(burstElapsed)"
        )

        // Exact correctness after 701 live mutations.
        XCTAssertEqual(vm.filteredPosts.count, 1_501)
        XCTAssertEqual(vm.count(for: .all), 1_501)
        XCTAssertEqual(vm.filteredPosts.first?.seq, 0)
        XCTAssertEqual(vm.filteredPosts.last?.seq, 1_500)
        XCTAssertEqual(vm.visiblePosts.count, ThreadBoardViewModel.defaultVisiblePostLimit)
        XCTAssertEqual(vm.visiblePosts.first?.seq, 1_451)
        XCTAssertEqual(vm.visiblePosts.last?.seq, 1_500)

        // 5 original urgents resolved (-5), seq 150 question edited to update (-1), 5 new urgents added (+5) -> net -1.
        XCTAssertEqual(vm.urgentEscalations.map(\.seq), [1_500, 1_400, 1_300, 1_200, 1_100])
        XCTAssertEqual(vm.actionableAttentionCount, initialActionableCount - 1)

        // Verify sorted invariant across all 1,501 posts.
        for idx in 1..<vm.filteredPosts.count {
            XCTAssertLessThanOrEqual(vm.filteredPosts[idx - 1].seq, vm.filteredPosts[idx].seq)
        }

        // Identical snapshot replacement is a clean no-op.
        if let current = vm.snapshot {
            vm.applyLiveUpdate(.snapshotReplaced(current))
            XCTAssertEqual(vm.filteredPosts.count, 1_501)
        } else {
            XCTFail("Expected loaded snapshot")
        }
    }

    // MARK: - 4. Draft Typing Isolation (No Unnecessary Feed Observation Invalidation)

    private final class ObservationFlag: @unchecked Sendable {
        private let lock = NSLock()
        private var flagged = false

        var value: Bool {
            lock.withLock { flagged }
        }

        func set() {
            lock.withLock { flagged = true }
        }
    }

    func testTypingInDraftDoesNotTriggerVisiblePostsOrMembersObservation() async {
        let snapshot = Self.makeStressSnapshot(memberCount: 300, postCount: 1_000)
        let vm = ThreadBoardViewModel(threadID: snapshot.threadID, service: StressBoardService(snapshot: snapshot))
        await vm.load()

        let feedInvalidated = ObservationFlag()
        withObservationTracking {
            _ = vm.visiblePosts
            _ = vm.visibleMembers
            _ = vm.urgentEscalations
        } onChange: {
            feedInvalidated.set()
        }

        vm.draft.body = "Typing a steering note while 300 agents run"
        vm.draft.isUrgent = true

        XCTAssertFalse(
            feedInvalidated.value,
            "Mutating draft.body / draft.isUrgent must NOT invalidate visiblePosts / visibleMembers / urgentEscalations"
        )
    }

    // MARK: - 5. Structural LazyVStack & Native Design Gate Regression Guard

    func testBoardScreenUsesDirectChildLazyVStackAndPassesNativeDesignGate() throws {
        let boardDir = NativeDesignGateTests.sourcesDirectory
            .appendingPathComponent("Features/Threads/Board", isDirectory: true)
        let screenPath = boardDir.appendingPathComponent("ThreadBoardScreenView.swift")
        let slicePath = boardDir.appendingPathComponent("ThreadBoardCardSliceViews.swift")

        let screenSource = try String(contentsOf: screenPath, encoding: .utf8)
        let sliceSource = try String(contentsOf: slicePath, encoding: .utf8)

        // Direct-child LazyVStack inside ScrollView (no outer eager VStack defeating laziness).
        XCTAssertTrue(
            screenSource.contains("ScrollView {\n                    LazyVStack("),
            "ThreadBoardScreenView ScrollView must host LazyVStack as its direct child"
        )
        XCTAssertFalse(
            screenSource.contains("ForEach(viewModel.activeMembers)"),
            "ThreadBoardScreenView must never eagerly render all activeMembers without windowing"
        )
        XCTAssertFalse(
            screenSource.contains("ForEach(viewModel.filteredPosts)"),
            "ThreadBoardScreenView must render windowed visiblePosts, never all filteredPosts eagerly"
        )
        XCTAssertTrue(
            screenSource.contains("LazyHStack("),
            "Channel tabs horizontal ScrollView must use LazyHStack"
        )
        XCTAssertTrue(
            sliceSource.contains("LazyHStack("),
            "Composer recipient horizontal ScrollView must use LazyHStack"
        )

        // Native design gate across every file under Features/Threads/Board/.
        let files = try FileManager.default.contentsOfDirectory(at: boardDir, includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "swift" }
        var violations: [String] = []
        for url in files {
            let content = try String(contentsOf: url, encoding: .utf8)
            violations += try NativeDesignGateTests.violations(
                in: content,
                path: "Sources/Features/Threads/Board/\(url.lastPathComponent)"
            )
        }
        XCTAssertEqual(violations, [], "Native design gate violations in Board:\n" + violations.joined(separator: "\n"))
    }

    // MARK: - 6. Hosted Layout Render Smoke on 300-Member / 1,000-Post Board

    func testHostedLayoutOf300Member1000PostBoardCompletesQuickly() async {
        let snapshot = Self.makeStressSnapshot(memberCount: 300, postCount: 1_000)
        let vm = ThreadBoardViewModel(threadID: snapshot.threadID, service: StressBoardService(snapshot: snapshot))
        await vm.load()

        let view = ThreadBoardScreenView(viewModel: vm, onClose: {})
            .frame(width: 390, height: 844)
            .environment(\.goatPalette, .light)
            .environment(\.colorScheme, .light)

        let renderStart = ContinuousClock.now
        #if canImport(UIKit)
        let controller = UIHostingController(rootView: view)
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.setNeedsLayout()
        controller.view.layoutIfNeeded()
        window.isHidden = true
        #elseif canImport(AppKit)
        _ = NSApplication.shared
        let hosting = NSHostingView(rootView: view)
        hosting.frame = NSRect(x: 0, y: 0, width: 390, height: 844)
        hosting.layoutSubtreeIfNeeded()
        #endif
        let renderElapsed = ContinuousClock.now - renderStart

        XCTAssertLessThan(
            renderElapsed,
            .milliseconds(1_000),
            "Initial hosted layout of 300-member / 1,000-post ThreadBoardScreenView must not freeze, took \(renderElapsed)"
        )
    }

    // MARK: - 7. C-Gate Edge Cases: Failed Refresh Isolation, Deduplication, Seq/Channel Mutations & Shrink

    private actor MutableBoardTestService: ThreadBoardServiceProtocol {
        var snapshot: ThreadBoardSnapshot
        var shouldFailNextFetch = false

        init(snapshot: ThreadBoardSnapshot) {
            self.snapshot = snapshot
        }

        func setShouldFailNextFetch(_ fail: Bool) {
            shouldFailNextFetch = fail
        }

        func fetchBoard(threadID: String) async throws -> ThreadBoardSnapshot {
            if shouldFailNextFetch {
                shouldFailNextFetch = false
                throw ThreadBoardError.transport("Simulated refresh failure")
            }
            return snapshot
        }

        func postMessage(
            boardID: String,
            draft: ThreadBoardPostDraft,
            clientRequestID: String
        ) async throws -> ThreadBoardPost {
            ThreadBoardPost(
                id: "evt_\(clientRequestID)",
                seq: snapshot.highWaterSeq + 1,
                authorID: "owner",
                authorName: "@owner",
                kind: draft.kind,
                body: draft.body,
                channel: draft.channel
            )
        }

        func resolvePost(boardID: String, postID: String) async throws -> ThreadBoardPost {
            ThreadBoardPost(id: postID, seq: 1, authorID: "owner", authorName: "@owner", kind: .urgent, body: "", isResolved: true)
        }
    }

    func testFailedRefreshRefusesUpsertAndPreservesLastLoadedSnapshotForCancelRecovery() async {
        let initial = Self.makeStressSnapshot(memberCount: 16, postCount: 40)
        let service = MutableBoardTestService(snapshot: initial)
        let vm = ThreadBoardViewModel(threadID: initial.threadID, service: service)
        await vm.load()
        XCTAssertEqual(vm.filteredPosts.count, 40)

        // Trigger a failed same-thread refresh -> loadState becomes .failed and projections clear.
        await service.setShouldFailNextFetch(true)
        await vm.load()
        if case .failed = vm.loadState {
            XCTAssertTrue(vm.filteredPosts.isEmpty)
        } else {
            XCTFail("Expected .failed state after throwing refresh")
        }

        // Concurrent live upsert while .failed MUST be ignored (no corrupted 1-post overwrite of lastLoadedSnapshot).
        vm.applyLiveUpdate(.postUpserted(
            ThreadBoardPost(
                id: "evt_stray_999",
                seq: 999,
                authorID: "bmb_0",
                authorName: "Lane 0",
                kind: .urgent,
                body: "Stray live event during failed refresh",
                isUrgent: true
            )
        ))
        XCTAssertTrue(vm.filteredPosts.isEmpty)
        XCTAssertTrue(vm.urgentEscalations.isEmpty)
        XCTAssertEqual(vm.count(for: .all), 0)

        // Reloading recovers cleanly with all 40 posts intact.
        await vm.load()
        XCTAssertEqual(vm.filteredPosts.count, 40)
        XCTAssertFalse(vm.filteredPosts.contains(where: { $0.id == "evt_stray_999" }))
    }

    func testDuplicateIDsAndChannelsAreDeduplicatedAndSeqOrChannelMutationsStayConsistent() async {
        let dupSnapshot = ThreadBoardSnapshot(
            boardID: "brd_dup",
            threadID: "thr_dup",
            title: "Dup Test",
            outcomes: [
                ThreadBoardOutcome(id: "out_1", text: "Old outcome", status: .waiting),
                ThreadBoardOutcome(id: "out_1", text: "Latest outcome", status: .working),
            ],
            members: [
                ThreadBoardMember(id: "m_1", alias: "alpha", status: .waiting, isActive: true),
                ThreadBoardMember(id: "m_1", alias: "alpha", status: .working, isActive: true),
                ThreadBoardMember(id: "m_2", alias: "beta", status: .waiting, isActive: true),
            ],
            posts: [
                ThreadBoardPost(
                    id: "evt_dup",
                    seq: 1,
                    authorID: "m_1",
                    authorName: "@alpha",
                    kind: .urgent,
                    body: "Stale duplicate copy",
                    channel: "main",
                    isUrgent: true,
                    isResolved: false
                ),
                ThreadBoardPost(
                    id: "evt_dup",
                    seq: 1,
                    authorID: "m_1",
                    authorName: "@alpha",
                    kind: .urgent,
                    body: "Latest copy",
                    channel: "ios",
                    isUrgent: true,
                    isResolved: false
                ),
                ThreadBoardPost(
                    id: "evt_2",
                    seq: 2,
                    authorID: "m_2",
                    authorName: "@beta",
                    kind: .update,
                    body: "Second post",
                    channel: "main"
                ),
            ],
            channels: ["all", "main", "ios", "ios", "", "main"]
        )
        let vm = ThreadBoardViewModel(threadID: "thr_dup", service: StressBoardService(snapshot: dupSnapshot))
        await vm.load()

        XCTAssertEqual(vm.visibleOutcomes.map(\.text), ["Latest outcome"])
        XCTAssertEqual(vm.activeMembers.map(\.id), ["m_1", "m_2"])
        XCTAssertEqual(vm.activeMembers.first?.status, .working)
        XCTAssertEqual(vm.channelTabs, ["all", "main", "ios"])
        XCTAssertEqual(vm.filteredPosts.map(\.id), ["evt_dup", "evt_2"])
        XCTAssertEqual(vm.filteredPosts.first?.body, "Latest copy")
        XCTAssertEqual(vm.urgentEscalations.count, 1)

        // Resolving evt_dup leaves ZERO orphaned duplicates.
        vm.applyLiveUpdate(.postUpserted(vm.filteredPosts[0].resolving()))
        XCTAssertTrue(vm.urgentEscalations.isEmpty)
        XCTAssertEqual(vm.count(for: .resolved), 1)
        XCTAssertEqual(vm.count(for: .unresolved), 0)

        // In-place channel change updates channel filter counts & membership cleanly.
        vm.selectedChannel = "ios"
        XCTAssertEqual(vm.filteredPosts.map(\.id), ["evt_dup"])
        XCTAssertEqual(vm.count(for: .all), 1)
        vm.applyLiveUpdate(.postUpserted(
            ThreadBoardPost(
                id: "evt_dup",
                seq: 1,
                authorID: "m_1",
                authorName: "@alpha",
                kind: .urgent,
                body: "Moved to main",
                channel: "main",
                isUrgent: true,
                isResolved: true
            )
        ))
        XCTAssertTrue(vm.filteredPosts.isEmpty)
        XCTAssertEqual(vm.count(for: .all), 0)

        // Sequence reassignment (`oldPost.seq != post.seq`) re-orders posts cleanly.
        vm.selectedChannel = "all"
        vm.applyLiveUpdate(.postUpserted(
            ThreadBoardPost(
                id: "evt_dup",
                seq: 5,
                authorID: "m_1",
                authorName: "@alpha",
                kind: .urgent,
                body: "Reassigned to seq 5",
                channel: "main",
                isUrgent: true,
                isResolved: true
            )
        ))
        XCTAssertEqual(vm.filteredPosts.map(\.seq), [2, 5])
        XCTAssertEqual(vm.filteredPosts.last?.id, "evt_dup")

        // `isMembersExpanded` turns false if live snapshot shrinks active members to <= default limit.
        let big = Self.makeStressSnapshot(memberCount: 20, postCount: 5)
        let small = Self.makeStressSnapshot(memberCount: 4, postCount: 5)
        let shrinkVM = ThreadBoardViewModel(threadID: big.threadID, service: StressBoardService(snapshot: big))
        await shrinkVM.load()
        shrinkVM.showAllMembers()
        XCTAssertTrue(shrinkVM.isMembersExpanded)
        shrinkVM.applyLiveUpdate(.snapshotReplaced(small))
        XCTAssertFalse(shrinkVM.isMembersExpanded)
    }

    func testRustProjectorBridgeDeduplicatesDuplicateMemberAndPostIDsOnResetAndUpdate() throws {
        let bridge = RustThreadBoardProjectorBridge()
        let scope = ThreadBoardProjectorScope(
            environmentID: "env-1",
            machineID: "mac-1",
            boardID: "brd_dedup",
            epoch: "ep-1"
        )
        let snapshotJSON = """
        {
          "read": {
            "highWater": 2,
            "events": [
              {"eventId": "ev_1", "seq": 1, "kind": "emergency", "text": "Old copy", "urgent": true, "authorMemberId": "m_1"},
              {"eventId": "ev_1", "seq": 1, "kind": "emergency", "text": "Latest copy", "urgent": true, "authorMemberId": "m_1"}
            ]
          },
          "members": {
            "members": [
              {"memberId": "m_1", "alias": "old-alias", "active": true, "status": "waiting"},
              {"memberId": "m_1", "alias": "new-alias", "active": true, "status": "working"}
            ]
          },
          "plan": {"plan": {"outcomes": []}}
        }
        """
        let patch = try bridge.resetSnapshot(scope: scope, snapshotJSON: snapshotJSON, threadID: "thr_dedup")
        XCTAssertEqual(patch.snapshot.members.count, 1)
        XCTAssertEqual(patch.snapshot.members.first?.alias, "new-alias")
        XCTAssertEqual(patch.snapshot.posts.count, 1)
        XCTAssertEqual(patch.snapshot.posts.first?.body, "Latest copy")

        let receiptJSON = """
        {"type": "receipt", "receipt": {"eventId": "ev_1", "state": "resolved"}}
        """
        let applied = try bridge.applyUpdate(scope: scope, updateJSON: receiptJSON)
        XCTAssertTrue(applied.applied)
        let drained = try bridge.drainSnapshot(scope: scope, fromRevision: patch.revision, threadID: "thr_dedup")
        XCTAssertEqual(drained?.snapshot.posts.count, 1)
        XCTAssertEqual(drained?.snapshot.posts.first?.isResolved, true)
    }
}
