#if canImport(UIKit)
import QuickLook
import SwiftUI
import UIKit

/// Stages a copy for Quick Look so sharing cannot modify the workspace file.
struct FileFullScreenPDF: View {
    let url: URL
    let name: String
    let fixture: Bool
    let close: () -> Void
    @State private var staged: StagedPDF?
    @State private var error: String?

    var body: some View {
        Group {
            if let staged {
                PDFQuickLook(url: staged.file, name: name, close: close)
            } else {
                NavigationStack {
                    Group {
                        if let error {
                            ContentUnavailableView("Could not load PDF", systemImage: "exclamationmark.triangle",
                                                   description: Text(error))
                        } else {
                            ProgressView("Loading PDF…")
                        }
                    }
                    .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Done", action: close) } }
                }
            }
        }
        .task {
            do { staged = try await StagedPDF.prepare(url: url, name: name, fixture: fixture) }
            catch is CancellationError { }
            catch { self.error = error.localizedDescription }
        }
        .onDisappear { staged?.remove(); staged = nil }
    }
}

struct StagedPDF {
    let file: URL

    static func prepare(url: URL, name: String, fixture: Bool, session: URLSession = .shared) async throws -> StagedPDF {
        try Task.checkCancellation()
        let manager = FileManager.default
        let directory = manager.temporaryDirectory.appendingPathComponent("goat-pdf-preview-\(UUID().uuidString)", isDirectory: true)
        try manager.createDirectory(at: directory, withIntermediateDirectories: true)
        do {
            let basename = (name as NSString).lastPathComponent
            let safeName = basename.isEmpty || basename == "." || basename == ".." ? "Preview.pdf" : basename
            let destination = directory.appendingPathComponent(safeName)
            if fixture {
                guard let data = PreviewFileFixtures.pdfData() else { throw URLError(.cannotCreateFile) }
                try data.write(to: destination, options: .atomic)
            } else if url.isFileURL {
                try manager.copyItem(at: url, to: destination)
            } else {
                guard ["http", "https"].contains(url.scheme?.lowercased() ?? "") else { throw URLError(.unsupportedURL) }
                let (download, response) = try await session.download(from: url)
                defer {
                    if manager.fileExists(atPath: download.path) {
                        do { try manager.removeItem(at: download) }
                        catch { NSLog("Could not remove temporary PDF download") }
                    }
                }
                guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode) else {
                    throw URLError(.badServerResponse)
                }
                try manager.moveItem(at: download, to: destination)
            }
            try Task.checkCancellation()
            return StagedPDF(file: destination)
        } catch {
            do { try manager.removeItem(at: directory) }
            catch { NSLog("Could not remove temporary PDF directory") }
            throw error
        }
    }

    func remove() {
        let manager = FileManager.default
        let directory = file.deletingLastPathComponent()
        guard manager.fileExists(atPath: directory.path) else { return }
        do { try manager.removeItem(at: directory) }
        catch { NSLog("Could not remove temporary PDF directory") }
    }
}

private struct PDFQuickLook: UIViewControllerRepresentable {
    let url: URL
    let name: String
    let close: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator(url: url, name: name, close: close) }

    func makeUIViewController(context: Context) -> UINavigationController {
        let preview = QLPreviewController()
        preview.dataSource = context.coordinator
        preview.navigationItem.leftBarButtonItem = UIBarButtonItem(
            barButtonSystemItem: .done, target: context.coordinator, action: #selector(Coordinator.dismissPreview)
        )
        return UINavigationController(rootViewController: preview)
    }

    func updateUIViewController(_ controller: UINavigationController, context: Context) {
        context.coordinator.close = close
    }

    @MainActor final class Coordinator: NSObject, QLPreviewControllerDataSource {
        let item: Item
        var close: () -> Void
        init(url: URL, name: String, close: @escaping () -> Void) {
            item = Item(url: url, name: name)
            self.close = close
        }
        func numberOfPreviewItems(in controller: QLPreviewController) -> Int { 1 }
        func previewController(_ controller: QLPreviewController, previewItemAt index: Int) -> any QLPreviewItem { item }
        @objc func dismissPreview() { close() }
    }

    final class Item: NSObject, QLPreviewItem {
        let previewItemURL: URL?
        let previewItemTitle: String?
        init(url: URL, name: String) { previewItemURL = url; previewItemTitle = name }
    }
}
#endif
