import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class AppContainerRebaserTests: XCTestCase {
    private let oldContainerUUID = "11111111-2222-3333-4444-555555555555"
    private let newContainerUUID = "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE"
    private let fileUUID = "99999999-8888-7777-6666-555555555555"

    func testRebasesGeneratedAttachmentAcrossIOSContainerUUIDRotation() {
        let oldURI = "file:///private/var/mobile/Containers/Data/Application/\(oldContainerUUID)/Documents/t3-composer-attachments/\(fileUUID)-photo%201.png"
        let currentDocs = "file:///var/mobile/Containers/Data/Application/\(newContainerUUID)/Documents/"

        let resolved = AppContainerRebaser.resolveOwnedComposerAttachmentFileURI(
            oldURI,
            currentDocumentsDirectoryURI: currentDocs
        )

        XCTAssertEqual(
            resolved,
            "file:///var/mobile/Containers/Data/Application/\(newContainerUUID)/Documents/t3-composer-attachments/\(fileUUID)-photo%201.png"
        )
    }

    func testRebasesCaseInsensitiveContainerPathAndLocalhostFileURI() {
        let oldURI = "file://localhost/var/mobile/containers/data/application/\(oldContainerUUID)/documents/t3-composer-attachments/\(fileUUID)-clip.png"
        let currentDocs = "file://localhost/var/mobile/containers/data/application/\(newContainerUUID)/documents"

        let resolved = AppContainerRebaser.resolveOwnedComposerAttachmentFileURI(
            oldURI,
            currentDocumentsDirectoryURI: currentDocs
        )

        XCTAssertEqual(
            resolved,
            "file:///var/mobile/containers/data/application/\(newContainerUUID)/documents/t3-composer-attachments/\(fileUUID)-clip.png"
        )
    }

    func testPreservesNonGeneratedFilenameWithinSameContainer() {
        let currentDocs = "file:///var/mobile/Containers/Data/Application/\(newContainerUUID)/Documents"
        let sameContainerURI = "\(currentDocs)/t3-composer-attachments/plain-note.txt"

        let resolved = AppContainerRebaser.resolveOwnedComposerAttachmentFileURI(
            sameContainerURI,
            currentDocumentsDirectoryURI: currentDocs
        )

        XCTAssertEqual(resolved, sameContainerURI)
    }

    func testRejectsNonGeneratedFilenameAcrossDifferentContainerUUIDs() {
        let oldURI = "file:///var/mobile/Containers/Data/Application/\(oldContainerUUID)/Documents/t3-composer-attachments/not-a-uuid-file.png"
        let currentDocs = "file:///var/mobile/Containers/Data/Application/\(newContainerUUID)/Documents"

        let resolved = AppContainerRebaser.resolveOwnedComposerAttachmentFileURI(
            oldURI,
            currentDocumentsDirectoryURI: currentDocs
        )

        XCTAssertNil(resolved)
    }

    func testRejectsPathTraversalBackslashNulQueryFragmentAndExternalSchemes() {
        let currentDocs = "file:///var/mobile/Containers/Data/Application/\(newContainerUUID)/Documents"
        let maliciousInputs = [
            "https://example.com/t3-composer-attachments/\(fileUUID)-x.png",
            "file://remote-host/var/mobile/Containers/Data/Application/\(oldContainerUUID)/Documents/t3-composer-attachments/\(fileUUID)-x.png",
            "file:///var/mobile/Containers/Data/Application/\(oldContainerUUID)/Documents/t3-composer-attachments/\(fileUUID)-x.png?token=1",
            "file:///var/mobile/Containers/Data/Application/\(oldContainerUUID)/Documents/t3-composer-attachments/\(fileUUID)-x.png#frag",
            "file:///var/mobile/Containers/Data/Application/\(oldContainerUUID)/Documents/t3-composer-attachments/../secret.sqlite",
            "file:///var/mobile/Containers/Data/Application/\(oldContainerUUID)/Documents/t3-composer-attachments/sub/\(fileUUID)-x.png",
            "file:///var/mobile/Containers/Data/Application/\(oldContainerUUID)/Documents/t3-composer-attachments/.",
            "file:///var/mobile/Containers/Data/Application/\(oldContainerUUID)/Documents/t3-composer-attachments/\(fileUUID)-bad%5Cslash.png",
            "file:///var/mobile/Containers/Data/Application/\(oldContainerUUID)/Documents/t3-composer-attachments/\(fileUUID)-bad%00nul.png",
            "file:///var/mobile/Containers/Data/Application/\(oldContainerUUID)/Documents/other-dir/\(fileUUID)-x.png",
        ]

        for input in maliciousInputs {
            XCTAssertNil(
                AppContainerRebaser.resolveOwnedComposerAttachmentFileURI(
                    input,
                    currentDocumentsDirectoryURI: currentDocs
                ),
                "Expected rejection for input: \(input)"
            )
        }
    }

    func testReferenceKeyIsInvariantAcrossIOSContainerUUIDChanges() {
        let oldURI = "file:///private/var/mobile/Containers/Data/Application/\(oldContainerUUID)/Documents/t3-composer-attachments/\(fileUUID)-clip.mov"
        let newURI = "file:///var/mobile/Containers/Data/Application/\(newContainerUUID)/Documents/t3-composer-attachments/\(fileUUID)-clip.mov"

        let oldKey = AppContainerRebaser.referenceKey(for: oldURI)
        let newKey = AppContainerRebaser.referenceKey(for: newURI)

        XCTAssertEqual(oldKey, newKey)
        XCTAssertTrue(oldKey.contains("/Containers/Data/Application/<app>/Documents/t3-composer-attachments/"))
    }
}
