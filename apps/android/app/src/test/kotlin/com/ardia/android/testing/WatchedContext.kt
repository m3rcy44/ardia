package com.ardia.android.testing

import android.content.Context
import android.content.ContextWrapper
import android.content.SharedPreferences
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ConcurrentSkipListSet
import java.util.concurrent.CountDownLatch

class WatchedContext(base: Context, private val main: Thread) : ContextWrapper(base) {
    private val files = ConcurrentHashMap<String, SharedPreferences>()
    private val released = CountDownLatch(1)

    val waitedForOnMain = ConcurrentSkipListSet<String>()
    val readAway = ConcurrentSkipListSet<String>()

    @Volatile
    var app: Context? = null

    @Volatile
    var held: String? = null

    @Volatile
    var heldFor: Class<*>? = null

    @Volatile
    var unreadable: String? = null

    @Volatile
    var isHolding = false
        private set

    fun release() = released.countDown()

    private fun isReadFor(reader: Class<*>?) = reader == null || Thread.currentThread().stackTrace.any { it.className == reader.name }

    override fun getApplicationContext(): Context = app ?: super.getApplicationContext()

    override fun getSharedPreferences(name: String, mode: Int): SharedPreferences =
        files.getOrPut(name) { WatchedFile(name, super.getSharedPreferences(name, mode)) }

    private inner class WatchedFile(private val name: String, private val file: SharedPreferences) : SharedPreferences by file {
        @Volatile
        private var isRead = false

        private fun <T> reading(read: () -> T): T {
            if (Thread.currentThread() === main) {
                if (!isRead) waitedForOnMain += name
            } else {
                check(name != unreadable) { "$name can't be read" }
                if (name == held && isReadFor(heldFor)) {
                    isHolding = true
                    released.await()
                }
            }
            return read().also {
                isRead = true
                if (Thread.currentThread() !== main) readAway += name
            }
        }

        override fun getAll(): MutableMap<String, *> = reading { file.all }

        override fun getString(key: String?, defValue: String?): String? = reading { file.getString(key, defValue) }

        override fun getStringSet(key: String?, defValues: MutableSet<String>?): MutableSet<String>? = reading { file.getStringSet(key, defValues) }

        override fun getInt(key: String?, defValue: Int): Int = reading { file.getInt(key, defValue) }

        override fun getLong(key: String?, defValue: Long): Long = reading { file.getLong(key, defValue) }

        override fun getFloat(key: String?, defValue: Float): Float = reading { file.getFloat(key, defValue) }

        override fun getBoolean(key: String?, defValue: Boolean): Boolean = reading { file.getBoolean(key, defValue) }

        override fun contains(key: String?): Boolean = reading { file.contains(key) }

        override fun edit(): SharedPreferences.Editor = reading { file.edit() }
    }
}
