import XCTest
@testable import GoatMobileiOSCore

/// RN foldSearchQuery, scoreThreadSearch and rankSearchItems on ThreadSummary.
final class ThreadsSearchRankingTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_762_000_000)

    func testFoldCollapsesCaseAccentsQuotesAndEmptyMarks() {
        XCTAssertEqual(ThreadsSearchRanking.fold("  AUTH  "), "auth")
        XCTAssertEqual(ThreadsSearchRanking.fold("Café"), "cafe")
        XCTAssertEqual(ThreadsSearchRanking.fold("cafe\u{0301}"), "cafe")
        XCTAssertEqual(ThreadsSearchRanking.fold("  \"Fix Sidebar\"  "), "fix sidebar")
        XCTAssertEqual(ThreadsSearchRanking.fold("Don\u{2019}t"), "don't")
        XCTAssertEqual(ThreadsSearchRanking.fold("İSTANBUL"), "istanbul")
        XCTAssertEqual(ThreadsSearchRanking.fold("Σς"), "σσ")
        XCTAssertEqual(ThreadsSearchRanking.fold("# fix"), "# fix")
        XCTAssertEqual(ThreadsSearchRanking.fold("#"), "#")
        XCTAssertEqual(ThreadsSearchRanking.fold("\u{00B4}\u{00B4}\u{00B4}"), "")
        XCTAssertEqual(ThreadsSearchRanking.fold("   "), "")
    }

    func testEmptyFoldedQueryMatchesNothing() {
        let threads = [row("fix", "Fix sidebar lag")]
        XCTAssertEqual(titles("", threads), [])
        XCTAssertEqual(titles("   ", threads), [])
        XCTAssertEqual(titles("#", threads), [])
        XCTAssertEqual(titles("\u{00B4}\u{00B4}\u{00B4}", threads), [])
        XCTAssertEqual(titles("the", threads), [])
    }

    func testExactWholeWordPrefixThenMidWordAndCase() {
        let threads = [
            row("mid", "Fix oauth redirect"),
            row("prefix", "Authentication cleanup"),
            row("notes", "Notes"),
            row("whole", "Share auth across worktrees"),
            row("exact", "Auth"),
        ]
        XCTAssertEqual(titles("AUTH", threads), [
            "Auth",
            "Share auth across worktrees",
            "Authentication cleanup",
            "Fix oauth redirect",
        ])
    }

    func testWholeWordsBeatAPrefixRegardlessOfInputOrder() {
        XCTAssertEqual(titles("share auth", [
            row("prefix", "Share authentication cleanup"),
            row("whole", "Auth across worktrees to share"),
        ]), [
            "Auth across worktrees to share",
            "Share authentication cleanup",
        ])
    }

    func testDiacriticsMatchComposedTitles() {
        XCTAssertEqual(titles("cafe\u{0301}", [
            row("other", "Coffee notes"),
            row("prefix", "Cafeteria plan"),
            row("word", "Café menu"),
            row("exact", "Café"),
        ]), ["Café", "Café menu", "Cafeteria plan"])
    }

    func testOneTypoMatchesOnlyWhenNothingIsStrong() {
        XCTAssertEqual(titles("railwya", [
            row("other", "Trim MCP model lists"),
            row("hit", "Hosting alternatives to Railway"),
        ]), ["Hosting alternatives to Railway"])
        XCTAssertEqual(titles("railway", [
            row("typo", "Railwya notes"),
            row("exact", "Railway hosting"),
        ]), ["Railway hosting"])
        XCTAssertEqual(titles("railwya", [row("hit", "Railway hosting")]), ["Railway hosting"])
        XCTAssertEqual(titles("ing", [row("night", "Nightly build fix")]), [])
        XCTAssertEqual(titles("cron", [row("config", "Config cleanup")]), [])
        XCTAssertEqual(titles("githbu", [row("hub", "GitHub API usage")]), ["GitHub API usage"])
    }

    func testTypedWordsDoNotFallThroughToATypo() {
        XCTAssertEqual(titles("cmd enter", [
            row("external", "Open links external"),
            row("enter", "Fix Cmd+Enter"),
        ]), ["Fix Cmd+Enter"])
    }

    func testApostropheEmojiAndHan() {
        XCTAssertEqual(titles("don't", [row("merge", "Don\u{2019}t merge yet")]), ["Don\u{2019}t merge yet"])
        XCTAssertEqual(titles("🚀", [
            row("plain", "Launch notes"),
            row("rocket", "🚀 Launch checklist"),
        ]), ["🚀 Launch checklist"])
        XCTAssertEqual(titles("搜索", [row("cn", "实现全文搜索")]), ["实现全文搜索"])
        XCTAssertEqual(titles("検索", [row("jp", "新しい検索機能")]), ["新しい検索機能"])
    }

    func testJoinedWordsDigitBoundariesAndDottedSuffixes() {
        XCTAssertEqual(titles("vscode", [
            row("no", "Fix UI bug in sidebar"),
            row("yes", "VS Code extension settings"),
        ]), ["VS Code extension settings"])
        XCTAssertEqual(titles("pnpm12", [
            row("no", "Other"),
            row("yes", "Upgrade to pnpm 12"),
        ]), ["Upgrade to pnpm 12"])
        XCTAssertEqual(titles("ios26", [row("ios", "iOS 26 support")]), ["iOS 26 support"])
        XCTAssertEqual(titles(".ts", [
            row("prefix", "Fix parser.tsx"),
            row("whole", "Rename index.ts"),
        ]), ["Rename index.ts", "Fix parser.tsx"])
        XCTAssertEqual(titles("ci", [row("log", "Decision log")]), [])
        XCTAssertEqual(titles("fixsid", [row("side", "Fix sidebar lag")]), ["Fix sidebar lag"])
        XCTAssertEqual(titles("goat2p", [row("pen", "GOAT 2 Pen vs Gemini")]), ["GOAT 2 Pen vs Gemini"])
        XCTAssertEqual(titles("inth", [row("in", "Show skill names in thread overview")]), [])
    }

    func testFillerWordsAndWorktreePrefixOnTheQuery() {
        XCTAssertEqual(titles("fix the sidebar", [row("fix", "Fix Sidebar Lag")]), ["Fix Sidebar Lag"])
        XCTAssertEqual(titles("\"sidebar lag\"", [row("fix", "Fix sidebar lag")]), ["Fix sidebar lag"])
        for prefix in ["goat2", "t3code"] {
            XCTAssertEqual(titles("\(prefix)/sidebar", [
                row("no", "Notes"),
                row("yes", "Fix sidebar lag"),
            ]), ["Fix sidebar lag"], prefix)
        }
        XCTAssertEqual(titles("# fix", [row("fix", "Fix sidebar lag")]), ["Fix sidebar lag"])
    }

    func testProjectRanksBelowTitleAndSplitContextDoesNotMatch() {
        let title = row("title", "Lakebed plan")
        let project = row("project", "Weekly notes", project: "lakebed")
        XCTAssertEqual(ids("lakebed", [project, title]), ["title", "project"])
        let split = row("split", "Weekly notes", project: "lakebed", machine: "studio")
        XCTAssertEqual(titles("lakebed studio", [split]), [])
        XCTAssertEqual(ids("studio", [split]), ["split"])
    }

    func testPreviewAndRelativeLabelAreNotSearched() {
        let hidden = ThreadSummary(
            id: "preview",
            title: "Notes",
            projectName: "",
            machineName: "",
            previewText: "authentication",
            runState: .idle,
            unreadCount: 0,
            isPinned: false
        )
        XCTAssertEqual(titles("authentication", [hidden]), [])
    }

    func testReferenceMatchUsesTheThreadId() {
        let hit = row("abcd1234ef00", "Notes")
        let miss = row("zzzzzzzzzzzz", "Notes")
        XCTAssertEqual(ids("abcd1234", [miss, hit]), ["abcd1234ef00"])
        XCTAssertEqual(titles("bcdefghi", [row("abcdefghij", "Notes")]), [])
        XCTAssertEqual(ids("abcdefgh", [row("abcdefghij", "Notes")]), ["abcdefghij"])
    }

    func testEqualMatchesKeepInputOrder() {
        XCTAssertEqual(ids("auth", [row("a", "Auth"), row("b", "Auth")]), ["a", "b"])
    }

    private func titles(_ query: String, _ threads: [ThreadSummary]) -> [String] {
        ranked(query, threads).map(\.title)
    }

    private func ids(_ query: String, _ threads: [ThreadSummary]) -> [String] {
        ranked(query, threads).map(\.id)
    }

    private func ranked(_ query: String, _ threads: [ThreadSummary]) -> [ThreadSummary] {
        ThreadsSearchRanking.rank(threads, query: query, now: now)
    }

    private func row(
        _ id: String,
        _ title: String,
        project: String = "",
        machine: String = ""
    ) -> ThreadSummary {
        ThreadSummary(
            id: id,
            title: title,
            projectName: project,
            machineName: machine,
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false
        )
    }
}
