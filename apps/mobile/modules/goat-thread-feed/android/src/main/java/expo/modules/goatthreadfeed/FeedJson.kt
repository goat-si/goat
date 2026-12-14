package expo.modules.goatthreadfeed

/** JSON as decoded from a row batch (pure Kotlin: the same code runs in the JVM test harness). */
sealed class JsonValue {
  object Null : JsonValue()
  data class Bool(val value: Boolean) : JsonValue()
  data class Num(val value: Double) : JsonValue()
  data class Str(val value: String) : JsonValue()
  data class Arr(val items: List<JsonValue>) : JsonValue()
  data class Obj(val fields: Map<String, JsonValue>) : JsonValue()

  val string: String? get() = (this as? Str)?.value
  val bool: Boolean? get() = (this as? Bool)?.value
  val number: Double? get() = (this as? Num)?.value
  val array: List<JsonValue>? get() = (this as? Arr)?.items
  val obj: Map<String, JsonValue>? get() = (this as? Obj)?.fields

  /** A non-negative integer that a JS number represents exactly (0..=MAX_SAFE_INTEGER). */
  val count: Long?
    get() {
      val value = number ?: return null
      if (!value.isFinite() || value < 0.0 || value > 9_007_199_254_740_991.0 || value != Math.floor(value)) return null
      return value.toLong()
    }

  fun toBridgeValue(): Any? = when (this) {
    is Null -> null
    is Bool -> value
    is Num -> value
    is Str -> value
    is Arr -> items.map { it.toBridgeValue() }
    is Obj -> fields.mapValues { (_, v) -> v.toBridgeValue() }
  }

  operator fun get(key: String): JsonValue? = obj?.get(key)

  companion object {
    fun parse(text: String): JsonValue? = try {
      val parser = Parser(text)
      val value = parser.value()
      parser.skipSpace()
      if (parser.done()) value else null
    } catch (_: IllegalArgumentException) {
      null
    }
  }

  private class Parser(private val text: String) {
    private var at = 0

    fun done() = at == text.length

    fun skipSpace() {
      while (at < text.length && (text[at] == ' ' || text[at] == '\n' || text[at] == '\r' || text[at] == '\t')) at++
    }

    private fun fail(): Nothing = throw IllegalArgumentException("invalid JSON at " + at)

    private fun expect(word: String) {
      if (!text.startsWith(word, at)) fail()
      at += word.length
    }

    fun value(): JsonValue {
      skipSpace()
      if (at >= text.length) fail()
      return when (text[at]) {
        '{' -> objectValue()
        '[' -> arrayValue()
        '"' -> Str(stringValue())
        't' -> { expect("true"); Bool(true) }
        'f' -> { expect("false"); Bool(false) }
        'n' -> { expect("null"); Null }
        else -> numberValue()
      }
    }

    private fun objectValue(): JsonValue {
      at++
      val fields = LinkedHashMap<String, JsonValue>()
      skipSpace()
      if (at < text.length && text[at] == '}') { at++; return Obj(fields) }
      while (true) {
        skipSpace()
        if (at >= text.length || text[at] != '"') fail()
        val key = stringValue()
        skipSpace()
        if (at >= text.length || text[at] != ':') fail()
        at++
        fields[key] = value()
        skipSpace()
        if (at >= text.length) fail()
        when (text[at]) {
          ',' -> at++
          '}' -> { at++; return Obj(fields) }
          else -> fail()
        }
      }
    }

    private fun arrayValue(): JsonValue {
      at++
      val items = ArrayList<JsonValue>()
      skipSpace()
      if (at < text.length && text[at] == ']') { at++; return Arr(items) }
      while (true) {
        items.add(value())
        skipSpace()
        if (at >= text.length) fail()
        when (text[at]) {
          ',' -> at++
          ']' -> { at++; return Arr(items) }
          else -> fail()
        }
      }
    }

    private fun stringValue(): String {
      at++
      val out = StringBuilder()
      while (true) {
        if (at >= text.length) fail()
        val c = text[at++]
        when {
          c == '"' -> return out.toString()
          c == '\\' -> {
            if (at >= text.length) fail()
            when (text[at++]) {
              '"' -> out.append('"')
              '\\' -> out.append('\\')
              '/' -> out.append('/')
              'b' -> out.append('\b')
              'f' -> out.append('\u000C')
              'n' -> out.append('\n')
              'r' -> out.append('\r')
              't' -> out.append('\t')
              'u' -> {
                if (at + 4 > text.length) fail()
                val code = text.substring(at, at + 4).toIntOrNull(16) ?: fail()
                out.append(code.toChar())
                at += 4
              }
              else -> fail()
            }
          }
          c < ' ' -> fail()
          else -> out.append(c)
        }
      }
    }

    private fun numberValue(): JsonValue {
      val start = at
      while (at < text.length && (text[at].isDigit() || text[at] in "-+.eE")) at++
      val raw = text.substring(start, at)
      if (raw.isEmpty()) fail()
      return Num(raw.toDoubleOrNull() ?: fail())
    }
  }
}
