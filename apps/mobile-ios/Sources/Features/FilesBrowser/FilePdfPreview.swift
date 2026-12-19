import SwiftUI
import PDFKit

struct FilePdfPreview: View {
    let url: URL
    var fixture = false
    @State private var pdf: PDFDocument?
    @State private var error: String?
    @State private var revision = 0

    static func document(from data: Data) -> PDFDocument? {
        guard data.starts(with: Data("%PDF-".utf8)) else { return nil }
        return PDFDocument(data: data)
    }

    var body: some View {
        Group {
            if let pdf { FilePdfView(document: pdf) }
            else if let error {
                VStack {
                    Text("Preview failed").bold()
                    Text(error)
                    Button("Retry") { revision += 1 }
                }.padding()
            } else { ProgressView("Preparing preview…") }
        }.task(id: revision) { await load() }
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

@MainActor private struct FilePdfView {
    let document: PDFDocument
    func makePDFView() -> PDFView {
        let view = PDFView()
        view.autoScales = true
        view.document = document
        return view
    }
}

#if canImport(UIKit)
extension FilePdfView: UIViewRepresentable {
    func makeUIView(context: Context) -> PDFView { makePDFView() }
    func updateUIView(_ view: PDFView, context: Context) { view.document = document }
}
#elseif canImport(AppKit)
extension FilePdfView: NSViewRepresentable {
    func makeNSView(context: Context) -> PDFView { makePDFView() }
    func updateNSView(_ view: PDFView, context: Context) { view.document = document }
}
#endif
