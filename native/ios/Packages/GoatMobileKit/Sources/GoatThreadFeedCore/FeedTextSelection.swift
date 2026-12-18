#if canImport(UIKit)
import UIKit

extension FeedManualCell: UIContextMenuInteractionDelegate {
  func contextMenuInteraction(_ interaction: UIContextMenuInteraction,
                              configurationForMenuAtLocation location: CGPoint) -> UIContextMenuConfiguration? {
    guard let row, let text = row.text?.value, !text.isEmpty,
          row.kind != .reasoning || host?.isCollapsed(row) == false,
          !(hitTest(location, with: nil) is UIControl) else { return nil }
    let copy = row.fields["actions"]?.array?.first { $0["id"]?.string == "copy" }
    return UIContextMenuConfiguration(identifier: nil, previewProvider: nil) { [weak self] _ in
      let copyAction = UIAction(title: copy?["label"]?.string ?? NSLocalizedString("Copy", comment: "Copy feed text"),
                                image: UIImage(systemName: "doc.on.doc")) { [weak self] _ in
        guard let self, self.row?.id == row.id else { return }
        // A terminal message's footer copies the whole turn, with citations.
        if copy != nil { self.emit("onRowAction", ["actionId": "copy"]) }
        else { UIPasteboard.general.string = text }
      }
      let select = UIAction(title: NSLocalizedString("Select Text", comment: "Select part of a message"),
                            image: UIImage(systemName: "text.cursor")) { [weak self] _ in
        guard let self, self.row?.id == row.id else { return }
        var responder: UIResponder? = self
        while let next = responder, !(next is UIViewController) { responder = next.next }
        guard let presenter = responder as? UIViewController else { return }
        let screen = FeedSelectionController()
        screen.message = text
        presenter.present(UINavigationController(rootViewController: screen), animated: true)
      }
      return UIMenu(children: [copyAction, select])
    }
  }
}

/// Keep the selected range independent of the live cell and its streamed updates.
final class FeedSelectionController: UIViewController {
  var message = ""
  private let body = UITextView()

  override func viewDidLoad() {
    super.viewDidLoad()
    body.isEditable = false
    body.isSelectable = true
    body.adjustsFontForContentSizeCategory = true
    body.font = .preferredFont(forTextStyle: .body)
    body.text = message
    body.frame = view.bounds
    body.autoresizingMask = [.flexibleWidth, .flexibleHeight]
    view.addSubview(body)
    navigationItem.rightBarButtonItem = UIBarButtonItem(systemItem: .done, primaryAction: UIAction { [weak self] _ in
      self?.dismiss(animated: true)
    })
  }

  override func viewDidAppear(_ animated: Bool) {
    super.viewDidAppear(animated)
    body.becomeFirstResponder()
    body.selectAll(nil)
  }
}
#endif
