import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ThreadMcpAppGatesTests: XCTestCase {
    func testToolRefusalAndReadOnly() async throws {
        var prompted = false
        let gate = ThreadMcpAppGates(server: "Server", confirm: { _ in prompted = true; return true })
        do { try await gate.authorizeTool(name: "tool", title: nil, arguments: [:], callable: false, readOnly: false); XCTFail("must refuse") }
        catch { XCTAssertEqual((error as? ThreadMcpAppHostRefusal)?.message, "This app cannot call that tool.") }
        try await gate.authorizeTool(name: "tool", title: nil, arguments: [:], callable: true, readOnly: true)
        XCTAssertFalse(prompted)
    }
    func testDeclineAndAllowTool() async throws {
        let gate = ThreadMcpAppGates(server: "Server", confirm: { _ in false })
        do { try await gate.authorizeTool(name: "tool", title: nil, arguments: [:], callable: true, readOnly: false); XCTFail("must decline") }
        catch { XCTAssertEqual((error as? ThreadMcpAppHostRefusal)?.message, "Declined by the user.") }
        let allowed = ThreadMcpAppGates(server: "Server", confirm: { _ in true })
        try await allowed.authorizeTool(name: "tool", title: nil, arguments: [:], callable: true, readOnly: false)
    }
    func testLinkRejectsNonHTTP() async throws {
        let gate = ThreadMcpAppGates(server: "Server", confirm: { _ in true })
        do { _ = try await gate.authorizeLink("file:///secret"); XCTFail("must refuse") } catch { }
        let url = try await gate.authorizeLink("https://example.test")
        XCTAssertEqual(url?.host, "example.test")
    }
    func testLinkRejectsControlCharactersAndWhitespace() async {
        let gate = ThreadMcpAppGates(server: "Server", confirm: { _ in true })
        for value in [" https://example.test", "https://example.test/\n", "https:example.test"] {
            do { _ = try await gate.authorizeLink(value); XCTFail("must reject \(value.debugDescription)") } catch { }
        }
    }
    func testMessageRechecksDestination() async {
        var current = "before"
        let gate = ThreadMcpAppGates(server: "Server", confirm: { _ in current = "after"; return true })
        do { try await gate.authorizeMessage("hello", binding: "before", currentBinding: { current }); XCTFail("must refuse") }
        catch { XCTAssertEqual((error as? ThreadMcpAppHostRefusal)?.message, "The conversation changed. Try again.") }
    }
    func testDownloadCap() async {
        let gate = ThreadMcpAppGates(server: "Server", confirm: { _ in true })
        do { try gate.checkDownloadSize(25 * 1024 * 1024 + 1, name: "file"); XCTFail("must refuse") } catch { }
        XCTAssertNoThrow(try gate.checkDownloadSize(25 * 1024 * 1024, name: "file"))
    }
    func testDownloadDeclined() async {
        let gate = ThreadMcpAppGates(server: "Server", confirm: { _ in false })
        do { try await gate.authorizeDownload(names: ["file"]); XCTFail("must decline") }
        catch { XCTAssertEqual((error as? ThreadMcpAppHostRefusal)?.message, "Declined by the user.") }
    }
}
