import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Opt-in Light and Dark headless renders of FileAudioPreview, FileVideoPreview poster,
/// and DelimitedTableView. Set `TEST_RUNNER_GOAT_SNAPSHOT_DIR` when running `xcodebuild test`.
@MainActor
final class FileViewersMediaSnapshotTests: XCTestCase {
    func testWriteMediaViewerHeadlessSnapshots() throws {
        let env = ProcessInfo.processInfo.environment
        guard let path = env["GOAT_SNAPSHOT_DIR"] ?? env["TEST_RUNNER_GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR or GOAT_SNAPSHOT_DIR to write snapshots")
        }
        #if canImport(UIKit)
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)

        let sampleCSV = Self.makeSampleTruncatedCSV()
        let actions = FileMediaActionsModel(
            source: FileMediaActionsSource(
                name: "demo-recording.mp4",
                mimeType: "video/mp4",
                fullPath: "/workspace/demo-recording.mp4",
                relativePath: "demo-recording.mp4",
                environmentId: "preview"
            ),
            canReadMedia: true,
            loadData: { Data() }
        )

        var written: [String] = []
        let size = CGSize(width: 393, height: 852)
        for (theme, palette, scheme) in [
            ("light", GoatColorPalette.light, ColorScheme.light),
            ("dark", GoatColorPalette.dark, ColorScheme.dark),
        ] {
            let audioController = FileAudioPreviewController(
                previewCurrentTime: 42,
                previewDuration: 195,
                isLoaded: true,
                isPlaying: false
            )
            let audioView = FileAudioPreview(
                url: URL(string: "https://example.invalid/clip.m4a"),
                controller: audioController,
                onRetry: {}
            )
            let audioFile = directory.appendingPathComponent("s6c-audio-preview-\(theme)-headless@2x.png")
            try render(
                AnyView(audioView.environment(\.goatPalette, palette)),
                size: size,
                scheme: scheme,
                to: audioFile
            )
            written.append(audioFile.lastPathComponent)

            let videoView = FileVideoPreview(
                name: "demo-recording.mp4",
                resolveURL: { URL(fileURLWithPath: "/dev/null") },
                actions: actions
            )
            let videoFile = directory.appendingPathComponent("s6c-video-poster-\(theme)-headless@2x.png")
            try render(
                AnyView(videoView.environment(\.goatPalette, palette)),
                size: size,
                scheme: scheme,
                to: videoFile
            )
            written.append(videoFile.lastPathComponent)

            let tableView = DelimitedTableView(contents: sampleCSV, delimiter: ",")
            let tableFile = directory.appendingPathComponent("s6c-delimited-table-\(theme)-headless@2x.png")
            try render(
                AnyView(tableView.environment(\.goatPalette, palette)),
                size: size,
                scheme: scheme,
                to: tableFile
            )
            written.append(tableFile.lastPathComponent)
        }
        XCTAssertEqual(written.count, 6)
        #else
        _ = path
        throw XCTSkip("Simulator snapshots require UIKit")
        #endif
    }

    private static func makeSampleTruncatedCSV() -> String {
        var lines = [
            "Service,Region,Latency (ms),Status",
            "goat2-host,us-west-2,14.2,Healthy",
            "pen-relay,ap-northeast-2,28.7,Healthy",
            "\"worker, alpha\",eu-central-1,41.9,\"Degraded\"",
            "edge-cache,us-east-1",
        ]
        for row in 5...105 {
            lines.append("node-\(row),us-west-2,\(10 + (row % 35)).\(row % 10),Healthy")
        }
        return lines.joined(separator: "\n")
    }

    #if canImport(UIKit)
    private func render(_ view: AnyView, size: CGSize, scheme: ColorScheme, to url: URL) throws {
        let controller = UIHostingController(rootView: view.environment(\.colorScheme, scheme))
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        controller.safeAreaRegions = []
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.35))
        controller.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { context in
            controller.view.layer.render(in: context.cgContext)
        }
        try XCTUnwrap(image.pngData()).write(to: url)
        window.isHidden = true
    }
    #endif
}
