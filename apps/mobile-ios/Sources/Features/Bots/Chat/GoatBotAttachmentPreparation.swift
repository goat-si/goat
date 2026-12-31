import Foundation

struct GoatBotPreparedAttachment: Sendable {
    let data: Data
    let fileName: String
    let mimeType: String
}

enum GoatBotAttachmentPreparationFailure: Error, Sendable {
    case imageTooLarge
    case fileTooLarge(limitBytes: Int)
}

enum GoatBotAttachmentPreparation {
    static func fileTooLarge(maxUploadBytes: Int?) -> GoatBotAttachmentPreparationFailure {
        .fileTooLarge(limitBytes: min(maxUploadBytes ?? GoatBotAttachmentAdmission.fileLimitBytes, GoatBotAttachmentAdmission.fileLimitBytes))
    }

    /// A file that is too large is refused before it is read.
    static func read(_ url: URL, mimeType: String, maxUploadBytes: Int?) throws -> Data {
        if let size = try url.resourceValues(forKeys: [.fileSizeKey]).fileSize,
           GoatBotAttachmentAdmission.validate(byteCount: size, mimeType: mimeType, maxUploadBytes: maxUploadBytes) == .fileTooLarge {
            throw fileTooLarge(maxUploadBytes: maxUploadBytes)
        }
        return try Data(contentsOf: url)
    }

    static func prepare(
        data: Data,
        fileName: String,
        mimeType: String,
        maxUploadBytes: Int?
    ) throws -> GoatBotPreparedAttachment {
        let name = fileName.trimmingCharacters(in: .whitespaces).isEmpty ? "file" : fileName
        switch GoatBotAttachmentAdmission.validate(byteCount: data.count, mimeType: mimeType, maxUploadBytes: maxUploadBytes) {
        case .allowed:
            return GoatBotPreparedAttachment(data: data, fileName: name, mimeType: mimeType)
        case .fileTooLarge:
            throw fileTooLarge(maxUploadBytes: maxUploadBytes)
        case .imageRequiresResize:
            let fitted: ComposerImageFit.Image
            do {
                fitted = try ComposerImageFit.sendable(data, name: name, mimeType: mimeType)
            } catch {
                throw GoatBotAttachmentPreparationFailure.imageTooLarge
            }
            guard GoatBotAttachmentAdmission.validatePrepared(byteCount: fitted.data.count, mimeType: fitted.mimeType, maxUploadBytes: maxUploadBytes) == .allowed else {
                throw GoatBotAttachmentPreparationFailure.imageTooLarge
            }
            return GoatBotPreparedAttachment(data: fitted.data, fileName: fitted.name, mimeType: fitted.mimeType)
        case .imageTooLarge:
            throw GoatBotAttachmentPreparationFailure.imageTooLarge
        }
    }
}

extension GoatBotFullViewModel {
    /// Copies picked files into the chat's staging folder (RN pickComposerFiles), under the RN count and image limits.
    public func stageFiles(_ urls: [URL], expectedGeneration: Int? = nil) {
        guard let home = attachmentHome(of: expectedGeneration) else { return }
        for url in urls {
            let accessing = url.startAccessingSecurityScopedResource()
            defer { if accessing { url.stopAccessingSecurityScopedResource() } }
            let name = url.lastPathComponent, mimeType = Self.mimeType(for: url)
            do {
                let data = try GoatBotAttachmentPreparation.read(url, mimeType: mimeType, maxUploadBytes: home.maxUploadBytes)
                stageData(data, fileName: name, mimeType: mimeType, failureTitle: GoatBotChatCopy.attachFailed, in: home)
            } catch {
                showAttachmentFailure(error, name: name, title: GoatBotChatCopy.attachFailed, in: home)
            }
        }
    }

    /// Stages the copy of a picked photo or video. A video can be large, so it is read away from the main thread.
    func stagePicked(_ url: URL, in home: GoatBotAttachmentHome, isWanted: @MainActor () -> Bool) async {
        let name = url.lastPathComponent, mimeType = Self.mimeType(for: url), limit = home.maxUploadBytes
        let read = await Task.detached(priority: .userInitiated) {
            Result { try GoatBotAttachmentPreparation.read(url, mimeType: mimeType, maxUploadBytes: limit) }
        }.value
        guard isWanted() else { return }
        do {
            stageData(try read.get(), fileName: name, mimeType: mimeType, failureTitle: GoatBotChatCopy.attachFailed, in: home)
        } catch {
            showAttachmentFailure(error, name: name, title: GoatBotChatCopy.attachFailed, in: home)
        }
    }

