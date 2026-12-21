package si.goat.mobile.core.ffi

import java.lang.reflect.Constructor
import java.lang.reflect.Field
import java.lang.reflect.InvocationTargetException
import java.lang.reflect.Method
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong

/**
 * Minimal cached JVM-reflection bridge for dynamically linked `expo.modules.goatpenrs.core.*`
 * UniFFI classes (which are injected at linked-APK time via `-PgoatPenRsBindingsDir` /
 * `:goat-pen-core` and absent from standalone `:app` JVM unit-test classpaths).
 *
 * Handles Kotlin `@JvmInline` unsigned types (`ULong`/`UInt`/`UShort`), mangled names
 * (`foo-<hash>`), and synthetic `$default` constructors with zero repeated class metadata scans
 * after warm-up.
 */
internal object UniFFIReflectionSupport {
    private val MISSING: Any = Any()

    private data class MethodKey(val clazz: Class<*>, val name: String, val argCount: Int)
    private data class PropertyKey(val clazz: Class<*>, val propertyName: String)
    private data class CtorKey(val clazz: Class<*>, val withMarker: Boolean, val argTypes: List<Class<*>?>)
    private data class EnumKey(val className: String, val constantName: String)

    private class ResolvedMethod(val method: Method, val paramTypes: Array<Class<*>>)
    private class MethodsSnapshot(val publicMethods: Array<Method>, val declaredMethods: Array<Method>)
    private class CtorMeta(val ctor: Constructor<*>, val paramTypes: Array<Class<*>>, val hasMarker: Boolean)
    private class DefaultCtorMatch(val meta: CtorMeta, val fieldCount: Int, val maskCount: Int)

    private sealed interface PropertyAccessor {
        class Getter(val method: Method) : PropertyAccessor
        class FieldAccess(val field: Field) : PropertyAccessor
        data object Missing : PropertyAccessor
    }

    private fun loadViaClassLoader(name: String): Class<*>? {
        val loader = UniFFIReflectionSupport::class.java.classLoader
            ?: Thread.currentThread().contextClassLoader
            ?: ClassLoader.getSystemClassLoader()
        return runCatching { loader?.loadClass(name) }.getOrNull()
    }

    private val defaultMarkerClass: Class<*>? =
        loadViaClassLoader("kotlin.jvm.internal.DefaultConstructorMarker")

    private val classCache = ConcurrentHashMap<String, Class<*>>()
    private val objectInstanceCache = ConcurrentHashMap<String, Any>()
    private val classMethodsCache = ConcurrentHashMap<Class<*>, MethodsSnapshot>()
    private val methodCache = ConcurrentHashMap<MethodKey, Any>()
    private val propertyAccessorCache = ConcurrentHashMap<PropertyKey, PropertyAccessor>()
    private val propertySetterCache = ConcurrentHashMap<PropertyKey, Any>()
    private val classCtorsCache = ConcurrentHashMap<Class<*>, List<CtorMeta>>()
    private val ctorLookupCache = ConcurrentHashMap<CtorKey, Any>()
    private val defaultCtorLookupCache = ConcurrentHashMap<CtorKey, Any>()
    private val enumCache = ConcurrentHashMap<EnumKey, Any>()
    private val unboxMethodCache = ConcurrentHashMap<Class<*>, Any>()

    /** Number of cold JVM reflection metadata scans (`getMethods`/`getConstructors`/`getDeclaredField`). */
    internal val reflectionScanCount = AtomicLong(0L)

    internal fun resetCachesForTest() {
        classCache.clear()
        objectInstanceCache.clear()
        classMethodsCache.clear()
        methodCache.clear()
        propertyAccessorCache.clear()
        propertySetterCache.clear()
        classCtorsCache.clear()
        ctorLookupCache.clear()
        defaultCtorLookupCache.clear()
        enumCache.clear()
        unboxMethodCache.clear()
        reflectionScanCount.set(0L)
    }

    fun loadClassOrNull(name: String): Class<*>? =
        classCache[name] ?: loadViaClassLoader(name)?.also { classCache.putIfAbsent(name, it) }

    fun requireClass(name: String): Class<*> =
        loadClassOrNull(name) ?: throw ClassNotFoundException(name)

    fun readObjectInstance(className: String): Any =
        objectInstanceCache.computeIfAbsent(className) { name ->
            requireClass(name).getField("INSTANCE").get(null)
                ?: throw IllegalStateException("$name.INSTANCE is null")
        }

