package expo.modules.goatbotroster

import org.json.JSONArray
import org.json.JSONObject

// The model React Native sends (modules/goat-bot-roster/src/contract.ts), decoded and checked once per change.

data class RosterPathModel(
  val d: String,
  val ops: List<RosterPathOp>,
  val fill: Int?,
  val stroke: Int?,
  val strokeWidth: Double,
  val round: Boolean,
  val transform: DoubleArray?,
)

data class RosterArtModel(val viewBox: DoubleArray, val scale: Double, val paths: List<RosterPathModel>)

data class RosterFrameModel(val radius: Double, val fill: Int?, val inset: Int?, val ring: Int?)

sealed interface RosterContentModel {
  data class Art(val art: RosterArtModel) : RosterContentModel
  data class Picture(val text: String, val fontSize: Double, val color: Int, val opacity: Double) : RosterContentModel
}

data class RosterPhotoModel(val uri: String, val frame: RosterFrameModel)

data class RosterAvatarModel(
  val size: Double,
  val frame: RosterFrameModel,
  val content: RosterContentModel,
  val photo: RosterPhotoModel?,
)

data class RosterPinModel(val label: String, val enabled: Boolean)

data class RosterUnpinModel(val label: String, val text: String)

data class RosterRowModel(
  val id: String,
  val section: String,
  val name: String,
  val subtitle: String,
  val showSubtitle: Boolean,
  val status: String,
  val label: String,
  val needsYouDot: Boolean,
  val avatar: RosterAvatarModel,
  val pin: RosterPinModel?,
  val unpin: RosterUnpinModel?,
)

data class RosterPalette(
  val screen: Int,
  val groupedCard: Int,
  val foreground: Int,
  val foregroundMuted: Int,
  val border: Int,
  val rowHover: Int,
  val attention: Int,
  val statusOnline: Int,
  val icon: Int,
  val iconMuted: Int,
)

data class RosterModelData(
  val epoch: String,
  val populated: Boolean,
  val source: String,
  val fontScale: Double,
  val palette: RosterPalette,
  val pinIcon: List<List<RosterPathOp>>,
  val listHeader: String?,
  val more: String?,
  val rows: List<RosterRowModel>,
) {
  val pinned get() = rows.filter { it.section == "pinned" }
  val listed get() = rows.filter { it.section == "list" }
}

/** Why a model was refused; the reason React Native logs before it draws its own list. */
class RosterModelException(val reason: String) : Exception(reason)

object RosterModelDecoder {
  fun decode(json: String): RosterModelData {
    val root = try {
      JSONObject(json)
    } catch (_: Exception) {
      throw RosterModelException("decode")
    }
    return try {
      read(root)
    } catch (error: RosterModelException) {
      throw error
    } catch (_: Exception) {
      throw RosterModelException("decode")
    }
  }

  private fun read(root: JSONObject): RosterModelData {
    val theme = root.getJSONObject("theme")
    fun themeColor(role: String) = RosterColor.parse(theme.getString(role)) ?: throw RosterModelException("color:$role")
    val palette = RosterPalette(
      screen = themeColor("screen"),
      groupedCard = themeColor("groupedCard"),
      foreground = themeColor("foreground"),
      foregroundMuted = themeColor("foregroundMuted"),
      border = themeColor("border"),
      rowHover = themeColor("rowHover"),
      attention = themeColor("attention"),
      statusOnline = themeColor("statusOnline"),
      icon = themeColor("icon"),
      iconMuted = themeColor("iconMuted"),
    )
    val pinIcon = root.getJSONArray("pinIcon").strings().map {
      RosterSvgPath.parse(it) ?: throw RosterModelException("path:pin")
    }
    val rowsJson = root.getJSONArray("rows")
    val ids = HashSet<String>()
    val rows = (0 until rowsJson.length()).map { index ->
      val row = rowsJson.getJSONObject(index)
      val id = row.getString("id")
      if (!ids.add(id)) throw RosterModelException("duplicate-row")
      val section = row.getString("section")
      if (section != "pinned" && section != "list") throw RosterModelException("section:$section")
      RosterRowModel(
        id = id,
        section = section,
        name = row.getString("name"),
        subtitle = row.getString("subtitle"),
        showSubtitle = row.getBoolean("showSubtitle"),
        status = row.getString("status"),
        label = row.getString("label"),
        needsYouDot = row.getBoolean("needsYouDot"),
        avatar = avatar(row.getJSONObject("avatar")),
        pin = row.optJSONObject("pin")?.let { RosterPinModel(it.getString("label"), it.getBoolean("enabled")) },
        unpin = row.optJSONObject("unpin")?.let { RosterUnpinModel(it.getString("label"), it.getString("text")) },
      )
    }
    return RosterModelData(
      epoch = root.getString("epoch"),
      populated = root.getBoolean("populated"),
      source = root.getString("source"),
      fontScale = root.getDouble("fontScale"),
      palette = palette,
      pinIcon = pinIcon,
      listHeader = root.optStringOrNull("listHeader"),
      more = root.optJSONObject("more")?.getString("label"),
      rows = rows,
    )
  }

