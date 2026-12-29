import Foundation

extension NewTaskFlowStore {
    /// Adds a file to the draft. Its size is checked before it is read.
    func addDraftFile(name: String, mimeType: String, file: SentAttachmentFile) async -> String? {
        do {
            let size = try file.url.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0
            guard Int64(size) <= ThreadDetailViewModel.maxFileAttachmentBytes else {
                return ThreadDetailViewModel.fileSizeLimitErrorMessage(fileName: name, isKorean: GoatL10n.isKoreanLocale(GoatL10n.activeLocale))
            }
            let data = try await Task.detached(priority: .userInitiated) { try Data(contentsOf: file.url, options: .mappedIfSafe) }.value
            return await addDraftFile(name: name, mimeType: mimeType, data: data)
        } catch {
            return error.localizedDescription
        }
    }
}
