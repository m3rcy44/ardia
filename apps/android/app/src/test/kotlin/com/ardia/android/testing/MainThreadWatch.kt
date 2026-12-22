package com.ardia.android.testing

import java.io.File
import java.util.concurrent.ConcurrentSkipListSet

@Suppress("DEPRECATION", "removal")
class MainThreadWatch private constructor(private val main: Thread, private val ownFolders: List<String>) : SecurityManager() {
    private val found = ConcurrentSkipListSet<String>()

    @Volatile
    private var isOver = false

    fun end() {
        isOver = true
    }

    override fun checkPermission(permission: java.security.Permission) = Unit

    override fun checkPermission(permission: java.security.Permission, context: Any) = Unit

    override fun checkRead(file: String) = note("reads", file)

    override fun checkWrite(file: String) = note("writes", file)

    override fun checkDelete(file: String) = note("deletes", file)

    override fun checkConnect(host: String, port: Int) {
        if (Thread.currentThread() === main && !isOver) caller()?.let { found += "$it connects to the network" }
    }

    private fun note(what: String, file: String) {
        if (Thread.currentThread() !== main || isOver) return
        val path = File(file).absolutePath
        val folder = ownFolders.firstOrNull { path.startsWith(it) } ?: return
        caller()?.let { found += "$it $what ${path.removePrefix(folder).trimStart('/').ifEmpty { "its data folder" }}" }
    }

    private fun loadItsOwnClasses() {
        note("reads", ownFolders.first() + "/any")
        check(found.isNotEmpty())
        found.clear()
    }

    private fun caller(): String? {
        val frames = Thread.currentThread().stackTrace
        if (frames.any { it.className == "android.app.SharedPreferencesImpl\$EditorImpl" && it.methodName == "apply" }) return null
        val loading = frames.indexOfFirst { it.className == "java.lang.ClassLoader" }
        val app = frames.indexOfFirst { it.className.startsWith("com.ardia.") && !it.className.startsWith("com.ardia.android.testing.") }
        if (app < 0 || loading in 0 until app) return null
        val frame = frames[app]
        return "${frame.className.substringAfterLast('.').substringBefore('$')}.${frame.methodName.substringBefore('$')}"
    }

    companion object {
        fun during(ownFolders: List<File>, work: (MainThreadWatch) -> Unit): Set<String> {
            val before = System.getSecurityManager()
            val watch = MainThreadWatch(Thread.currentThread(), ownFolders.map { it.absolutePath })
            watch.loadItsOwnClasses()
            System.setSecurityManager(watch)
            try {
                work(watch)
            } finally {
                System.setSecurityManager(before)
            }
            return watch.found.toSortedSet()
        }
    }
}