  private fun color(value: JSONObject, key: String, role: String): Int? {
    val raw = value.optStringOrNull(key) ?: return null
    return RosterColor.parse(raw) ?: throw RosterModelException("color:$role")
  }

  private fun frame(value: JSONObject) = RosterFrameModel(
    radius = value.getDouble("radius"),
    fill = color(value, "fill", "frame.fill"),
    inset = color(value, "inset", "frame.inset"),
    ring = color(value, "ring", "frame.ring"),
  )

  private fun avatar(value: JSONObject): RosterAvatarModel {
    val content = value.getJSONObject("content")
    val parsed: RosterContentModel = when (content.getString("kind")) {
      "art" -> {
        val art = content.getJSONObject("art")
        val box = art.getJSONArray("viewBox")
        if (box.length() != 4 || box.getDouble(2) <= 0 || box.getDouble(3) <= 0) throw RosterModelException("path:viewBox")
        val pathsJson = art.getJSONArray("paths")
        RosterContentModel.Art(
          RosterArtModel(
            viewBox = DoubleArray(4) { box.getDouble(it) },
            scale = art.getDouble("scale"),
            paths = (0 until pathsJson.length()).map { index ->
              val path = pathsJson.getJSONObject(index)
              val d = path.getString("d")
              val transform = path.optJSONArray("transform")?.let { matrix ->
                if (matrix.length() != 6) throw RosterModelException("path:transform")
                DoubleArray(6) { matrix.getDouble(it) }
              }
              RosterPathModel(
                d = d,
                ops = RosterSvgPath.parse(d) ?: throw RosterModelException("path:art"),
                fill = color(path, "fill", "path.fill"),
                stroke = color(path, "stroke", "path.stroke"),
                strokeWidth = path.optDouble("strokeWidth", 0.0),
                round = path.optBoolean("round", false),
                transform = transform,
              )
            },
          ),
        )
      }
      "picture" -> RosterContentModel.Picture(
        text = content.getString("text"),
        fontSize = content.getDouble("fontSize"),
        color = RosterColor.parse(content.getString("color")) ?: throw RosterModelException("color:picture"),
        opacity = content.getDouble("opacity"),
      )
      else -> throw RosterModelException("decode")
    }
    return RosterAvatarModel(
      size = value.getDouble("size"),
      frame = frame(value.getJSONObject("frame")),
      content = parsed,
      photo = value.optJSONObject("photo")?.let { RosterPhotoModel(it.getString("uri"), frame(it.getJSONObject("frame"))) },
    )
  }

  private fun JSONArray.strings() = (0 until length()).map { getString(it) }

  private fun JSONObject.optStringOrNull(key: String): String? = if (isNull(key) || !has(key)) null else getString(key)
}

object RosterColor {
  /** #RRGGBB, #RRGGBBAA, rgb() and rgba() as ARGB, the forms themeColorToNativeColor produces. */
  fun parse(raw: String): Int? {
    val value = raw.trim().lowercase()
    if (value == "transparent") return 0
    if (value.startsWith("#")) {
      val hex = value.substring(1)
      if (hex.length != 6 && hex.length != 8) return null
      val number = hex.toLongOrNull(16) ?: return null
      return if (hex.length == 6) {
        (0xFF000000L or number).toInt()
      } else {
        val rgb = number shr 8
        val alpha = number and 0xFF
        ((alpha shl 24) or rgb).toInt()
      }
    }
    if (!value.startsWith("rgb") || !value.endsWith(")")) return null
    val open = value.indexOf('(')
    if (open < 0) return null
    val parts = value.substring(open + 1, value.length - 1).split(",").map { it.trim().toDoubleOrNull() }
    if ((parts.size != 3 && parts.size != 4) || parts.any { it == null }) return null
    val channels = parts.map { it!! }
    if (channels.take(3).any { it < 0 || it > 255 }) return null
    val alpha = if (channels.size == 4) channels[3] else 1.0
    if (alpha < 0 || alpha > 1) return null
    return (Math.round(alpha * 255).toInt() shl 24) or (Math.round(channels[0]).toInt() shl 16) or
      (Math.round(channels[1]).toInt() shl 8) or Math.round(channels[2]).toInt()
  }
}
