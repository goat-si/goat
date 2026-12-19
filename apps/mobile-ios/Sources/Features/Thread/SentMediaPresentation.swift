import Foundation

enum SentMediaPresentation: Equatable {
    case gallery, pdf, audio, video, file, unknown

    static func kind(_ attachment: ThreadMessageAttachment) -> Self {
        switch attachment.kind {
        case .image: .gallery
        case .file: .file
        case .unknown: .unknown
        }
    }

    static func visible(_ items: [ThreadMessageAttachment], inline: Set<String>) -> [ThreadMessageAttachment] {
        items
    }
}
