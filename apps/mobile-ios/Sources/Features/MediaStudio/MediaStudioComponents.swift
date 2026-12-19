import SwiftUI

/// Compact active generation jobs strip with tabular progress bars (`0%..100%`) and status badges.
public struct MediaActiveJobsSection: View {
    @Environment(\.goatPalette) private var palette
    public let jobs: [MediaGenerationJob]
    public let onCancelJob: (String) -> Void

    public init(jobs: [MediaGenerationJob], onCancelJob: @escaping (String) -> Void) {
        self.jobs = jobs
        self.onCancelJob = onCancelJob
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Active jobs")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                Text("\(jobs.count)")
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
                Spacer()
            }

            ForEach(jobs) { job in
                MediaGenerationJobRow(job: job) {
                    onCancelJob(job.jobId)
                }
            }
        }
    }
}

/// One generation job row showing kind, model, status badge, tabular progress bar, and cancel button.
public struct MediaGenerationJobRow: View {
    @Environment(\.goatPalette) private var palette
    public let job: MediaGenerationJob
    public let onCancel: () -> Void

    public init(job: MediaGenerationJob, onCancel: @escaping () -> Void) {
        self.job = job
        self.onCancel = onCancel
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: job.kind.sfSymbol)
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                Text("\(job.modelId) · \(job.aspectRatio)")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                Spacer()
                Text(job.status.label)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(statusColor)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(palette.groupedCard.color)
                    .clipShape(Capsule())
                    .overlay(
                        Capsule()
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
            }

            Text(job.prompt)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(2)

            HStack(spacing: 10) {
                ProgressView(value: Double(max(0, min(100, job.progressPercent))), total: 100.0)
                    .tint(statusColor)
                Text("\(job.progressPercent)%")
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foreground.color)
                    .goatTabularDigits()
                    .frame(minWidth: 36, alignment: .trailing)

                if !job.status.isTerminal {
                    Button(action: onCancel) {
                        Image(systemName: "xmark")
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                            .goatMinTouchTarget()
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Cancel generation job \(job.jobId)")
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
    }

    private var statusColor: Color {
        switch job.status {
        case .queued:
            return palette.foregroundMuted.color
        case .running:
            return palette.focus.color
        case .completed:
            return palette.statusOnline.color
        case .failed:
            return palette.danger.color
        case .cancelled:
            return palette.warning.color
        }
    }
}

/// 2-column gallery tile with kind glyph, aspect ratio pill, resolution/size in tabular digits, and export badge.
public struct MediaAssetGridCard: View {
    @Environment(\.goatPalette) private var palette
    public let asset: MediaAsset
    public let onSelect: () -> Void

    public init(asset: MediaAsset, onSelect: @escaping () -> Void) {
        self.asset = asset
        self.onSelect = onSelect
    }

    public var body: some View {
        Button(action: onSelect) {
            VStack(alignment: .leading, spacing: 10) {
                ZStack(alignment: .topLeading) {
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .fill(palette.groupedCard.color)
                        .frame(height: 112)
                        .overlay(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )
                        .overlay {
                            Image(systemName: asset.kind.sfSymbol)
                                .font(.system(size: 28, weight: .regular))
                                .foregroundStyle(palette.iconMuted.color)
                        }

                    HStack(spacing: 4) {
                        Text(asset.aspectRatio)
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.foreground.color)
                            .goatTabularDigits()
                            .padding(.horizontal, 7)
                            .padding(.vertical, 3)
                            .background(palette.card.color)
                            .clipShape(Capsule())
                            .overlay(
                                Capsule()
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                            )
                        Spacer()
                        if let badge = asset.exportState.badgeLabel {
                            Text(badge)
                                .font(GoatTokens.Typography.badge)
                                .foregroundStyle(exportBadgeColor)
                                .padding(.horizontal, 7)
                                .padding(.vertical, 3)
                                .background(palette.card.color)
                                .clipShape(Capsule())
                                .overlay(
                                    Capsule()
                                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                                )
                        }
                    }
                    .padding(8)
                }

                VStack(alignment: .leading, spacing: 4) {
                    Text(asset.prompt ?? asset.assetId)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)

                    HStack(spacing: 6) {
                        Text(asset.formattedResolution)
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                        Text("·")
                            .foregroundStyle(palette.foregroundMuted.color)
                        Text(MediaByteFormatter.format(asset.byteSize))
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                    }
                    .lineLimit(1)
                }
            }
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatCardStyle(palette)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("\(asset.kind.label), \(asset.aspectRatio), \(asset.formattedResolution)")
    }

    private var exportBadgeColor: Color {
        switch asset.exportState {
        case .idle:
            return palette.foregroundMuted.color
        case .exporting:
            return palette.focus.color
        case .exported:
            return palette.statusOnline.color
        case .failed:
            return palette.danger.color
        }
    }
}

/// Preview Detail Sheet presenting full asset metadata, Export action, and Delete with confirmation.
public struct MediaAssetPreviewSheet: View {
    @Environment(\.goatPalette) private var palette
    public let asset: MediaAsset
    public let isDeleting: Bool
    public let onExport: () -> Void
    public let onRequestDelete: () -> Void
    public let onClose: () -> Void

    public init(
        asset: MediaAsset,
        isDeleting: Bool,
        onExport: @escaping () -> Void,
        onRequestDelete: @escaping () -> Void,
        onClose: @escaping () -> Void
    ) {
        self.asset = asset
        self.isDeleting = isDeleting
        self.onExport = onExport
        self.onRequestDelete = onRequestDelete
        self.onClose = onClose
    }