    fun findMethod(clazz: Class<*>, baseName: String, argCount: Int): Method? =
        resolveMethod(clazz, baseName, argCount)?.method

    fun invokeStatic(clazz: Class<*>, baseName: String, vararg args: Any?): Any? =
        invokeResolved(null, clazz, baseName, args)

    fun invokeInstance(target: Any, baseName: String, vararg args: Any?): Any? =
        invokeResolved(target, target.javaClass, baseName, args)

    private fun invokeResolved(target: Any?, clazz: Class<*>, baseName: String, args: Array<out Any?>): Any? {
        val resolved = resolveMethod(clazz, baseName, args.size)
            ?: throw NoSuchMethodException("${clazz.name}.$baseName(${args.size} args)")
        val coerced = Array(resolved.paramTypes.size) { i -> coerceArg(resolved.paramTypes[i], args[i]) }
        return unwrapInvocation { resolved.method.invoke(target, *coerced) }
    }

    private fun methodsSnapshotFor(clazz: Class<*>): MethodsSnapshot =
        classMethodsCache.computeIfAbsent(clazz) { c ->
            reflectionScanCount.incrementAndGet()
            MethodsSnapshot(c.methods, c.declaredMethods)
        }

    private fun scanMethod(clazz: Class<*>, prefix: String, argCount: Int): ResolvedMethod? {
        val snapshot = methodsSnapshotFor(clazz)
        val found = snapshot.publicMethods.firstOrNull { m ->
            m.parameterCount == argCount && (m.name == prefix || m.name.startsWith("$prefix-"))
        } ?: snapshot.declaredMethods.firstOrNull { m ->
            m.parameterCount == argCount && (m.name == prefix || m.name.startsWith("$prefix-"))
        }?.also { it.isAccessible = true }
        return found?.let { ResolvedMethod(it, it.parameterTypes) }
    }

    private fun resolveMethod(clazz: Class<*>, baseName: String, argCount: Int): ResolvedMethod? {
        val key = MethodKey(clazz, baseName, argCount)
        methodCache[key]?.let { return it as? ResolvedMethod }
        val resolved = scanMethod(clazz, baseName, argCount)
        methodCache.putIfAbsent(key, resolved ?: MISSING)
        return resolved
    }

    fun constructRecord(clazz: Class<*>, vararg args: Any?): Any {
        selectConstructor(clazz, args, withMarker = false)?.let { exact ->
            val coerced = Array(exact.paramTypes.size) { i -> coerceArg(exact.paramTypes[i], args[i]) }
            return unwrapInvocation { exact.ctor.newInstance(*coerced) } ?: error("Constructor ${clazz.name} returned null")
        }
        selectConstructor(clazz, args, withMarker = true)?.let { marked ->
            val coerced = Array(args.size + 1) { i -> if (i < args.size) coerceArg(marked.paramTypes[i], args[i]) else null }
            return unwrapInvocation { marked.ctor.newInstance(*coerced) } ?: error("Constructor ${clazz.name} returned null")
        }
        val defaultCtor = selectDefaultConstructor(clazz, args)
            ?: throw NoSuchMethodException("${clazz.name}.<init>(${args.size} args)")
        val paramTypes = defaultCtor.meta.paramTypes
        val extended = arrayOfNulls<Any?>(paramTypes.size)
        for (i in args.indices) extended[i] = coerceArg(paramTypes[i], args[i])
        for (i in args.size until defaultCtor.fieldCount) extended[i] = defaultPlaceholderValue(paramTypes[i])
        for (maskIdx in 0 until defaultCtor.maskCount) {
            var mask = 0
            for (fieldIdx in args.size until defaultCtor.fieldCount) {
                if (fieldIdx / 32 == maskIdx) mask = mask or (1 shl (fieldIdx % 32))
            }
            extended[defaultCtor.fieldCount + maskIdx] = mask
        }
        return unwrapInvocation { defaultCtor.meta.ctor.newInstance(*extended) }
            ?: error("Constructor ${clazz.name} returned null")
    }

    fun hasProperty(target: Any, propertyName: String): Boolean =
        resolvePropertyAccessor(target.javaClass, propertyName) !is PropertyAccessor.Missing

    fun hasWritableProperty(target: Any, propertyName: String): Boolean =
        resolvePropertySetter(target.javaClass, propertyName) != null

