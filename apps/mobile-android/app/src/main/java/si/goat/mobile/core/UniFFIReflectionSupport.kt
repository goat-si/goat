package si.goat.mobile.core

import java.lang.reflect.Constructor
import java.lang.reflect.Field
import java.lang.reflect.InvocationTargetException
import java.lang.reflect.Method
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong

/**
 * Kotlin-JVM reflection helpers specifically handling UniFFI-generated `@JvmInline value class`
 * unsigned types (`ULong`, `UInt`, `UShort`), mangled method/getter names (`foo-<hash>`),
 * boxed nullable unsigned parameters, and synthetic `DefaultConstructorMarker` constructors.
 *
 * All class, method, constructor, property-accessor, enum, and unsigned-unbox handles are cached
 * in lock-free [ConcurrentHashMap] tables so hot FFI paths never repeat `Class.getMethods()` /
 * `Class.getConstructors()` / `Class.forName()` allocations.
 */
internal object UniFFIReflectionSupport {
    private val MISSING: Any = Any()

    private data class MethodKey(
        val clazz: Class<*>,
        val baseName: String,
        val argCount: Int,
    )

    private class ResolvedMethod(
        val method: Method,
        val paramTypes: Array<Class<*>>,
    )

    private class ClassMethodsSnapshot(
        val publicMethods: Array<Method>,
        val declaredMethods: Array<Method>,
    )

    private data class PropertyKey(
        val clazz: Class<*>,
        val propertyName: String,
    )

    private sealed interface PropertyAccessor {
        class Getter(val method: Method) : PropertyAccessor
        class FieldAccess(val field: Field) : PropertyAccessor
        data object Missing : PropertyAccessor
    }

    private class CtorMeta(
        val ctor: Constructor<*>,
        val paramTypes: Array<Class<*>>,
        val hasMarker: Boolean,
    )

    private class DefaultCtorMatch(
        val meta: CtorMeta,
        val fieldCount: Int,
        val maskCount: Int,
    )

    private data class CtorLookupKey(
        val clazz: Class<*>,
        val withMarker: Boolean,
        val argTypes: List<Class<*>?>,
    )

    private data class EnumKey(
        val className: String,
        val constantName: String,
    )

    private val defaultConstructorMarkerClass: Class<*>? = runCatching {
        Class.forName("kotlin.jvm.internal.DefaultConstructorMarker")
    }.getOrNull()

    private val classCache = ConcurrentHashMap<String, Any>()
    private val classMethodsCache = ConcurrentHashMap<Class<*>, ClassMethodsSnapshot>()
    private val methodCache = ConcurrentHashMap<MethodKey, Any>()
    private val propertyAccessorCache = ConcurrentHashMap<PropertyKey, PropertyAccessor>()
    private val propertySetterCache = ConcurrentHashMap<PropertyKey, Any>()
    private val classCtorsCache = ConcurrentHashMap<Class<*>, List<CtorMeta>>()
    private val ctorLookupCache = ConcurrentHashMap<CtorLookupKey, Any>()
    private val defaultCtorLookupCache = ConcurrentHashMap<CtorLookupKey, Any>()
    private val enumCache = ConcurrentHashMap<EnumKey, Any>()
    private val unboxMethodCache = ConcurrentHashMap<Class<*>, Any>()

    /** Number of cold JVM reflection metadata scans (`getMethods`/`getConstructors`/`getDeclaredField`). */
    internal val reflectionScanCount = AtomicLong(0L)

