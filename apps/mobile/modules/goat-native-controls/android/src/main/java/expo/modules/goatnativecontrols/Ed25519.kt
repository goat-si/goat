package expo.modules.goatnativecontrols

import java.math.BigInteger
import java.security.MessageDigest
import java.util.Arrays

/**
 * Pure-Kotlin RFC 8032 Ed25519 signing for Android API 24+ (where JCA Ed25519 is API 33+ only).
 * Used exclusively inside GoatApprovalSigningModule after Android Keystore AES-256-GCM unwrap (copied from the Go-linked
 * GoatPen module, which L3-B deletes).
 */
internal object Ed25519 {
  private val P = BigInteger("57896044618658097711785492504343953926634992332820282019728792003956564819949")
  private val L = BigInteger("7237005577332262213973186563042994240857116359379907606001950938285454250989")
  private val D = BigInteger("37095705934669439343138083508754565189542113879843219016388785533085940283555")
  private val BX = BigInteger("15112221349535400772501151409588531511454012693041857206046113283949847762202")
  private val BY = BigInteger("46316835694926478169428394003475163141307993866256225615783033603165251855960")

  private data class Point(val x: BigInteger, val y: BigInteger, val z: BigInteger, val t: BigInteger)

  private val NEUTRAL = Point(BigInteger.ZERO, BigInteger.ONE, BigInteger.ONE, BigInteger.ZERO)
  private val BASE = Point(BX, BY, BigInteger.ONE, (BX * BY).mod(P))

  private fun sha512(vararg chunks: ByteArray): ByteArray {
    val md = MessageDigest.getInstance("SHA-512")
    for (chunk in chunks) md.update(chunk)
    return md.digest()
  }

  private fun littleEndianInt(bytes: ByteArray, offset: Int, len: Int): BigInteger {
    val be = ByteArray(len)
    for (i in 0 until len) {
      be[len - 1 - i] = bytes[offset + i]
    }
    return BigInteger(1, be)
  }

  private fun toLittleEndian32(v: BigInteger): ByteArray {
    val out = ByteArray(32)
    val be = v.mod(P).toByteArray()
    // BigInteger.toByteArray() is big-endian with possible leading 0x00 sign byte.
    var pos = 0
    for (i in be.size - 1 downTo 0) {
      if (pos >= 32) break
      out[pos++] = be[i]
    }
    return out
  }

  private fun toLittleEndian32OrderL(v: BigInteger): ByteArray {
    val out = ByteArray(32)
    val be = v.mod(L).toByteArray()
    var pos = 0
    for (i in be.size - 1 downTo 0) {
      if (pos >= 32) break
      out[pos++] = be[i]
    }
    return out
  }

  private fun clampScalar(digestPrefix: ByteArray): BigInteger {
    val clamped = digestPrefix.copyOfRange(0, 32)
    clamped[0] = (clamped[0].toInt() and 0xF8).toByte()
    clamped[31] = (clamped[31].toInt() and 0x7F).toByte()
    clamped[31] = (clamped[31].toInt() or 0x40).toByte()
    val s = littleEndianInt(clamped, 0, 32)
    Arrays.fill(clamped, 0.toByte())
    return s
  }

  private fun pointAdd(p: Point, q: Point): Point {
    val a = ((p.y - p.x) * (q.y - q.x)).mod(P)
    val b = ((p.y + p.x) * (q.y + q.x)).mod(P)
    val c = (p.t * BigInteger.valueOf(2) * D * q.t).mod(P)
    val d = (p.z * BigInteger.valueOf(2) * q.z).mod(P)
    val e = (b - a).mod(P)
    val f = (d - c).mod(P)
    val g = (d + c).mod(P)
    val h = (b + a).mod(P)
    return Point(
      x = (e * f).mod(P),
      y = (g * h).mod(P),
      z = (f * g).mod(P),
      t = (e * h).mod(P),
    )
  }

  private fun scalarMult(p: Point, scalar: BigInteger): Point {
    var result = NEUTRAL
    var addend = p
    val bitLen = scalar.bitLength()
    for (i in 0 until bitLen) {
      if (scalar.testBit(i)) {
        result = pointAdd(result, addend)
      }
      addend = pointAdd(addend, addend)
    }
    return result
  }

  private fun encodePoint(p: Point): ByteArray {
    val zInv = p.z.modInverse(P)
    val x = (p.x * zInv).mod(P)
    val y = (p.y * zInv).mod(P)
    val out = toLittleEndian32(y)
    if (x.testBit(0)) {
      out[31] = (out[31].toInt() or 0x80).toByte()
    }
    return out
  }

  fun publicKeyFromSeed(seed: ByteArray): ByteArray {
    require(seed.size == 32) { "Ed25519 seed must be 32 bytes" }
    val h = sha512(seed)
    try {
      val s = clampScalar(h)
      return encodePoint(scalarMult(BASE, s))
    } finally {
      Arrays.fill(h, 0.toByte())
    }
  }

  fun sign(seed: ByteArray, message: ByteArray): ByteArray {
    require(seed.size == 32) { "Ed25519 seed must be 32 bytes" }
    val h = sha512(seed)
    var rDigest: ByteArray? = null
    var kDigest: ByteArray? = null
    try {
      val s = clampScalar(h)
      val prefix = h.copyOfRange(32, 64)
      val pub = encodePoint(scalarMult(BASE, s))

      rDigest = sha512(prefix, message)
      val r = littleEndianInt(rDigest, 0, 64).mod(L)
      val rEnc = encodePoint(scalarMult(BASE, r))

      kDigest = sha512(rEnc, pub, message)
      val k = littleEndianInt(kDigest, 0, 64).mod(L)
      val sSig = (r + k * s).mod(L)
      val sEnc = toLittleEndian32OrderL(sSig)

      Arrays.fill(prefix, 0.toByte())
      return rEnc + sEnc
    } finally {
      Arrays.fill(h, 0.toByte())
      if (rDigest != null) Arrays.fill(rDigest, 0.toByte())
      if (kDigest != null) Arrays.fill(kDigest, 0.toByte())
    }
  }
}
