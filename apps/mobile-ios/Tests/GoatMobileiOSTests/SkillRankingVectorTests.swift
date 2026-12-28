import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Reads the vectors the Rust tests write down in `crates/goat2-client-core/tests/fixtures`.
enum RankingFixture {
    struct Usage: Decodable { let id: String; let pickedAtMs: [Int64] }
    struct Context: Decodable { var providerDriver: String?; var usage: [Usage]?; var nowMs: Int64? }
    struct Skill: Decodable {
        let name: String
        var displayName, description, path, scope, source, harnessId, pluginName, providerDriver: String?
        var aliases, alsoIn, alsoInHarnesses: [String]?
        var enabled, userInvocable: Bool?

        var input: FfiSkillRankInput {
            FfiSkillRankInput(
                name: name, displayName: displayName, description: description ?? "", aliases: aliases ?? [], path: path ?? "", scope: scope,
                source: source, harnessId: harnessId, alsoIn: alsoIn ?? [], alsoInHarnesses: alsoInHarnesses ?? [], pluginName: pluginName,
                providerDriver: providerDriver, enabled: enabled, userInvocable: userInvocable
            )
        }
    }

    static func usage(_ rows: [Usage]?) -> [FfiMentionUsage] { (rows ?? []).map { FfiMentionUsage(id: $0.id, pickedAtMs: $0.pickedAtMs) } }

    static func context(_ context: Context?) -> FfiSkillRankContext {
        FfiSkillRankContext(providerDriver: context?.providerDriver, usage: usage(context?.usage), nowMs: context?.nowMs ?? 0)
    }

    static func load<T: Decodable>(_ name: String, as type: T.Type) throws -> T {
        let root = (0..<5).reduce(URL(fileURLWithPath: #filePath)) { url, _ in url.deletingLastPathComponent() }
        return try JSONDecoder().decode(type, from: Data(contentsOf: root.appendingPathComponent("crates/goat2-client-core/tests/fixtures/" + name)))
    }
}

/// The vectors of `crates/goat2-client-core/tests/skill_ranking_golden.rs`, against the Rust core or its stand-in.
final class SkillRankingVectorTests: XCTestCase {
    private struct Fixture: Decodable {
        struct Menu: Decodable {
            struct Input: Decodable { let query: String; let skills: [RankingFixture.Skill]; let context: RankingFixture.Context }
            struct Expect: Decodable { let available, other: [String] }
            let name: String
            let input: Input
            let expect: Expect
        }
        struct Recent: Decodable {
            struct Input: Decodable { let usage: [RankingFixture.Usage]; let nowMs: Int64 }
            let name: String
            let input: Input
            let expect: [String]
        }
        struct Pick: Decodable {
            struct Input: Decodable { let usage: [RankingFixture.Usage]; let id: String; let nowMs: Int64 }
            let name: String
            let input: Input
            let expect: [RankingFixture.Usage]
        }
        struct Sections: Decodable { let menus: [Menu]; let recents: [Recent]; let picks: [Pick] }
        let sections: Sections
    }

    private func sections() throws -> Fixture.Sections { try RankingFixture.load("skill-ranking.json", as: Fixture.self).sections }

    func testTheSkillMenusHaveTheZonesOfTheSharedCore() throws {
        let menus = try sections().menus
        XCTAssertGreaterThan(menus.count, 20)
        for item in menus {
            let rows = composerRankSkillMenu(
                query: item.input.query, skills: item.input.skills.map(\.input), context: RankingFixture.context(item.input.context)
            )
            func lines(_ zone: FfiSkillZone) -> [String] {
                rows.filter { $0.zone == zone }.map { "\($0.index) \($0.id) \($0.badge ?? word($0.source)) +\($0.alsoInCount)" }
            }
            XCTAssertEqual(lines(.available), item.expect.available, item.name)
            XCTAssertEqual(lines(.other), item.expect.other, item.name)
        }
    }

    func testRecentPicksHaveTheOrderOfTheSharedCore() throws {
        let sections = try sections()
        for item in sections.recents {
            XCTAssertEqual(composerRankRecentMentions(usage: RankingFixture.usage(item.input.usage), nowMs: item.input.nowMs), item.expect, item.name)
        }
        for item in sections.picks {
            let kept = composerRecordMentionPick(usage: RankingFixture.usage(item.input.usage), id: item.input.id, nowMs: item.input.nowMs)
            XCTAssertEqual(kept, RankingFixture.usage(item.expect), item.name)
        }
    }

    private func word(_ source: FfiSkillSourceKind) -> String {
        switch source {
        case .workspace: "workspace"
        case .goat: "goat"
        case .agents: "agents"
        case .harness: "harness"
        case .builtIn: "built_in"
        }
    }
}