    internal fun resetCachesForTest() {
        classCache.clear()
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

    fun loadClassOrNull(name: String): Class<*>? {
        val cached = classCache[name]
        if (cached != null) return cached as? Class<*>
        val loaded = runCatching { Class.forName(name) }.getOrNull()
        if (loaded != null) {
            classCache.putIfAbsent(name, loaded)
        }
        return loaded
    }

    fun requireClass(name: String): Class<*> =
        loadClassOrNull(name) ?: throw ClassNotFoundException(name)

    fun findMethod(clazz: Class<*>, baseName: String, argCount: Int): Method? =
        resolveMethod(clazz, baseName, argCount)?.method

    private fun methodsSnapshotFor(clazz: Class<*>): ClassMethodsSnapshot =
        classMethodsCache.computeIfAbsent(clazz) { c ->
            reflectionScanCount.incrementAndGet()
            ClassMethodsSnapshot(c.methods, c.declaredMethods)
        }

    private fun resolveMethod(clazz: Class<*>, baseName: String, argCount: Int): ResolvedMethod? {
        val key = MethodKey(clazz, baseName, argCount)
        val cached = methodCache[key]
        if (cached != null) return cached as? ResolvedMethod
        val snapshot = methodsSnapshotFor(clazz)
        val found = snapshot.publicMethods.firstOrNull { method ->
            method.parameterCount == argCount &&
                (method.name == baseName || method.name.startsWith("$baseName-"))
        } ?: snapshot.declaredMethods.firstOrNull { method ->
            method.parameterCount == argCount &&
                (method.name == baseName || method.name.startsWith("$baseName-"))
        }?.also { it.isAccessible = true }
        val resolved = found?.let { ResolvedMethod(it, it.parameterTypes) }
        methodCache.putIfAbsent(key, resolved ?: MISSING)
        return resolved
    }

    fun invokeStatic(clazz: Class<*>, baseName: String, vararg args: Any?): Any? {
        val resolved = resolveMethod(clazz, baseName, args.size)
            ?: throw NoSuchMethodException("${clazz.name}.$baseName(${args.size} args)")
        val coerced = coerceArgs(resolved.paramTypes, args)
        return unwrapInvocation { resolved.method.invoke(null, *coerced) }
    }

    fun invokeInstance(target: Any, baseName: String, vararg args: Any?): Any? {
        val resolved = resolveMethod(target.javaClass, baseName, args.size)
            ?: throw NoSuchMethodException("${target.javaClass.name}.$baseName(${args.size} args)")
        val coerced = coerceArgs(resolved.paramTypes, args)
        return unwrapInvocation { resolved.method.invoke(target, *coerced) }
    }

    fun constructRecord(clazz: Class<*>, vararg args: Any?): Any {
        val exactCtor = selectConstructor(clazz, args, withMarker = false)
        if (exactCtor != null) {
            val coerced = coerceArgs(exactCtor.paramTypes, args)
            return unwrapInvocation { exactCtor.ctor.newInstance(*coerced) }
                ?: error("Constructor ${clazz.name} returned null")
        }
        val markedCtor = selectConstructor(clazz, args, withMarker = true)
        if (markedCtor != null) {
            val extended = arrayOfNulls<Any?>(args.size + 1)
            System.arraycopy(args, 0, extended, 0, args.size)
            extended[args.size] = null
            val coerced = coerceArgs(markedCtor.paramTypes, extended)
            return unwrapInvocation { markedCtor.ctor.newInstance(*coerced) }
                ?: error("Constructor ${clazz.name} returned null")
        }
        val defaultCtor = selectDefaultConstructor(clazz, args)
            ?: throw NoSuchMethodException("${clazz.name}.<init>(${args.size} args)")
        val paramTypes = defaultCtor.meta.paramTypes
        val extended = arrayOfNulls<Any?>(paramTypes.size)
        for (i in args.indices) {
            extended[i] = coerceArg(paramTypes[i], args[i])
        }
        for (i in args.size until defaultCtor.fieldCount) {
            extended[i] = defaultPlaceholderValue(paramTypes[i])
        }
        for (maskIndex in 0 until defaultCtor.maskCount) {
            var mask = 0
            for (fieldIdx in args.size until defaultCtor.fieldCount) {
                if (fieldIdx / 32 == maskIndex) {
                    mask = mask or (1 shl (fieldIdx % 32))
                }
            }
            extended[defaultCtor.fieldCount + maskIndex] = mask
        }
        extended[paramTypes.lastIndex] = null
        return unwrapInvocation { defaultCtor.meta.ctor.newInstance(*extended) }
            ?: error("Constructor ${clazz.name} returned null")
    }

    fun hasProperty(target: Any, propertyName: String): Boolean =
        resolvePropertyAccessor(target.javaClass, propertyName) !is PropertyAccessor.Missing

    fun hasWritableProperty(target: Any, propertyName: String): Boolean =
        resolvePropertySetter(target.javaClass, propertyName) != null

    /**
     * Mutates a Kotlin `var` property via its JVM setter (`set<Prop>` or `@JvmInline` mangled
     * `set<Prop>-<hash>`). Returns `false` if no setter exists (e.g. an immutable `val` record).
     */
    fun writeProperty(target: Any, propertyName: String, value: Any?): Boolean {
        val setter = resolvePropertySetter(target.javaClass, propertyName) ?: return false
        val coerced = coerceArg(setter.paramTypes[0], value)
        unwrapInvocation { setter.method.invoke(target, coerced) }
        return true
    }

    private fun resolvePropertySetter(clazz: Class<*>, propertyName: String): ResolvedMethod? {
        val key = PropertyKey(clazz, propertyName)
        propertySetterCache[key]?.let { return it as? ResolvedMethod }
        val setterPrefix = "set" + propertyName.replaceFirstChar { it.uppercaseChar() }
        val snapshot = methodsSnapshotFor(clazz)
        val found = snapshot.publicMethods.firstOrNull { m ->
            m.parameterCount == 1 && (m.name == setterPrefix || m.name.startsWith("$setterPrefix-"))
        } ?: snapshot.declaredMethods.firstOrNull { m ->
            m.parameterCount == 1 && (m.name == setterPrefix || m.name.startsWith("$setterPrefix-"))
        }?.also { it.isAccessible = true }
        val resolved = found?.let { ResolvedMethod(it, it.parameterTypes) }
        propertySetterCache.putIfAbsent(key, resolved ?: MISSING)
        return resolved
    }

    fun readProperty(target: Any, propertyName: String): Any? {
        val clazz = target.javaClass
        val accessor = resolvePropertyAccessor(clazz, propertyName)
        return when (accessor) {
            is PropertyAccessor.Getter -> unboxUnsigned(unwrapInvocation { accessor.method.invoke(target) })
            is PropertyAccessor.FieldAccess -> unboxUnsigned(accessor.field.get(target))
            PropertyAccessor.Missing -> null
        }
    }

    private fun resolvePropertyAccessor(clazz: Class<*>, propertyName: String): PropertyAccessor {
        val key = PropertyKey(clazz, propertyName)
        propertyAccessorCache[key]?.let { return it }
        val getterPrefix = "get" + propertyName.replaceFirstChar { it.uppercaseChar() }
        val snapshot = methodsSnapshotFor(clazz)
        val method = snapshot.publicMethods.firstOrNull { m ->
            m.parameterCount == 0 && (
                m.name == getterPrefix ||
                    m.name.startsWith("$getterPrefix-") ||
                    m.name == propertyName ||
                    m.name.startsWith("$propertyName-")
                )
        }
        val resolved: PropertyAccessor = if (method != null) {
            PropertyAccessor.Getter(method)
        } else {
            reflectionScanCount.incrementAndGet()
            val field = runCatching {
                clazz.getDeclaredField(propertyName).apply { isAccessible = true }
            }.getOrNull()
            if (field != null) PropertyAccessor.FieldAccess(field) else PropertyAccessor.Missing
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

    fun enumConstant(className: String, constantName: String): Any {
        val key = EnumKey(className, constantName)
        enumCache[key]?.let { return it }
        val clazz = requireClass(className)
        val constants = clazz.enumConstants
            ?: throw IllegalStateException("$className is not an enum")
        val resolved = constants.firstOrNull { (it as Enum<*>).name == constantName }
            ?: throw IllegalArgumentException("Unknown enum constant $className.$constantName")
        enumCache.putIfAbsent(key, resolved)
        return resolved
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
            val marker = defaultConstructorMarkerClass
            (c.constructors.asSequence() + c.declaredConstructors.asSequence())
                .distinct()
                .map { ctor ->
                    ctor.isAccessible = true
                    val params = ctor.parameterTypes
                    CtorMeta(
                        ctor = ctor,
                        paramTypes = params,
                        hasMarker = marker != null && params.lastOrNull() == marker,
                    )
                }
                .toList()
        }

    private fun selectConstructor(
        clazz: Class<*>,
        args: Array<out Any?>,
        withMarker: Boolean,
    ): CtorMeta? {
        val argTypes = ArrayList<Class<*>?>(args.size)
        for (arg in args) argTypes.add(arg?.javaClass)
        val lookupKey = CtorLookupKey(clazz, withMarker, argTypes)
        val cached = ctorLookupCache[lookupKey]
        if (cached != null) return cached as? CtorMeta

        val targetCount = if (withMarker) args.size + 1 else args.size
        val marker = defaultConstructorMarkerClass
        val resolved = constructorsFor(clazz).firstOrNull { meta ->
            if (meta.paramTypes.size != targetCount) return@firstOrNull false
            if (!withMarker) {
                if (meta.hasMarker) return@firstOrNull false
            } else {
                if (marker == null || !meta.hasMarker) return@firstOrNull false
            }
            args.indices.all { i -> isParamCompatible(meta.paramTypes[i], args[i]) }
        }
        ctorLookupCache.putIfAbsent(lookupKey, resolved ?: MISSING)
        return resolved
    }

    /**
     * Resolves Kotlin's synthetic default-argument constructor:
     * `<init>(p0..p_{N-1}, mask0: Int, ..., DefaultConstructorMarker)` where `N >= args.size`
     * and `maskCount == (N + 31) / 32`. Used when Rust UniFFI adds trailing defaulted fields
     * (e.g. `directHintsPath: String? = null`) so older positional call sites never fail with
     * `NoSuchMethodException`.
     */
    private fun selectDefaultConstructor(
        clazz: Class<*>,
        args: Array<out Any?>,
    ): DefaultCtorMatch? {
        val marker = defaultConstructorMarkerClass ?: return null
        val argTypes = ArrayList<Class<*>?>(args.size)
        for (arg in args) argTypes.add(arg?.javaClass)
        val lookupKey = CtorLookupKey(clazz, withMarker = true, argTypes = argTypes)
        val cached = defaultCtorLookupCache[lookupKey]
        if (cached != null) return cached as? DefaultCtorMatch

        val allCtors = constructorsFor(clazz)
        val resolved = allCtors
            .asSequence()
            .filter { meta -> meta.hasMarker && meta.paramTypes.lastOrNull() == marker }
            .mapNotNull { meta ->
                val total = meta.paramTypes.size
                if (total < args.size + 2) return@mapNotNull null
                val maskCount = if (total <= 34) 1 else ((total - 2) / 33) + 1
                val fieldCount = total - maskCount - 1
                if (fieldCount < args.size || fieldCount < 1) return@mapNotNull null
                if ((fieldCount + 31) / 32 != maskCount) return@mapNotNull null
                for (m in 0 until maskCount) {
                    if (meta.paramTypes[fieldCount + m] != java.lang.Integer.TYPE) {
                        return@mapNotNull null
                    }
                }
                // A true Kotlin synthetic `$default` constructor ALWAYS accompanies a base
                // (non-default) constructor whose non-marker parameter types exactly match
                // `meta.paramTypes[0 until fieldCount]`. Requiring this companion base constructor
                // prevents misclassifying a value-class primary constructor with a trailing
                // `Int`/`UInt` field (`(..., int, DefaultConstructorMarker)`) as a `$default` ctor.
                val hasMatchingBaseCtor = allCtors.any { base ->
                    if (base.ctor == meta.ctor) return@any false
                    val baseFieldCount = if (base.hasMarker) base.paramTypes.size - 1 else base.paramTypes.size
                    if (baseFieldCount != fieldCount) return@any false
                    (0 until fieldCount).all { idx -> base.paramTypes[idx] == meta.paramTypes[idx] }
                }
                if (!hasMatchingBaseCtor) return@mapNotNull null
                val prefixMatches = args.indices.all { i -> isParamCompatible(meta.paramTypes[i], args[i]) }
                if (!prefixMatches) return@mapNotNull null
                DefaultCtorMatch(meta = meta, fieldCount = fieldCount, maskCount = maskCount)
            }
            .minByOrNull { it.fieldCount }

        defaultCtorLookupCache.putIfAbsent(lookupKey, resolved ?: MISSING)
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
                val clazz = value.javaClass
                val name = clazz.name
                if (name == "kotlin.ULong" || name == "kotlin.UInt" || name == "kotlin.UShort") {
                    val cached = unboxMethodCache.computeIfAbsent(clazz) { c ->
                        methodsSnapshotFor(c).publicMethods.firstOrNull { it.name.startsWith("unbox") } ?: MISSING
                    }
                    val unbox = cached as? Method
                    if (unbox != null) {
                        runCatching { unbox.invoke(value) }.getOrDefault(value)
                    } else {
                        value
                    }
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
