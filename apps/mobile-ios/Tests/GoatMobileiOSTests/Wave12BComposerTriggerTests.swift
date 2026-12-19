import Foundation
import XCTest

@testable import GoatMobileiOSCore

final class Wave12BComposerTriggerTests: XCTestCase {
    private func slash(
        _ query: String,
        atMessageStart: Bool = true,
        hasThread: Bool = false,
        hasCompactableConversation: Bool = false,
        offersUsageLimits: Bool = false,
        offersSideChat: Bool = false,
        offersFork: Bool = false,
        reservesFork: Bool = false,
        offersClear: Bool = false,
        offersBoard: Bool = false,
        allowInteractionMode: Bool = false,
        providerShowsInteractionModeToggle: Bool = true,
        planModeEnabled: Bool = true,
        providerDriver: String? = nil,
        providerCommands: [(name: String, description: String?)] = []
    ) -> [ComposerTriggerCandidate] {
        composerSlashCommandCandidates(
            query: query,
            atMessageStart: atMessageStart,
            hasThread: hasThread,
            hasCompactableConversation: hasCompactableConversation,
            offersUsageLimits: offersUsageLimits,
            offersSideChat: offersSideChat,
            offersFork: offersFork,
            reservesFork: reservesFork,
            offersClear: offersClear,
            offersBoard: offersBoard,
            allowInteractionMode: allowInteractionMode,
            providerShowsInteractionModeToggle: providerShowsInteractionModeToggle,
            planModeEnabled: planModeEnabled,
            providerDriver: providerDriver,
            providerCommands: providerCommands
        )
    }

    private func titles(_ rows: [ComposerTriggerCandidate]) -> [String] { rows.map(\.title) }

    private func action(_ row: ComposerTriggerCandidate) -> String {
        switch row.action {
        case .clearToken(let command): return "clear:" + command
        case .insert(let value): return "insert:" + value
        case .insertPrefix(let value): return "prefix:" + value
        }
    }

    func testSlashBuiltInOrderCopyAndActions() {
        let rows = slash(
            "",
            atMessageStart: true,
            hasThread: true,
            offersSideChat: true,
            offersFork: true,
            offersClear: true,
            offersBoard: true,
            allowInteractionMode: true,
            providerCommands: [(name: "permissions", description: "Inspect approval rules")]
        )
        XCTAssertEqual(
            titles(rows),
            ["/model", "/status", "/board", "/plan", "/default", "/side", "/btw", "/fork", "/clear", "/permissions"]
        )
        XCTAssertEqual(rows.map(action), [
            "clear:model", "clear:status", "clear:board", "clear:plan", "clear:default",
            "insert:/side", "insert:/btw", "clear:fork", "clear:clear", "insert:/permissions",
        ])
        XCTAssertEqual(rows.map(\.id), [
            "cmd:model", "cmd:status", "cmd:board", "cmd:plan", "cmd:default",
            "cmd:side", "cmd:btw", "cmd:fork", "cmd:clear", "pcmd:permissions",
        ])
        let copy = Dictionary(uniqueKeysWithValues: rows.map { ($0.title, $0.subtitle ?? "") })
        XCTAssertEqual(copy["/model"], "Switch model")
        XCTAssertEqual(copy["/status"], "Show session status")
        XCTAssertEqual(copy["/board"], "Open the board")
        XCTAssertEqual(copy["/plan"], "Switch to plan mode")
        XCTAssertEqual(copy["/default"], "Switch to default mode")
        XCTAssertEqual(copy["/side"], "Ask a side question")
        XCTAssertEqual(copy["/btw"], "Same as /side")
        XCTAssertEqual(copy["/fork"], "Fork this thread")
        XCTAssertEqual(copy["/clear"], "Clear context and start a fresh session")
        XCTAssertEqual(copy["/permissions"], "Inspect approval rules")
        XCTAssertEqual(rows.first?.symbol, "terminal")
    }