    /** Mutates a Kotlin `var` property via its JVM setter (`set<Prop>` or mangled `set<Prop>-<hash>`). */
    fun writeProperty(target: Any, propertyName: String, value: Any?): Boolean {
        val setter = resolvePropertySetter(target.javaClass, propertyName) ?: return false
        unwrapInvocation { setter.method.invoke(target, coerceArg(setter.paramTypes[0], value)) }
        return true
    }

    private fun resolvePropertySetter(clazz: Class<*>, propertyName: String): ResolvedMethod? {
        val key = PropertyKey(clazz, propertyName)
        propertySetterCache[key]?.let { return it as? ResolvedMethod }
        val setterPrefix = "set" + propertyName.replaceFirstChar { it.uppercaseChar() }
        val resolved = scanMethod(clazz, setterPrefix, argCount = 1)
        propertySetterCache.putIfAbsent(key, resolved ?: MISSING)
        return resolved
    }

    fun readProperty(target: Any, propertyName: String): Any? = when (val acc = resolvePropertyAccessor(target.javaClass, propertyName)) {
        is PropertyAccessor.Getter -> unboxUnsigned(unwrapInvocation { acc.method.invoke(target) })
        is PropertyAccessor.FieldAccess -> unboxUnsigned(acc.field.get(target))
        PropertyAccessor.Missing -> null
    }