    /// Stages one photo or file the pickers handed over as data. A pick that started before a chat switch
    /// (expectedGeneration no longer current) goes to the chat it was picked in. Only a photo that has to be made smaller takes
    /// time, away from the main thread. Send waits for it.
    public func stageData(_ data: Data, fileName: String, mimeType: String, failureTitle: String, expectedGeneration: Int? = nil) {
        guard let home = attachmentHome(of: expectedGeneration) else { return }
        stageData(data, fileName: fileName, mimeType: mimeType, failureTitle: failureTitle, in: home)
    }

    func stageData(_ data: Data, fileName: String, mimeType: String, failureTitle: String, in home: GoatBotAttachmentHome) {
        let waiting = unsentFiles[home.chat]
        guard waiting.attachments.count + waiting.preparing < GoatBotAttachmentLimits.maxCount else {
            unsentFiles[home.chat].alert = GoatBotAlertMessage(
                title: failureTitle,
                message: BotL10n.chatAttachmentLimit(GoatBotAttachmentLimits.maxCount, GoatL10n.activeLocale)
            )
            return
        }
        let limit = home.maxUploadBytes
        guard GoatBotAttachmentAdmission.validate(byteCount: data.count, mimeType: mimeType, maxUploadBytes: limit) == .imageRequiresResize else {
            do {
                try keep(GoatBotAttachmentPreparation.prepare(data: data, fileName: fileName, mimeType: mimeType, maxUploadBytes: limit), in: home)
            } catch {
                showAttachmentFailure(error, name: fileName, title: failureTitle, in: home)
            }
            return
        }
        unsentFiles[home.chat].beingFitted += 1
        Task { [self] in
            let result = await Task.detached(priority: .userInitiated) {
                Result { try GoatBotAttachmentPreparation.prepare(data: data, fileName: fileName, mimeType: mimeType, maxUploadBytes: limit) }
            }.value
            // A removed computer can already be paired again under the same chat key.
            guard unsentFiles.isCurrent(home) else { return }
            unsentFiles[home.chat].beingFitted -= 1
            do { try keep(result.get(), in: home) } catch { showAttachmentFailure(error, name: fileName, title: failureTitle, in: home) }
        }
    }

    private func keep(_ prepared: GoatBotPreparedAttachment, in home: GoatBotAttachmentHome) throws {
        let folder = attachmentStagingDirectory
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        // Every bot chat stages into this folder, so a name counted per chat would overwrite another chat's file.
        let key = UUID().uuidString
        let safeName = prepared.fileName.replacingOccurrences(of: "/", with: "_")
        let staged = folder.appendingPathComponent(GoatBotOutbox.fileName(id: key, original: safeName))
        try prepared.data.write(to: staged, options: .atomic)
        unsentFiles[home.chat].attachments.append(
            ComposerAttachmentItem(
                id: "att-\(key)",
                fileName: safeName,
                mimeType: prepared.mimeType,
                sizeLabel: ByteCountFormatter.string(fromByteCount: Int64(prepared.data.count), countStyle: .file),
                localURI: staged.absoluteString
            )
        )
    }

    private func showAttachmentFailure(_ error: any Error, name: String, title: String, in home: GoatBotAttachmentHome) {
        let locale = GoatL10n.activeLocale
        let name = name.trimmingCharacters(in: .whitespaces).isEmpty ? GoatL10n.sourceText("file", locale: locale) : name
        let message = switch error {
        case GoatBotAttachmentPreparationFailure.imageTooLarge: BotL10n.chatImageTooLarge(name, locale)
        case GoatBotAttachmentPreparationFailure.fileTooLarge(let limit): BotL10n.chatFileTooLarge(name, limit / (1024 * 1024), locale)
        default: BotL10n.failedToRead(name, locale)
        }
        unsentFiles[home.chat].alert = GoatBotAlertMessage(title: title, message: message)
    }
}
