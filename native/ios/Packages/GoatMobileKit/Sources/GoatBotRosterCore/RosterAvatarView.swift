#if canImport(UIKit)
import UIKit

/// One bot's avatar, drawn as GoatBotFaceAvatar draws it: the frame (fill, 1 pt ring, hairline inset), then
/// a photo, a vector face or a picture; and the needs-you dot on the corner when the row asks for it.
final class RosterAvatarView: UIView {
  private let frameLayer = CALayer()
  private let insetLayer = CALayer()
  private let artLayer = CALayer()
  private let imageView = UIImageView()
  private let label = UILabel()
  private let dot = CALayer()

  private(set) var model: RosterAvatarModel?
  private var showsDot = false
  /// The photo that failed to load for this model; the face is drawn instead, as on React Native.
  private(set) var failedPhoto: String?
  private var loadingPhoto: String?
  var loader = RosterImageLoader.shared
  private var palette: RosterPalette?

  override init(frame: CGRect) {
    super.init(frame: frame)
    isUserInteractionEnabled = false
    isAccessibilityElement = false
    layer.addSublayer(frameLayer)
    frameLayer.addSublayer(insetLayer)
    frameLayer.addSublayer(artLayer)
    imageView.contentMode = .scaleAspectFill
    imageView.clipsToBounds = true
    imageView.isHidden = true
    addSubview(imageView)
    label.textAlignment = .center
    label.numberOfLines = 1
    label.adjustsFontSizeToFitWidth = true
    label.minimumScaleFactor = 0.2
    label.baselineAdjustment = .alignCenters
    addSubview(label)
    layer.addSublayer(dot)
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) { fatalError("init(coder:) is unused") }

  /// The photo the avatar shows now (nil while it loads, when none is set or after it failed).
  var shownPhoto: UIImage? { imageView.isHidden ? nil : imageView.image }

  func apply(_ model: RosterAvatarModel, dot showsDot: Bool, palette: RosterPalette) {
    let photoChanged = model.photo?.uri != self.model?.photo?.uri
    self.model = model
    self.showsDot = showsDot
    self.palette = palette
    if photoChanged {
      failedPhoto = nil
      imageView.image = nil
      loadPhotoIfNeeded()
    }
    setNeedsLayout()
  }

  private func loadPhotoIfNeeded() {
    guard let model, let photo = model.photo, failedPhoto != photo.uri else { return }
    let pixels = Int(ceil((model.size - 2) * (window?.screen.scale ?? UIScreen.main.scale)))
    if let hit = loader.cached(uri: photo.uri, pixelSize: pixels) {
      imageView.image = hit
      return
    }
    loadingPhoto = photo.uri
    loader.load(uri: photo.uri, pixelSize: pixels) { [weak self] image in
      guard let self, self.model?.photo?.uri == photo.uri, self.loadingPhoto == photo.uri else { return }
      self.loadingPhoto = nil
      if let image {
        self.imageView.image = image
      } else {
        self.failedPhoto = photo.uri
      }
      self.setNeedsLayout()
    }
  }

  override func layoutSubviews() {
    super.layoutSubviews()
    guard let model, let palette else { return }
    let size = CGFloat(model.size)
    let photo = model.photo.flatMap { $0.uri == failedPhoto ? nil : $0 }
    let showPhoto = photo != nil && imageView.image != nil
    // While a photo loads, React Native already draws the photo's frame with an empty image.
    let frameModel = photo?.frame ?? model.frame
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    frameLayer.frame = CGRect(x: 0, y: 0, width: size, height: size)
    frameLayer.cornerRadius = CGFloat(frameModel.radius)
    frameLayer.backgroundColor = frameModel.fill.flatMap(RosterColor.parse)?.cgColor ?? palette.groupedCard.cgColor
    frameLayer.borderWidth = 1
    frameLayer.borderColor = (frameModel.ring.flatMap(RosterColor.parse) ?? .clear).cgColor
    if photo == nil, let inset = frameModel.inset.flatMap(RosterColor.parse) {
      insetLayer.isHidden = false
      insetLayer.frame = CGRect(x: 1, y: 1, width: size - 2, height: size - 2)
      insetLayer.cornerRadius = (size - 2) / 2
      insetLayer.backgroundColor = inset.cgColor
    } else {
      insetLayer.isHidden = true
    }
    imageView.isHidden = !showPhoto
    if photo != nil {
      imageView.frame = CGRect(x: 1, y: 1, width: size - 2, height: size - 2)
      imageView.layer.cornerRadius = max(2, CGFloat(frameModel.radius) - 1)
      artLayer.isHidden = true
      label.isHidden = true
    } else {
      switch model.content {
      case let .art(art):
        label.isHidden = true
        artLayer.isHidden = false
        drawArt(art, size: size)
      case let .picture(text, fontSize, color, opacity):
        artLayer.isHidden = true
        label.isHidden = false
        label.text = text
        // Never scales with text size (allowFontScaling false); shrinks to fit like adjustsFontSizeToFit.
        label.font = .systemFont(ofSize: CGFloat(fontSize))
        label.textColor = RosterColor.parse(color) ?? palette.foreground
        label.alpha = CGFloat(opacity)
        label.frame = CGRect(x: 0, y: 0, width: size, height: size)
      }
    }
    if showsDot {
      let dotSize: CGFloat = size >= 66 ? 12 : 10
      dot.isHidden = false
      dot.frame = CGRect(x: size - dotSize + 2, y: -2, width: dotSize, height: dotSize)
      dot.cornerRadius = dotSize / 2
      dot.backgroundColor = palette.attention.cgColor
      dot.borderWidth = 2
      dot.borderColor = palette.screen.cgColor
    } else {
      dot.isHidden = true
    }
    CATransaction.commit()
  }

  private func drawArt(_ art: RosterArtModel, size: CGFloat) {
    artLayer.sublayers?.forEach { $0.removeFromSuperlayer() }
    artLayer.frame = CGRect(x: 0, y: 0, width: size, height: size)
    let side = size * CGFloat(art.scale)
    let box = art.viewBox.map { CGFloat($0) }
    let unit = side / box[2]
    let place = CGAffineTransform(translationX: (size - side) / 2, y: (size - side) / 2)
      .scaledBy(x: unit, y: side / box[3])
      .translatedBy(x: -box[0], y: -box[1])
    for item in art.paths {
      guard let base = RosterPathCache.path(item.d) else { continue }
      var transform = place
      var strokeScale = unit
      if let m = item.transform, m.count == 6 {
        let own = CGAffineTransform(a: m[0], b: m[1], c: m[2], d: m[3], tx: m[4], ty: m[5])
        transform = own.concatenating(place)
        strokeScale *= sqrt(abs(own.a * own.d - own.b * own.c))
      }
      guard let placed = base.copy(using: &transform) else { continue }
      let shape = CAShapeLayer()
      shape.path = placed
      shape.fillColor = item.fill.flatMap(RosterColor.parse)?.cgColor
      shape.strokeColor = item.stroke.flatMap(RosterColor.parse)?.cgColor
      shape.lineWidth = CGFloat(item.strokeWidth ?? 0) * strokeScale
      if item.round == true {
        shape.lineCap = .round
        shape.lineJoin = .round
      }
      artLayer.addSublayer(shape)
    }
  }

  override func didMoveToWindow() {
    super.didMoveToWindow()
    if window != nil, imageView.image == nil { loadPhotoIfNeeded() }
  }
}
#endif