    public var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    VStack(spacing: 10) {
                        Image(systemName: asset.kind.sfSymbol)
                            .font(.system(size: 44, weight: .regular))
                            .foregroundStyle(palette.icon.color)
                        Text("\(asset.kind.label) · \(asset.mimeType)")
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    .frame(maxWidth: .infinity)
                    .frame(height: 210)
                    .background(palette.groupedCard.color)
                    .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )

                    if let prompt = asset.prompt, !prompt.isEmpty {
                        VStack(alignment: .leading, spacing: 6) {
                            Text("Prompt")
                                .font(GoatTokens.Typography.sectionTitle)
                                .foregroundStyle(palette.foreground.color)
                            Text(prompt)
                                .font(GoatTokens.Typography.body)
                                .foregroundStyle(palette.foreground.color)
                        }
                        .padding(GoatTokens.Layout.cardPadding)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .goatCardStyle(palette)
                    }

                    VStack(alignment: .leading, spacing: 8) {
                        metadataRow("Asset ID", asset.assetId)
                        metadataRow("Model", asset.modelId ?? "Uploaded media")
                        metadataRow("Source", asset.source.label)
                        metadataRow("Aspect ratio", asset.aspectRatio)
                        metadataRow("Resolution", asset.formattedResolution)
                        metadataRow("File size", MediaByteFormatter.format(asset.byteSize))
                        metadataRow("Export", exportStatusLabel)
                    }
                    .padding(GoatTokens.Layout.cardPadding)
                    .goatCardStyle(palette)

                    HStack(spacing: 10) {
                        GoatPrimaryButton(
                            isExporting ? "Exporting..." : "Export",
                            systemImage: "square.and.arrow.up",
                            isFullWidth: true,
                            isDisabled: isExporting || isDeleting,
                            action: onExport
                        )
                        GoatSecondaryButton(
                            isDeleting ? "Deleting..." : "Delete",
                            systemImage: "trash",
                            isDestructive: true,
                            isFullWidth: true,
                            isDisabled: isDeleting,
                            action: onRequestDelete
                        )
                    }
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle("Asset Preview")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done", action: onClose)
                        .foregroundStyle(palette.foreground.color)
                }
            }
        }
    }

    private var isExporting: Bool {
        if case .exporting = asset.exportState { return true }
        return false
    }

    private var exportStatusLabel: String {
        switch asset.exportState {
        case .idle:
            return "Not exported"
        case .exporting(let destination):
            return "Exporting to \(destination)..."
        case .exported(let destination):
            return "Exported to \(destination)"
        case .failed(let reason):
            return "Failed: \(reason)"
        }
    }

    private func metadataRow(_ label: String, _ value: String) -> some View {
        HStack {
            Text(label)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            Spacer()
            Text(value)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
                .goatTabularDigits()
                .lineLimit(1)
        }
    }
}

/// Sheet for composing and enqueueing a new media generation job.
public struct MediaGenerateSheet: View {
    @Environment(\.goatPalette) private var palette
    @Binding public var draft: MediaGenerationDraft
    public let isSubmitting: Bool
    public let errorMessage: String?
    public let onSubmit: () -> Void
    public let onCancel: () -> Void

    public init(
        draft: Binding<MediaGenerationDraft>,
        isSubmitting: Bool,
        errorMessage: String?,
        onSubmit: @escaping () -> Void,
        onCancel: @escaping () -> Void
    ) {
        self._draft = draft
        self.isSubmitting = isSubmitting
        self.errorMessage = errorMessage
        self.onSubmit = onSubmit
        self.onCancel = onCancel
    }

    public var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Kind")
                            .font(GoatTokens.Typography.sectionTitle)
                            .foregroundStyle(palette.foreground.color)
                        HStack(spacing: 8) {
                            ForEach(MediaAssetKind.allCases, id: \.self) { kind in
                                GoatFilterChip(kind.label, isSelected: draft.kind == kind) {
                                    draft.kind = kind
                                }
                            }
                        }
                    }

                    VStack(alignment: .leading, spacing: 8) {
                        Text("Aspect ratio")
                            .font(GoatTokens.Typography.sectionTitle)
                            .foregroundStyle(palette.foreground.color)
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 8) {
                                ForEach(MediaGenerationDraft.supportedAspectRatios, id: \.self) { ratio in
                                    GoatFilterChip(ratio, isSelected: draft.aspectRatio == ratio) {
                                        draft.aspectRatio = ratio
                                    }
                                }
                            }
                        }
                    }

                    VStack(alignment: .leading, spacing: 6) {
                        HStack {
                            Text("Prompt")
                                .font(GoatTokens.Typography.sectionTitle)
                                .foregroundStyle(palette.foreground.color)
                            Spacer()
                            Text("\(draft.promptCharacterCount)/\(MAX_MEDIA_PROMPT_CHARS)")
                                .font(GoatTokens.Typography.badge)
                                .foregroundStyle(
                                    draft.promptCharacterCount > MAX_MEDIA_PROMPT_CHARS
                                        ? palette.danger.color
                                        : palette.foregroundMuted.color
                                )
                                .goatTabularDigits()
                        }

                        TextField("Describe the image, video, or audio to generate...", text: $draft.prompt, axis: .vertical)
                            .lineLimit(4...8)
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(palette.foreground.color)
                            .padding(12)
                            .background(palette.groupedCard.color)
                            .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 14, style: .continuous)
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                            )
                    }

                    if let errorMessage {
                        Text(errorMessage)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.danger.color)
                    }

                    GoatPrimaryButton(
                        isSubmitting ? "Queueing..." : "Generate",
                        systemImage: "photo.stack",
                        isFullWidth: true,
                        isDisabled: isSubmitting,
                        action: onSubmit
                    )
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle("Generate Media")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel", action: onCancel)
                        .foregroundStyle(palette.foreground.color)
                }
            }
        }
    }
}