    func testSlashMessageStartAndSkipRules() {
        let gated = slash("", offersSideChat: true, offersFork: true, offersClear: true, offersBoard: true, allowInteractionMode: false)
        XCTAssertEqual(titles(gated), ["/model", "/status", "/board", "/side", "/btw", "/fork", "/clear"])

        let mid = slash(
            "",
            atMessageStart: false,
            offersSideChat: true,
            offersFork: true,
            offersClear: true,
            offersBoard: true,
            allowInteractionMode: true,
            providerDriver: "codex",
            providerCommands: [(name: "permissions", description: "Inspect approval rules")]
        )
        XCTAssertEqual(titles(mid), ["/model", "/status", "/board", "/plan", "/default"])

        let providers = [
            (name: "compact", description: "Compact the conversation"),
            (name: "fork", description: "Provider fork"),
            (name: "clear", description: "Provider clear"),
            (name: "board", description: "Provider board"),
            (name: "usage-limits", description: "Show this provider's usage limits"),
            (name: "feedback", description: "Send feedback"),
            (name: "permissions", description: "Inspect approval rules"),
        ]
        let skipped = slash(
            "",
            hasThread: false,
            offersUsageLimits: true,
            reservesFork: true,
            offersClear: true,
            offersBoard: true,
            providerDriver: "codex",
            providerCommands: providers
        )
        XCTAssertEqual(titles(skipped), ["/model", "/status", "/board", "/clear", "/permissions"])

        let kept = slash(
            "",
            hasThread: true,
            hasCompactableConversation: true,
            offersUsageLimits: true,
            providerDriver: "codex",
            providerCommands: providers
        )
        XCTAssertEqual(
            titles(kept),
            ["/model", "/status", "/compact", "/fork", "/clear", "/board", "/usage-limits", "/feedback", "/permissions"]
        )
        XCTAssertEqual(kept.first { $0.title == "/usage-limits" }.map(action), "clear:usage-limits")
        XCTAssertEqual(kept.first { $0.title == "/feedback" }.map(action), "insert:/feedback")

        let claudeFeedback = slash(
            "",
            hasThread: false,
            providerDriver: "claude",
            providerCommands: [(name: "feedback", description: "Send feedback")]
        )
        XCTAssertTrue(titles(claudeFeedback).contains("/feedback"))

        let limitsWithoutOffer = slash(
            "",
            hasThread: false,
            offersUsageLimits: false,
            providerCommands: [(name: "usage-limits", description: nil)]
        )
        XCTAssertEqual(limitsWithoutOffer.last?.title, "/usage-limits")
        XCTAssertNil(limitsWithoutOffer.last?.subtitle)
    }

    func testSlashQueryRanksByScoreThenIndex() {
        let status = slash("sta")
        XCTAssertEqual(titles(status), ["/status"])

        let stripped = slash("/status")
        XCTAssertEqual(titles(stripped), ["/status"])

        let tie = slash(
            "zz",
            atMessageStart: true,
            providerCommands: [
                (name: "zzaa", description: "Alpha"),
                (name: "zzbb", description: "Beta"),
            ]
        )
        XCTAssertEqual(titles(tie), ["/zzaa", "/zzbb"])

        let described = slash(
            "change",
            atMessageStart: true,
            providerCommands: [(name: "zzz", description: "Explain this change")]
        )
        XCTAssertEqual(titles(described), ["/zzz"])

        XCTAssertEqual(titles(slash("zzzz-no-match")), [])
    }

    /// Bare-@ category glyphs follow RN ComposerCommandPopover.tsx:167-177 itemIcon.
    func testBareMentionCategorySymbolsMatchRN() {
        XCTAssertEqual(composerBareMentionCategories.map(\.symbol), ["cube", "desktopcomputer", "folder", "text.bubble"])
    }

    /// RN shows /plan and /default only when allowInteractionMode && providerOffersPlan (use-composer-command-menu.ts:156-157),
    /// and providerOffersPlan = PLAN_MODE_ENABLED && showInteractionModeToggle (legacy-plan-mode.ts:20-21).
    func testPlanCommandsNeedPlanModeAndProviderToggle() {
        XCTAssertFalse(composerPlanModeEnabled)
        let shipping = composerSlashCommandCandidates(query: "", atMessageStart: true, hasThread: true, allowInteractionMode: true, providerShowsInteractionModeToggle: true)
        XCTAssertEqual(titles(shipping), ["/model", "/status"])
        XCTAssertEqual(titles(slash("", allowInteractionMode: true, providerShowsInteractionModeToggle: false)), ["/model", "/status"])
        XCTAssertEqual(titles(slash("", allowInteractionMode: true)), ["/model", "/status", "/plan", "/default"])
    }
}