    private fun resolvePropertyAccessor(clazz: Class<*>, propertyName: String): PropertyAccessor {
        val key = PropertyKey(clazz, propertyName)
        propertyAccessorCache[key]?.let { return it }
        val getterPrefix = "get" + propertyName.replaceFirstChar { it.uppercaseChar() }
        val method = methodsSnapshotFor(clazz).publicMethods.firstOrNull { m ->
            m.parameterCount == 0 && (
                m.name == getterPrefix || m.name.startsWith("$getterPrefix-") ||
                    m.name == propertyName || m.name.startsWith("$propertyName-")
                )
        }
        val resolved = if (method != null) {
            PropertyAccessor.Getter(method)
        } else {
            reflectionScanCount.incrementAndGet()
            runCatching { clazz.getDeclaredField(propertyName).apply { isAccessible = true } }
                .getOrNull()?.let(PropertyAccessor::FieldAccess) ?: PropertyAccessor.Missing
        }
        propertyAccessorCache.putIfAbsent(key, resolved)
        return resolved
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

    fun enumConstant(className: String, constantName: String): Any =
        enumCache.computeIfAbsent(EnumKey(className, constantName)) { key ->
            val constants = requireClass(key.className).enumConstants
                ?: throw IllegalStateException("${key.className} is not an enum")
            constants.firstOrNull { (it as Enum<*>).name == key.constantName }
                ?: throw IllegalArgumentException("Unknown enum constant ${key.className}.${key.constantName}")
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

    private fun constructorsFor(clazz: Class<*>): List<CtorMeta> =
        classCtorsCache.computeIfAbsent(clazz) { c ->
            reflectionScanCount.incrementAndGet()
            val marker = defaultMarkerClass
            (c.constructors.asSequence() + c.declaredConstructors.asSequence()).distinct().map { ctor ->
                ctor.isAccessible = true
                val params = ctor.parameterTypes
                CtorMeta(ctor, params, marker != null && params.lastOrNull() == marker)
            }.toList()
        }

    private fun argTypesOf(args: Array<out Any?>): List<Class<*>?> =
        ArrayList<Class<*>?>(args.size).apply { for (arg in args) add(arg?.javaClass) }

    private fun selectConstructor(clazz: Class<*>, args: Array<out Any?>, withMarker: Boolean): CtorMeta? {
        val key = CtorKey(clazz, withMarker, argTypesOf(args))
        ctorLookupCache[key]?.let { return it as? CtorMeta }
        val targetCount = if (withMarker) args.size + 1 else args.size
        val resolved = constructorsFor(clazz).firstOrNull { meta ->
            meta.paramTypes.size == targetCount &&
                meta.hasMarker == withMarker &&
                (!withMarker || defaultMarkerClass != null) &&
                args.indices.all { i -> isParamCompatible(meta.paramTypes[i], args[i]) }
        }
        ctorLookupCache.putIfAbsent(key, resolved ?: MISSING)
        return resolved
    }

    /** Resolves Kotlin's synthetic `$default` constructor, requiring a companion base constructor. */
    private fun selectDefaultConstructor(clazz: Class<*>, args: Array<out Any?>): DefaultCtorMatch? {
        val marker = defaultMarkerClass ?: return null
        val key = CtorKey(clazz, withMarker = true, argTypesOf(args))
        defaultCtorLookupCache[key]?.let { return it as? DefaultCtorMatch }
        val allCtors = constructorsFor(clazz)
        val resolved = allCtors.asSequence().filter { it.hasMarker && it.paramTypes.lastOrNull() == marker }.mapNotNull { meta ->
            val total = meta.paramTypes.size
            if (total < args.size + 2) return@mapNotNull null
            val maskCount = if (total <= 34) 1 else ((total - 2) / 33) + 1
            val fieldCount = total - maskCount - 1
            if (fieldCount < args.size || fieldCount < 1 || (fieldCount + 31) / 32 != maskCount) return@mapNotNull null
            if ((0 until maskCount).any { meta.paramTypes[fieldCount + it] != java.lang.Integer.TYPE }) return@mapNotNull null
            val hasBase = allCtors.any { base ->
                if (base.ctor == meta.ctor) return@any false
                val baseFields = if (base.hasMarker) base.paramTypes.size - 1 else base.paramTypes.size
                baseFields == fieldCount && (0 until fieldCount).all { base.paramTypes[it] == meta.paramTypes[it] }
            }
            if (!hasBase || !args.indices.all { isParamCompatible(meta.paramTypes[it], args[it]) }) return@mapNotNull null
            DefaultCtorMatch(meta, fieldCount, maskCount)
        }.minByOrNull { it.fieldCount }
        defaultCtorLookupCache.putIfAbsent(key, resolved ?: MISSING)
        return resolved
    }

    private fun defaultPlaceholderValue(paramType: Class<*>): Any? = when (paramType) {
        java.lang.Boolean.TYPE -> false
        java.lang.Byte.TYPE -> 0.toByte()
        java.lang.Short.TYPE -> 0.toShort()
        java.lang.Integer.TYPE -> 0
        java.lang.Long.TYPE -> 0L
        java.lang.Float.TYPE -> 0f
        java.lang.Double.TYPE -> 0.0
        java.lang.Character.TYPE -> '\u0000'
        else -> null
    }

    private fun isParamCompatible(paramType: Class<*>, value: Any?): Boolean {
        if (value == null) return !paramType.isPrimitive
        val coerced = coerceArg(paramType, value) ?: return !paramType.isPrimitive
        return paramType.isInstance(coerced) || when (paramType) {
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

    private fun coerceArg(paramType: Class<*>, value: Any?): Any? {
        if (value == null) return null
        return when {
            paramType == java.lang.Long.TYPE || paramType == java.lang.Long::class.java -> toLongOrNull(value) ?: value
            paramType == java.lang.Integer.TYPE || paramType == java.lang.Integer::class.java -> toLongOrNull(value)?.toInt() ?: value
            paramType == java.lang.Short.TYPE || paramType == java.lang.Short::class.java -> toLongOrNull(value)?.toShort() ?: value
            paramType == ULong::class.java || paramType.name == "kotlin.ULong" -> if (value is ULong) value else (toLongOrNull(value)?.toULong() ?: value)
            paramType == UInt::class.java || paramType.name == "kotlin.UInt" -> if (value is UInt) value else (toLongOrNull(value)?.toUInt() ?: value)
            paramType == UShort::class.java || paramType.name == "kotlin.UShort" -> if (value is UShort) value else (toLongOrNull(value)?.toUShort() ?: value)
            else -> value
        }
    }

    private fun unboxUnsigned(value: Any?): Any? = when (value) {
        null -> null
        is ULong -> value.toLong()
        is UInt -> value.toInt()
        is UShort -> value.toInt()
        is UByte -> value.toInt()
        else -> {
            val clazz = value.javaClass
            if (clazz == ULong::class.java || clazz == UInt::class.java || clazz == UShort::class.java ||
                clazz.name == "kotlin.ULong" || clazz.name == "kotlin.UInt" || clazz.name == "kotlin.UShort"
            ) {
                val unbox = unboxMethodCache.computeIfAbsent(clazz) { c ->
                    methodsSnapshotFor(c).publicMethods.firstOrNull { it.name.startsWith("unbox") } ?: MISSING
                } as? Method
                if (unbox != null) runCatching { unbox.invoke(value) }.getOrDefault(value) else value
            } else {
                value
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
