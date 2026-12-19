package si.goat.mobile.core

import java.lang.reflect.Constructor
import java.lang.reflect.InvocationTargetException
import java.lang.reflect.Method

/**
 * Kotlin-JVM reflection helpers specifically handling UniFFI-generated `@JvmInline value class`
 * unsigned types (`ULong`, `UInt`, `UShort`), mangled method/getter names (`foo-<hash>`),
 * boxed nullable unsigned parameters, and synthetic `DefaultConstructorMarker` constructors.
 */
internal object UniFFIReflectionSupport {
    private val defaultConstructorMarkerClass: Class<*>? = runCatching {
        Class.forName("kotlin.jvm.internal.DefaultConstructorMarker")
    }.getOrNull()

    fun loadClassOrNull(name: String): Class<*>? = runCatching {
        Class.forName(name)
    }.getOrNull()

    fun findMethod(clazz: Class<*>, baseName: String, argCount: Int): Method? =
        clazz.methods.firstOrNull { method ->
            method.parameterCount == argCount &&
                (method.name == baseName || method.name.startsWith("$baseName-"))
        } ?: clazz.declaredMethods.firstOrNull { method ->
            method.parameterCount == argCount &&
                (method.name == baseName || method.name.startsWith("$baseName-"))
        }?.also { it.isAccessible = true }

    fun invokeStatic(clazz: Class<*>, baseName: String, vararg args: Any?): Any? {
        val method = findMethod(clazz, baseName, args.size)
            ?: throw NoSuchMethodException("${clazz.name}.$baseName(${args.size} args)")
        val coerced = coerceArgs(method.parameterTypes, args)
        return unwrapInvocation { method.invoke(null, *coerced) }
    }

    fun invokeInstance(target: Any, baseName: String, vararg args: Any?): Any? {
        val method = findMethod(target.javaClass, baseName, args.size)
            ?: throw NoSuchMethodException("${target.javaClass.name}.$baseName(${args.size} args)")
        val coerced = coerceArgs(method.parameterTypes, args)
        return unwrapInvocation { method.invoke(target, *coerced) }
    }

    fun constructRecord(clazz: Class<*>, vararg args: Any?): Any {
        val exactCtor = selectConstructor(clazz, args, withMarker = false)
        if (exactCtor != null) {
            exactCtor.isAccessible = true
            val coerced = coerceArgs(exactCtor.parameterTypes, args)
            return unwrapInvocation { exactCtor.newInstance(*coerced) }
                ?: error("Constructor ${clazz.name} returned null")
        }
        val markedCtor = selectConstructor(clazz, args, withMarker = true)
            ?: throw NoSuchMethodException("${clazz.name}.<init>(${args.size} args)")
        markedCtor.isAccessible = true
        val extended = arrayOfNulls<Any?>(args.size + 1)
        System.arraycopy(args, 0, extended, 0, args.size)
        extended[args.size] = null
        val coerced = coerceArgs(markedCtor.parameterTypes, extended)
        return unwrapInvocation { markedCtor.newInstance(*coerced) }
            ?: error("Constructor ${clazz.name} returned null")
    }

    fun readProperty(target: Any, propertyName: String): Any? {
        val getterPrefix = "get" + propertyName.replaceFirstChar { it.uppercaseChar() }
        val method = target.javaClass.methods.firstOrNull { m ->
            m.parameterCount == 0 && (
                m.name == getterPrefix ||
                    m.name.startsWith("$getterPrefix-") ||
                    m.name == propertyName ||
                    m.name.startsWith("$propertyName-")
                )
        }
        if (method != null) {
            return unboxUnsigned(unwrapInvocation { method.invoke(target) })
        }
        val field = runCatching {
            target.javaClass.getDeclaredField(propertyName).apply { isAccessible = true }
        }.getOrNull() ?: return null
        return unboxUnsigned(field.get(target))
    }

    fun readString(target: Any, propertyName: String, default: String = ""): String =
        readProperty(target, propertyName)?.toString() ?: default

    fun readNullableString(target: Any, propertyName: String): String? =
        readProperty(target, propertyName)?.toString()

    fun readLong(target: Any, propertyName: String, default: Long = 0L): Long =
        toLongOrNull(readProperty(target, propertyName)) ?: default

    fun readNullableLong(target: Any, propertyName: String): Long? =
        toLongOrNull(readProperty(target, propertyName))

    fun readInt(target: Any, propertyName: String, default: Int = 0): Int =
        toLongOrNull(readProperty(target, propertyName))?.toInt() ?: default

    fun readNullableInt(target: Any, propertyName: String): Int? =
        toLongOrNull(readProperty(target, propertyName))?.toInt()

