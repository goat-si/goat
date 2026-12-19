import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence for P10T1-08: Machines sheet rows whose counts come from each thread status, archived threads
/// left out. Light and Dark; set MACHINES_EVIDENCE_DIR to write PNGs.
@MainActor
final class FleetThreadCountsRenderTests: XCTestCase {
    private static func thread(_ id: String, on machine: String, _ status: ThreadListStatus, archived: Bool = false) -> ThreadSummary {
        ThreadSummary(
            id: id, title: id, projectName: "p", machineName: machine, previewText: "",
            runState: status.runState, unreadCount: 0, isPinned: false, isArchived: archived,
            machineID: machine, status: status
        )
    }

    static let fleet: [FleetMachineSummary] = {
        let machines = ["mac-studio", "macbookpro2", "cc-linux-01"].map {
            MachineSummary(id: $0, name: $0, transportLabel: "LAN", status: .online, activeThreadCount: 0)
        }
        let threads = [
            thread("a", on: "mac-studio", .approval), thread("b", on: "mac-studio", .input),
            thread("c", on: "mac-studio", .working), thread("d", on: "mac-studio", .approval, archived: true),
            thread("e", on: "macbookpro2", .working), thread("f", on: "macbookpro2", .waiting),
            thread("g", on: "macbookpro2", .request), thread("h", on: "macbookpro2", .working, archived: true),
            thread("i", on: "cc-linux-01", .request), thread("j", on: "cc-linux-01", .failed),
            thread("k", on: "cc-linux-01", .limited), thread("l", on: "cc-linux-01", .ready),
        ]
        return FleetMachineSummary.fleet(from: machines, threads: threads)
    }()

    func testMachinesSheetCountsFromThreadStatus() throws {
        let fleet = Self.fleet
        XCTAssertEqual(fleet.map(FleetRowCopy.metaLabel), ["Needs you · 2", "Online · 2 working", "Online"])
        let items = FleetModel.listItems(
            fleet, query: "", filter: .all, pinnedIds: [], recentIds: [], includeAllOption: true, preserveOrder: false
        )
        for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
            let view = VStack(spacing: 0) {
                FleetSwitcherTitle(counts: FleetModel.counts(fleet))
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 14)
                FleetSwitcherListSection(
                    machines: fleet, items: items, selectedEnvironmentId: nil, hubEnvironmentId: nil,
                    onSelect: { _ in }, onTogglePin: { _ in }
                )
                .padding(.bottom, 16)
                FleetSwitcherFooter(onPair: {})
            }
            .frame(width: 393, alignment: .topLeading)
            .fixedSize(horizontal: false, vertical: true)
            .background(palette.sheet.color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 3
            let image = try XCTUnwrap(renderer.cgImage, suffix)
            XCTAssertGreaterThan(image.height, 300)
            if let dir = ProcessInfo.processInfo.environment["MACHINES_EVIDENCE_DIR"] {
                let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-machines-thread-counts-\(suffix).png")
                let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(destination, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination))
            }
        }
    }
}

