// SwiftUI cross-pane drag-and-drop target modifier for iPad Split View (PAR-15).
// Uses recessed monochrome hairline chrome per `DESIGN.md` (zero neon glow, zero AI-slop SVGs).

import Foundation
import SwiftUI
import UniformTypeIdentifiers

private struct AdaptivePaneDropModifier: ViewModifier {
    @Environment(\.goatPalette) private var palette

    let threadID: String
    let state: AdaptiveWorkspaceState
    let existingAttachmentCount: Int
    let policy: AdaptiveDropPolicy
    let onDropAttachments: ((String, AdaptiveDropBatchResult) -> Void)?

    @State private var isDropTargeted = false

    private static let acceptedTypes: [UTType] = [
        .fileURL,
        .image,
        .utf8PlainText,
        .plainText,
    ]

    func body(content: Content) -> some View {
        content
            .onDrop(of: Self.acceptedTypes, isTargeted: $isDropTargeted) { providers in
                guard !providers.isEmpty else { return false }
                let capturedThreadID = threadID
                let capturedCount = existingAttachmentCount
                let capturedPolicy = policy
                let capturedHandler = onDropAttachments
                let capturedState = state
                Task { @MainActor in
                    let rawPayloads = await Self.loadPayloads(from: providers)
                    let result = AdaptiveDropNormalizer.normalize(
                        payloads: rawPayloads,
                        existingAttachmentCount: capturedCount,
                        policy: capturedPolicy
                    )
                    capturedState.applyDropBatch(result, to: capturedThreadID)
                    capturedHandler?(capturedThreadID, result)
                }
                return true
            }
            .onChange(of: isDropTargeted) { _, targeted in
                state.dropTargetedThreadID = targeted ? threadID : (state.dropTargetedThreadID == threadID ? nil : state.dropTargetedThreadID)
            }
            .overlay {
                if isDropTargeted {
                    AdaptiveDropZoneOverlay()
                        .environment(\.goatPalette, palette)
                        .allowsHitTesting(false)
                }
            }
    }

    @MainActor
    private static func loadPayloads(from providers: [NSItemProvider]) async -> [AdaptiveRawDropPayload] {
        var payloads: [AdaptiveRawDropPayload] = []
        payloads.reserveCapacity(providers.count)
        for provider in providers {
            if provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier),
               let payload = await loadFileURLPayload(from: provider)
            {
                payloads.append(payload)
            } else if provider.hasItemConformingToTypeIdentifier(UTType.image.identifier),
                      let payload = await loadImagePayload(from: provider)
            {
                payloads.append(payload)
            } else if provider.hasItemConformingToTypeIdentifier(UTType.plainText.identifier),
                      let text = await loadTextPayload(from: provider)
            {
                payloads.append(.text(text))
            }
        }
        return payloads
    }

    private static func loadFileURLPayload(from provider: NSItemProvider) async -> AdaptiveRawDropPayload? {
        let suggested = provider.suggestedName
        return await withCheckedContinuation { continuation in
            provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { item, _ in
                let url: URL?
                if let direct = item as? URL {
                    url = direct
                } else if let data = item as? Data {
                    url = URL(dataRepresentation: data, relativeTo: nil)
                } else {
                    url = nil
                }
                guard let url else {
                    continuation.resume(returning: nil)
                    return
                }
                let didStartScope = url.startAccessingSecurityScopedResource()
                defer {
                    if didStartScope {
                        url.stopAccessingSecurityScopedResource()
                    }
                }
                let values = try? url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey, .contentTypeKey])
                continuation.resume(
                    returning: .file(
                        url: url,
                        fileName: suggested ?? url.lastPathComponent,
                        mimeType: values?.contentType?.preferredMIMEType,
                        byteSize: values?.fileSize.map(Int64.init),
                        isRegularFile: values?.isRegularFile ?? false,
                        isSymbolicLink: values?.isSymbolicLink ?? false
                    )
                )
            }
        }
    }

    private static func loadImagePayload(from provider: NSItemProvider) async -> AdaptiveRawDropPayload? {
        let suggested = provider.suggestedName
        let preferredType = provider.registeredTypeIdentifiers
            .compactMap { UTType($0) }
            .first(where: { $0.conforms(to: .image) }) ?? .image
        return await withCheckedContinuation { continuation in
            provider.loadDataRepresentation(forTypeIdentifier: preferredType.identifier) { data, _ in
                guard let data else {
                    continuation.resume(returning: nil)
                    return
                }
                continuation.resume(
                    returning: .image(
                        data: data,
                        suggestedFileName: suggested,
                        mimeType: preferredType.preferredMIMEType
                    )
                )
            }
        }
    }

    private static func loadTextPayload(from provider: NSItemProvider) async -> String? {
        await withCheckedContinuation { continuation in
            provider.loadItem(forTypeIdentifier: UTType.plainText.identifier, options: nil) { item, _ in
                if let text = item as? String {
                    continuation.resume(returning: text)
                } else if let data = item as? Data, let text = String(data: data, encoding: .utf8) {
                    continuation.resume(returning: text)
                } else {
                    continuation.resume(returning: nil)
                }
            }
        }
    }
}

private struct AdaptiveDropZoneOverlay: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    var body: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(palette.foreground.color.opacity(0.35), lineWidth: 1)
                .background(
                    RoundedRectangle(cornerRadius: 14, style: .continuous)
                        .fill(palette.screen.color.opacity(0.65))
                )
            HStack(spacing: 8) {
                Image(systemName: "arrow.down.doc")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)
                Text(GoatL10n.string(forKey: "adaptive_drop_to_attach", defaultValue: "Drop to attach", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
            .background(palette.card.color, in: Capsule())
            .overlay(
                Capsule()
                    .strokeBorder(palette.hairlineColor, lineWidth: GoatTokens.Layout.hairlineWidth)
            )
        }
        .padding(12)
    }
}

public extension View {
    func adaptiveSplitDropTarget(
        threadID: String,
        state: AdaptiveWorkspaceState,
        existingAttachmentCount: Int = 0,
        policy: AdaptiveDropPolicy = .default,
        onDropAttachments: ((String, AdaptiveDropBatchResult) -> Void)? = nil
    ) -> some View {
        modifier(
            AdaptivePaneDropModifier(
                threadID: threadID,
                state: state,
                existingAttachmentCount: existingAttachmentCount,
                policy: policy,
                onDropAttachments: onDropAttachments
            )
        )
    }
}
