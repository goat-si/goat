import SwiftUI
import PDFKit

struct FilePdfPreview: View {
    @Environment(\.locale) private var locale
    let url: URL
    var fixture = false
    @State private var pdf: PDFDocument?
    @State private var error: String?
    @Environment(\.openURL) private var openURL

    static func document(from data: Data) -> PDFDocument? {
        guard data.starts(with: Data("%PDF-".utf8)) else { return nil }
        return PDFDocument(data: data)
    }

    var body: some View {
        Group {
            if let pdf { FilePdfView(document: pdf, openURL: openURL) }
            else if let error {
                VStack {
                    Text(GoatL10n.sourceText("Could not load PDF", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))).bold()
                    Text(error)
                }.padding()
            } else { ProgressView(GoatL10n.sourceText("Loading PDF…", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) }
        }.task { await load() }
    }

    @MainActor private func load() async {
        error = nil
        pdf = nil
        do {
            let data: Data
            if fixture {
                guard let generated = PreviewFileFixtures.pdfData() else { throw URLError(.cannotCreateFile) }
                data = generated
            } else if url.isFileURL { data = try Data(contentsOf: url) }
            else {
                guard ["http", "https"].contains(url.scheme?.lowercased() ?? "") else {
                    throw URLError(.unsupportedURL)
                }
                let (received, response) = try await URLSession.shared.data(from: url)
                guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode) else {
                    throw URLError(.badServerResponse)
                }
                data = received
            }
            guard let document = Self.document(from: data) else { throw URLError(.cannotDecodeContentData) }
            pdf = document
        } catch { self.error = error.localizedDescription }
    }
}

@MainActor struct FilePdfView {
    let document: PDFDocument
    let openURL: OpenURLAction

    func makeCoordinator() -> Coordinator { Coordinator(openURL: openURL) }

    func makePDFView(coordinator: Coordinator) -> PDFView {
        let view = PDFView()
        view.autoScales = true
        view.delegate = coordinator
        view.document = document
        return view
    }

    @MainActor final class Coordinator: NSObject, @preconcurrency PDFViewDelegate {
        var openURL: OpenURLAction
        init(openURL: OpenURLAction) { self.openURL = openURL }

        func pdfViewWillClick(onLink sender: PDFView, with url: URL) {
            guard url.scheme?.lowercased() == "https", FileNavigationPolicy.allowsExternal(url.absoluteString) else { return }
            openURL(url)
        }
    }
}

#if canImport(UIKit)
extension FilePdfView: UIViewRepresentable {
    func makeUIView(context: Context) -> PDFView { makePDFView(coordinator: context.coordinator) }
    func updateUIView(_ view: PDFView, context: Context) { context.coordinator.openURL = openURL; view.document = document }
}
#elseif canImport(AppKit)
extension FilePdfView: NSViewRepresentable {
    func makeNSView(context: Context) -> PDFView { makePDFView(coordinator: context.coordinator) }
    func updateNSView(_ view: PDFView, context: Context) { context.coordinator.openURL = openURL; view.document = document }
}
#endif
