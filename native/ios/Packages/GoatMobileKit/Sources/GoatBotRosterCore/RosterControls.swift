#if canImport(UIKit)
import UIKit

/// A pressable area: the roster's buttons are one accessibility element each, with the label React Native
/// sent, and dim or tint while pressed as the React Native classes did (active:opacity-*, active:bg-row-hover).
class RosterControl: UIControl {
  var pressedAlpha: CGFloat = 1
  var pressedBackground: UIColor?
  var onTap: (() -> Void)?

  override init(frame: CGRect) {
    super.init(frame: frame)
    isAccessibilityElement = true
    accessibilityTraits = .button
    addAction(UIAction { [weak self] _ in self?.onTap?() }, for: .touchUpInside)
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) { fatalError("init(coder:) is unused") }

  override var isHighlighted: Bool {
    didSet { applyPressed() }
  }

  override var isEnabled: Bool {
    didSet {
      accessibilityTraits = isEnabled ? .button : [.button, .notEnabled]
    }
  }

  func applyPressed() {
    if pressedBackground != nil {
      backgroundColor = isHighlighted ? pressedBackground : .clear
    } else {
      alpha = isHighlighted ? pressedAlpha : 1
    }
  }

  override func point(inside point: CGPoint, with event: UIEvent?) -> Bool {
    bounds.contains(point)
  }

  /// Accessibility frame follows the button's frame, not its subviews.
  override var accessibilityFrame: CGRect {
    get { UIAccessibility.convertToScreenCoordinates(bounds, in: self) }
    set {}
  }
}

/// A stroked 24-unit icon (MobileBotSvgIcon): 1.75 stroke, round caps and joins.
final class RosterIconView: UIView {
  private let shape = CAShapeLayer()
  var paths: [String] = [] { didSet { setNeedsLayout() } }
  var color: UIColor = .label { didSet { shape.strokeColor = color.cgColor } }

  override init(frame: CGRect) {
    super.init(frame: frame)
    isUserInteractionEnabled = false
    isAccessibilityElement = false
    shape.fillColor = nil
    shape.lineCap = .round
    shape.lineJoin = .round
    layer.addSublayer(shape)
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) { fatalError("init(coder:) is unused") }

  override func layoutSubviews() {
    super.layoutSubviews()
    let unit = bounds.width / 24
    var transform = CGAffineTransform(scaleX: unit, y: unit)
    let combined = CGMutablePath()
    for data in paths {
      if let path = RosterPathCache.path(data), let placed = path.copy(using: &transform) {
        combined.addPath(placed)
      }
    }
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    shape.frame = bounds
    shape.path = combined
    shape.lineWidth = 1.75 * unit
    shape.strokeColor = color.cgColor
    CATransaction.commit()
  }
}

/// A pinned face: the open button (face, name, the only bot's status), and an Unpin pill for members.
final class RosterTileView: UIView {
  let button = RosterControl()
  let avatar = RosterAvatarView()
  let name = UILabel()
  let subtitle = UILabel()
  let unpin = RosterControl()
  let unpinPill = UIView()
  let unpinIcon = RosterIconView()
  let unpinText = UILabel()

  override init(frame: CGRect) {
    super.init(frame: frame)
    button.pressedAlpha = 0.8
    addSubview(button)
    button.addSubview(avatar)
    for label in [name, subtitle] {
      label.textAlignment = .center
      label.numberOfLines = 1
      label.lineBreakMode = .byTruncatingTail
      label.isAccessibilityElement = false
      button.addSubview(label)
    }
    unpin.pressedAlpha = 0.75
    unpinPill.isUserInteractionEnabled = false
    unpinPill.layer.borderWidth = 1
    unpin.addSubview(unpinPill)
    unpin.addSubview(unpinIcon)
    unpinText.isAccessibilityElement = false
    unpinText.textAlignment = .center
    unpin.addSubview(unpinText)
    addSubview(unpin)
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) { fatalError("init(coder:) is unused") }
}

/// A listed bot: the open button (face, name, status line or chip, chevron) and its Pin button.
final class RosterRowView: UIView {
  let button = RosterControl()
  let avatar = RosterAvatarView()
  let name = UILabel()
  let subtitle = UILabel()
  let chip = UIView()
  let chipDot = UIView()
  let chipText = UILabel()
  let chevron = UIImageView()
  let pin = RosterControl()
  let pinIcon = RosterIconView()

  override init(frame: CGRect) {
    super.init(frame: frame)
    addSubview(button)
    button.addSubview(avatar)
    for label in [name, subtitle, chipText] {
      label.numberOfLines = 1
      label.lineBreakMode = .byTruncatingTail
      label.isAccessibilityElement = false
    }
    button.addSubview(name)
    button.addSubview(subtitle)
    chip.layer.borderWidth = 1
    chip.isUserInteractionEnabled = false
    chip.addSubview(chipDot)
    chip.addSubview(chipText)
    button.addSubview(chip)
    chevron.contentMode = .scaleAspectFit
    chevron.image = UIImage(systemName: "chevron.right")
    button.addSubview(chevron)
    pin.pressedAlpha = 0.7
    pin.layer.cornerRadius = 22
    pin.addSubview(pinIcon)
    addSubview(pin)
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) { fatalError("init(coder:) is unused") }
}
#endif
