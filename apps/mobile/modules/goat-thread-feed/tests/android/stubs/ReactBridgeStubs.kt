package com.facebook.react.bridge

enum class ReadableType {
  Null,
  Boolean,
  Number,
  String,
  Map,
  Array,
}

interface ReadableMapKeySetIterator {
  fun hasNextKey(): Boolean
  fun nextKey(): String
}

interface ReadableArray {
  fun size(): Int
  fun isNull(index: Int): Boolean
  fun getBoolean(index: Int): Boolean
  fun getDouble(index: Int): Double
  fun getString(index: Int): String?
  fun getArray(index: Int): ReadableArray?
  fun getMap(index: Int): ReadableMap?
  fun getType(index: Int): ReadableType
}

interface ReadableMap {
  fun hasKey(name: String): Boolean
  fun isNull(name: String): Boolean
  fun getBoolean(name: String): Boolean
  fun getDouble(name: String): Double
  fun getString(name: String): String?
  fun getArray(name: String): ReadableArray?
  fun getMap(name: String): ReadableMap?
  fun getType(name: String): ReadableType
  fun keySetIterator(): ReadableMapKeySetIterator
}
