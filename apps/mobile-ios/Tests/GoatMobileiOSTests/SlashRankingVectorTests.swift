import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The vectors of `crates/goat2-client-core/tests/slash_ranking_golden.rs`, against the Rust core or its stand-in.
final class SlashRankingVectorTests: XCTestCase {
    private struct Fixture: Decodable {
        struct Row: Decodable { let name, description: String }
        struct Input: Decodable { let query: String; let commands: [Row]; let skills: [RankingFixture.Skill]; var context: RankingFixture.Context? }
        struct Order: Decodable { let commands, skills: [UInt32] }
        struct Case: Decodable { let name: String; let input: Input; let expect: Order }
        let sections: [String: [Case]]
    }

    func testTheSlashMenuHasTheOrderOfTheSharedCore() throws {
        let cases = try XCTUnwrap(RankingFixture.load("slash-ranking.json", as: Fixture.self).sections["menus"])
        XCTAssertGreaterThan(cases.count, 20)
        for item in cases {
            let order = composerRankSlashMenu(
                query: item.input.query,
                commands: item.input.commands.map { FfiProviderSlashCommandInput(name: $0.name, description: $0.description) },
                skills: item.input.skills.map(\.input),
                context: RankingFixture.context(item.input.context)
            )
            XCTAssertEqual(order.commands, item.expect.commands, item.name)
            XCTAssertEqual(order.skills.map(\.index), item.expect.skills, item.name)
        }
    }

    func testBothComposersShowTheSameOrder() {
        let trigger = ComposerTrigger(kind: .slashCommand, query: "rev", rangeStart: 0, rangeEnd: 4)
        let skills = ["revb", "reva"].map { ComposerSkillEntry(name: $0, displayName: $0, description: "", scope: "global", path: "/s/\($0)") }
        var context = ComposerSlashContext()
        context.skills = skills
        let detail = ComposerSlashCommandCatalog.triggerRows(context, query: "rev").map(\.title)
        let newThread = rankComposerTriggerRows(trigger: trigger, candidates: skills.map { $0.triggerCandidate() }).map(\.title)
        XCTAssertEqual(detail, ["/skill:reva", "/skill:revb"])
        XCTAssertEqual(newThread, detail)
    }
}
