import Foundation

/// A temporary copy of a downloaded file under its own name, for Quick Look and the share sheet.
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
