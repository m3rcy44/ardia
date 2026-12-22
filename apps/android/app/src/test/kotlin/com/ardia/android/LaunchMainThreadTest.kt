package com.ardia.android

import android.app.Application
import android.content.Context
import android.os.Looper
import com.ardia.android.browse.AirTrafficStore
import com.ardia.android.browse.Browser
import com.ardia.android.browse.SitePermissions
import com.ardia.android.filtering.AndroidBlocking
import com.ardia.android.telemetry.PreferencesTelemetryStore
import com.ardia.android.testing.MainThreadWatch
import com.ardia.android.testing.WatchedContext
import com.ardia.browser.SitePermission
import com.ardia.phone.SitePermissionStore
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.util.ReflectionHelpers
import org.robolectric.util.ReflectionHelpers.ClassParameter

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class)
class LaunchMainThreadTest {
    private val host = RuntimeEnvironment.getApplication()
    private val context = WatchedContext(host.baseContext, Thread.currentThread())
    private val app = ArdiaRustApp().also {
        context.app = it
        ReflectionHelpers.callInstanceMethod<Any>(it, "attach", ClassParameter.from(Context::class.java, context))
    }

    @After
    fun stop() {
        context.release()
        app.scope.cancel()
    }

    private fun runMainWhile(isWaiting: () -> Boolean) {
        while (isWaiting()) {
            shadowOf(Looper.getMainLooper()).idle()
            Thread.sleep(2)
        }
    }

    private fun launched(): Browser {
        runMainWhile { app.launch.value is Launch.Opening }
        return (app.launch.value as? Launch.Ready ?: throw AssertionError("${app.launch.value}")).browser
    }

    @Test
    fun theLaunchTouchesNoFilesOnTheMainThread() {
        val waitedFor = mutableSetOf<String>()
        val found = MainThreadWatch.during(listOf(host.dataDir)) { watch ->
            CoroutineScope(Dispatchers.Unconfined).launch {
                app.launch.first { it !is Launch.Opening }
                watch.end()
                waitedFor += context.waitedForOnMain
            }
            app.onCreate()
            launched()
        }
        found.forEach { println("FOUND $it") }
        assertEquals("the main thread waits for these settings files", emptySet<String>(), waitedFor)
        assertEquals(emptySet<String>(), found)
        assertTrue("${context.readAway}", PreferencesTelemetryStore.FILE in context.readAway)
    }

    private fun waitsFor(file: String, reader: Class<*>? = null): Browser {
        context.held = file
        context.heldFor = reader
        app.onCreate()
        runMainWhile { !context.isHolding && app.launch.value is Launch.Opening }
        assertTrue("$file isn't read on a worker", context.isHolding)
        repeat(250) { turn ->
            shadowOf(Looper.getMainLooper()).idle()
            Thread.sleep(2)
            assertEquals("turn $turn", Launch.Opening, app.launch.value)
        }
        context.release()
        val browser = launched()
        assertTrue("the main thread waited for $file", file !in context.waitedForOnMain)
        return browser
    }

    @Test
    fun noPageCanOpenBeforeSitePermissionsAreKnown() {
        SitePermissionStore(host.getSharedPreferences(SitePermissions.PREFERENCES, Context.MODE_PRIVATE)).remember("https://example.com", "example.com", SitePermission.Camera)
        assertEquals(listOf("example.com"), waitsFor(SitePermissions.PREFERENCES).sitePermissions.grants.value.map { it.host })
    }

    @Test
    fun noPageCanOpenBeforeBlockingIsKnown() {
        val stored = host.getSharedPreferences("ardia-blocking", Context.MODE_PRIVATE)
        stored.edit().putString("filters.custom", """[{"id":"mine","url":"https://example.com/list.txt","title":"Mine"}]""").commit()
        assertEquals(1, waitsFor("ardia-blocking", AndroidBlocking::class.java).blocking.lists.state.value.customListCount)
    }

    @Test
    fun damagedFilesNeverStopTheLaunch() {
        File(host.cacheDir, "Blocking/Filters").apply { mkdirs() }.resolve("filters.json").writeText("{ not json")
        File(host.dataDir, "shared_prefs").apply { mkdirs() }.resolve("${AirTrafficStore.PREFERENCES}.xml").writeText("not xml")
        context.unreadable = PreferencesTelemetryStore.FILE
        app.onCreate()
        val browser = launched()
        assertEquals(null, browser.blocking.lists.state.value.lastUpdated)
        assertTrue(browser.airTraffic.rules.value.isEmpty())
        assertTrue(browser.blocking.lists.state.value.lists.isNotEmpty())
    }

    @Test
    fun theWatchSeesReadsWritesAndPreferences() {
        val handedOver = host.getSharedPreferences("handed-over", Context.MODE_PRIVATE).also { it.all }
        val found = MainThreadWatch.during(listOf(host.dataDir)) {
            File(host.filesDir, "a").writeText("a")
            File(host.filesDir, "a").readText()
            host.getSharedPreferences("probe", Context.MODE_PRIVATE).edit().putString("k", "v").commit()
            handedOver.edit().putString("k", "v").apply()
            val worker = Thread { File(host.filesDir, "from-a-worker").writeText("b") }
            worker.start()
            worker.join()
        }
        assertTrue(found.any { it.endsWith("writes files/a") })
        assertTrue(found.any { it.endsWith("reads files/a") })
        assertTrue(found.any { "shared_prefs/probe.xml" in it })
        assertTrue(found.none { "from-a-worker" in it || "handed-over" in it })
    }
}