    fun readBoolean(target: Any, propertyName: String, default: Boolean = false): Boolean =
        readProperty(target, propertyName) as? Boolean ?: default

    fun enumConstant(className: String, constantName: String): Any {
        val clazz = Class.forName(className)
        val constants = clazz.enumConstants
            ?: throw IllegalStateException("$className is not an enum")
        return constants.firstOrNull { (it as Enum<*>).name == constantName }
            ?: throw IllegalArgumentException("Unknown enum constant $className.$constantName")
    }

    fun toLongOrNull(raw: Any?): Long? = when (raw) {
        null -> null
        is Number -> raw.toLong()
        is ULong -> raw.toLong()
        is UInt -> raw.toLong()
        is UShort -> raw.toLong()
        is UByte -> raw.toLong()
        else -> unboxUnsigned(raw).let { if (it === raw) null else toLongOrNull(it) }
    }

    private fun selectConstructor(
        clazz: Class<*>,
        args: Array<out Any?>,
        withMarker: Boolean,
    ): Constructor<*>? {
        val targetCount = if (withMarker) args.size + 1 else args.size
        val marker = defaultConstructorMarkerClass
        return (clazz.constructors.asSequence() + clazz.declaredConstructors.asSequence())
            .distinct()
            .firstOrNull { ctor ->
                if (ctor.parameterCount != targetCount) return@firstOrNull false
                val params = ctor.parameterTypes
                if (!withMarker) {
                    if (marker != null && params.lastOrNull() == marker) return@firstOrNull false
                } else {
                    if (marker == null || params.lastOrNull() != marker) return@firstOrNull false
                }
                args.indices.all { i -> isParamCompatible(params[i], args[i]) }
            }
    }

    private fun isParamCompatible(paramType: Class<*>, value: Any?): Boolean {
        if (value == null) return !paramType.isPrimitive
        val coerced = coerceArg(paramType, value) ?: return !paramType.isPrimitive
        if (paramType.isInstance(coerced)) return true
        return when (paramType) {
            java.lang.Boolean.TYPE -> coerced is Boolean
            java.lang.Byte.TYPE -> coerced is Byte
            java.lang.Short.TYPE -> coerced is Short
            java.lang.Integer.TYPE -> coerced is Int
            java.lang.Long.TYPE -> coerced is Long
            java.lang.Float.TYPE -> coerced is Float
            java.lang.Double.TYPE -> coerced is Double
            java.lang.Character.TYPE -> coerced is Char
            else -> false
        }
    }

    private fun coerceArgs(paramTypes: Array<Class<*>>, args: Array<out Any?>): Array<Any?> =
        Array(paramTypes.size) { index ->
            coerceArg(paramTypes[index], args[index])
        }

    private fun coerceArg(paramType: Class<*>, value: Any?): Any? {
        if (value == null) return null
        val typeName = paramType.name
        return when {
            paramType == java.lang.Long.TYPE || paramType == java.lang.Long::class.java ->
                toLongOrNull(value) ?: value

            paramType == java.lang.Integer.TYPE || paramType == java.lang.Integer::class.java ->
                toLongOrNull(value)?.toInt() ?: value

            paramType == java.lang.Short.TYPE || paramType == java.lang.Short::class.java ->
                toLongOrNull(value)?.toShort() ?: value

            typeName == "kotlin.ULong" ->
                if (value is ULong) value else (toLongOrNull(value)?.toULong() ?: value)

            typeName == "kotlin.UInt" ->
                if (value is UInt) value else (toLongOrNull(value)?.toUInt() ?: value)

            typeName == "kotlin.UShort" ->
                if (value is UShort) value else (toLongOrNull(value)?.toUShort() ?: value)

            else -> value
        }
    }

    private fun unboxUnsigned(value: Any?): Any? {
        if (value == null) return null
        return when (value) {
            is ULong -> value.toLong()
            is UInt -> value.toInt()
            is UShort -> value.toInt()
            is UByte -> value.toInt()
            else -> {
                val name = value.javaClass.name
                if (name == "kotlin.ULong" || name == "kotlin.UInt" || name == "kotlin.UShort") {
                    runCatching {
                        val unbox = value.javaClass.methods.firstOrNull { it.name.startsWith("unbox") }
                        unbox?.invoke(value) ?: value
                    }.getOrDefault(value)
                } else {
                    value
                }
            }
        }
    }

    private inline fun <T> unwrapInvocation(block: () -> T): T =
        try {
            block()
        } catch (error: InvocationTargetException) {
            throw error.targetException ?: error
        }
}
