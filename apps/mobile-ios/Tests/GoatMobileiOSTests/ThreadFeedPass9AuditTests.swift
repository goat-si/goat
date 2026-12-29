import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Parity pass 9, appendix O2 rows for the feed: P9O2-04 (direct document and SVG links preview in the app),
/// P9O2-05 (copy-path menus on workspace media links in selectable text), P9O2-06 (headings keep per-link menus),
/// P9O2-07 (home, drive and UNC paths in link and media menus).
@MainActor
final class ThreadFeedPass9AuditTests: XCTestCase {

    // MARK: P9O2-07, RN features/files/filePath.ts:37-46,68-117, goat2-client mediaPath.ts:38-67

    func testHomePathsExpandFromTheWorkspaceRoot() {
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("~/notes/a.md", root: "/Users/jun/repo")), ["/Users/jun/notes/a.md", nil])
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("~/repo/src/a.swift", root: "/Users/jun/repo")), ["/Users/jun/repo/src/a.swift", "src/a.swift"])
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("~/a.md", root: "/home/dev/repo")), ["/home/dev/a.md", nil])
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("~/a.md", root: "C:\\Users\\jun\\repo")), ["C:\\Users\\jun\\a.md", nil])
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("~/a.md", root: "/srv/repo")), ["~/a.md", nil], "home unknown: the written path, for the host to expand (mediaReference.ts)")
        XCTAssertNil(ThreadFeedLinkMenu.menu(href: "~/a.md", label: "a", workspaceRoot: "/srv/repo", canOpenFile: false))
    }

    func testWindowsDriveAndUNCPathsAreAbsolute() {
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("C:\\repo\\src\\a.ts", root: "C:\\repo")), ["C:\\repo\\src\\a.ts", "src/a.ts"])
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("c:/REPO/src/a.ts", root: "C:\\repo\\")), ["c:/REPO/src/a.ts", "src/a.ts"], "drive paths compare without case")
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("src/a.ts", root: "C:\\repo\\")), ["C:\\repo\\src\\a.ts", "src/a.ts"])
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("D:\\other\\a.ts", root: "C:\\repo")), ["D:\\other\\a.ts", nil])
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("\\\\server\\share\\a.txt", root: "/repo")), ["\\\\server\\share\\a.txt", nil])
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("/repo/src/a.ts", root: "/repo")), ["/repo/src/a.ts", "src/a.ts"], "POSIX unchanged")
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("docs/a.md", root: "/repo/")), ["/repo/docs/a.md", "docs/a.md"], "POSIX unchanged")
    }

    private func pair(_ value: (fullPath: String?, relativePath: String?)) -> [String?] { [value.fullPath, value.relativePath] }
}
