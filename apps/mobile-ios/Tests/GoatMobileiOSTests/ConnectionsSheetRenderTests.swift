import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence for the Environments sheet (RN `Connections`): rows with one open (Reconnect, Remove), and the
/// empty card. The sheet's List is drawn by UIKit, so the rows are composed here the way the sheet groups them. Light and
/// Dark; set PAIRING_EVIDENCE_DIR to write PNGs.
@MainActor
final class ConnectionsSheetRenderTests: XCTestCase {
    private func write<V: View>(_ name: String, _ content: () -> V) throws {
        for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
            let view = VStack(spacing: 0) {
                Capsule().fill(palette.border.color).frame(width: 36, height: 5).padding(.top, 6)
                HStack {
                    Spacer()
                    Text(ConnectionsSheetModel.title).font(.headline).foregroundStyle(palette.foreground.color)
                    Spacer()
                }
                .overlay(alignment: .trailing) {
                    Image(systemName: "plus").font(.body.weight(.medium)).foregroundStyle(palette.foreground.color).padding(.trailing, 20)
                }
                .padding(.vertical, 14)
                content()
                    .padding(16)
                    .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 24, style: .continuous))
                    .padding(.horizontal, 20)
                    .padding(.bottom, 28)
            }
            .frame(width: 393, alignment: .topLeading)
            .fixedSize(horizontal: false, vertical: true)
            .background(palette.sheet.color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 3
            let image = try XCTUnwrap(renderer.cgImage, "\(name) \(suffix)")
            XCTAssertGreaterThan(image.height, 150)
            if let dir = ProcessInfo.processInfo.environment["PAIRING_EVIDENCE_DIR"] {
                let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-\(name)-\(suffix).png")
                let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(destination, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination))
            }
        }
    }

    func testRowsWithOneOpen() throws {
        let records = [
            SettingsMachineRecord(id: "mac-studio", label: "mac-studio", hostAddress: "192.168.1.4:47021", status: .online),
            SettingsMachineRecord(id: "macbookpro2", label: "macbookpro2", status: .connecting),
            SettingsMachineRecord(id: "cc-linux-01", label: "cc-linux-01", status: .offline),
        ]
        try write("environments-sheet-rows") {
            VStack(alignment: .leading, spacing: 18) {
                ForEach(records) { record in
                    ConnectionsSheetRow(record: record, expanded: record.id == "mac-studio", onToggle: {}, onReconnect: {}, onRemove: {})
                }
            }
        }
    }

    func testEmpty() throws {
        try write("environments-sheet-empty") { ConnectionsEmptyCard() }
    }
}
