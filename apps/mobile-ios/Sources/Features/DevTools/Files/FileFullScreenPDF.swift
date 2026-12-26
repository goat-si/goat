#if canImport(UIKit)
import QuickLook
import SwiftUI
import UIKit

/// Stages a copy for Quick Look so sharing cannot modify the workspace file.
struct FileFullScreenPDF: View {
    @Environment(\.locale) private var locale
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
                            ContentUnavailableView(GoatL10n.sourceText("Could not load PDF", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), systemImage: "exclamationmark.triangle",
                                                   description: Text(error))
                        } else {
                            ProgressView(GoatL10n.sourceText("Loading PDF…", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                        }
                    }
                    .toolbar { ToolbarItem(placement: .cancellationAction) { Button(GoatL10n.sourceText("Done", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), action: close) } }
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
