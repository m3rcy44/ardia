package com.ardia.android.ui

import android.app.Application
import android.content.ClipData
import android.content.ClipboardManager
import android.os.Looper
import android.os.SystemClock
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextRange
import java.time.Duration
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowInputMethodManager

@Implements(InputMethodManager::class)
class KeyboardConnection : ShadowInputMethodManager() {
    @Implementation
    override fun restartInput(view: View?) {
        restarts++
        current?.closeConnection()
        current = view?.onCreateInputConnection(EditorInfo())
    }

    companion object {
        var restarts = 0
        var current: InputConnection? = null
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, shadows = [KeyboardConnection::class])
class AddressTypingTest {
    private val address = AddressText("")
    private lateinit var activity: ComponentActivity

    private fun settle() = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(50))

    private fun openField() = show { modifier ->
        AddressField(
            address,
            onEdit = { next -> if (SearchScopeRules.keywordBeforeSpace(address.typed, address.typedIn(next)) == "yt") address.startScope(next) else address.edit(next) },
            onGo = {},
            modifier = modifier,
        )
    }

    private fun show(field: @Composable (Modifier) -> Unit) {
        KeyboardConnection.current = null
        activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
        activity.setContent {
            val focus = remember { FocusRequester() }
            field(Modifier.fillMaxWidth().focusRequester(focus))
            LaunchedEffect(Unit) { focus.requestFocus() }
        }
        settle()
        if (KeyboardConnection.current == null) {
            KeyboardConnection.current = checkNotNull(activity.window.decorView.findFocus()).onCreateInputConnection(EditorInfo())
        }
        assertNotNull("the field took the keyboard", KeyboardConnection.current)
        KeyboardConnection.restarts = 0
    }

    private fun editableNode(field: View): SemanticsNode {
        fun find(node: SemanticsNode): SemanticsNode? =
            if (SemanticsProperties.EditableText in node.config) node else node.children.firstNotNullOfOrNull(::find)
        return checkNotNull(find((field as RootForTest).semanticsOwner.unmergedRootSemanticsNode))
    }

    private fun asScreenReadersGetIt(): Triple<String, TextRange, String> {
        settle()
        val field = checkNotNull(activity.window.decorView.findFocus())
        val node = editableNode(field)
        val info = checkNotNull(field.accessibilityNodeProvider.createAccessibilityNodeInfo(node.id))
        return Triple(info.text.toString(), node.config[SemanticsProperties.TextSelectionRange], node.config[SemanticsProperties.ContentDescription].single())
    }

    private fun type(text: String, whileOnItsWay: () -> Unit) {
        for (letter in text) {
            val sentTo = checkNotNull(KeyboardConnection.current)
            whileOnItsWay()
            settle()
            sentTo.commitText(letter.toString(), 1)
            settle()
        }
    }

    @Test
    fun lettersOnTheirWayWhenACompletionIsShownAllArrive() {
        openField()
        type("example.org") {
            val asked = address.typed
            if (asked.isNotEmpty() && "example.com".startsWith(asked)) assertTrue(address.complete(asked, "example.com".removePrefix(asked)))
        }
        assertEquals("example.org", address.typed)
        assertEquals("keyboard restarts", 0, KeyboardConnection.restarts)
    }

    @Test
    fun aScreenReaderGetsWhatWasTypedAndTheCompletionOnlyAsASuggestion() {
        openField()
        type("ex") {}
        assertTrue(address.complete("ex", "ample.com"))
        assertEquals(Triple("ex", TextRange(2), "Address, suggested: example.com"), asScreenReadersGetIt())
        type("it") {}
        assertEquals(Triple("exit", TextRange(4), "Address"), asScreenReadersGetIt())
    }

    @Test
    fun aScreenReaderGetsASiteSearchWithoutItsHiddenKeyword() {
        openField()
        type("yt cats") {}
        assertEquals(Triple("cats", TextRange(4), "Address"), asScreenReadersGetIt())
    }

    private fun complete(found: String = "ample.com") {
        address.replace("")
        settle()
        type("ex") {}
        assertTrue(address.complete("ex", found))
        settle()
    }

    private fun press(key: Int, meta: Int = 0) {
        val now = SystemClock.uptimeMillis()
        for (action in listOf(KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP)) activity.dispatchKeyEvent(KeyEvent(now, now, action, key, 0, meta))
        settle()
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun aTapOnTheCompletionAcceptsItAndTypingGoesOnThere() {
        openField()
        val long = "ample.com/" + "a-long-path/".repeat(20)
        complete(long)
        tapLetter(6)
        assertEquals("ex$long", address.field.text)
        assertTrue("cursor ${address.field.selection}", address.field.selection.collapsed && address.field.selection.start in 6..7)
        complete(long)
        touch(6, 700)
        assertEquals("ex$long", address.field.text)
        assertEquals("ex$long", address.typed)
        complete()
        tapLetter(6)
        assertEquals("", address.completion)
        assertEquals("example.com", address.field.text)
        assertTrue("cursor ${address.field.selection}", address.field.selection.collapsed && address.field.selection.start in 6..7)
        address.edit(address.field.copy(selection = TextRange(11)))
        settle()
        type(".au") {}
        assertEquals("example.com.au", address.entered)
    }

    private fun tapLetter(index: Int) = touch(index, 60)

    private fun touch(index: Int, heldMs: Long, thenTo: Int = index) {
        val field = checkNotNull(activity.window.decorView.findFocus())
        val node = editableNode(field)
        val layout = mutableListOf<TextLayoutResult>().also { checkNotNull(node.config[SemanticsActions.GetTextLayoutResult].action).invoke(it) }.single()
        val at = IntArray(2).also(field::getLocationInWindow)
        val last = layout.layoutInput.text.length - 1
        fun spot(letter: Int) = layout.getBoundingBox(letter.coerceAtMost(last)).center +
            node.positionInRoot + Offset(at[0].toFloat(), at[1].toFloat()) + Offset(if (letter > last) 40f else 0f, 0f)
        val down = SystemClock.uptimeMillis()
        fun send(action: Int, letter: Int) {
            val touch = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, spot(letter).x, spot(letter).y, 0)
            activity.dispatchTouchEvent(touch)
            touch.recycle()
        }
        send(MotionEvent.ACTION_DOWN, index)
        if (heldMs > 0) shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(heldMs))
        if (thenTo != index) {
            send(MotionEvent.ACTION_MOVE, thenTo)
            settle()
        }
        send(MotionEvent.ACTION_UP, thenTo)
        settle()
        settle()
    }

    private data class Outcome(val text: String, val selection: TextRange, val typed: String, val copied: String?, val afterZ: String)

    private val waysToUseACompletion: Map<String, () -> Unit> = buildMap {
        val ctrl = KeyEvent.META_CTRL_ON or KeyEvent.META_CTRL_LEFT_ON
        val shift = KeyEvent.META_SHIFT_ON or KeyEvent.META_SHIFT_LEFT_ON
        val alt = KeyEvent.META_ALT_ON or KeyEvent.META_ALT_LEFT_ON
        val moving = listOf(
            KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT, KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN,
            KeyEvent.KEYCODE_MOVE_HOME, KeyEvent.KEYCODE_MOVE_END, KeyEvent.KEYCODE_PAGE_UP, KeyEvent.KEYCODE_PAGE_DOWN,
        )
        for ((name, meta) in mapOf("" to 0, "Shift " to shift, "Ctrl " to ctrl, "Ctrl Shift " to (ctrl or shift), "Alt " to alt)) {
            for (key in moving + KeyEvent.KEYCODE_DEL + KeyEvent.KEYCODE_FORWARD_DEL) put(name + KeyEvent.keyCodeToString(key)) { press(key, meta) }
        }
        put("Ctrl Insert") { press(KeyEvent.KEYCODE_INSERT, ctrl) }
        put("Shift twice left") { repeat(2) { press(KeyEvent.KEYCODE_DPAD_LEFT, shift) } }
        put("Copy") { press(KeyEvent.KEYCODE_COPY) }
        put("Cut") { press(KeyEvent.KEYCODE_CUT) }
        put("keyboard selects everything") {
            checkNotNull(KeyboardConnection.current).performContextMenuAction(android.R.id.selectAll)
            settle()
        }
        put("keyboard moves the cursor") {
            checkNotNull(KeyboardConnection.current).setSelection(1, 1)
            settle()
        }
        for (letter in listOf(1, 6, 99)) {
            put("tap at $letter") { touch(letter, 60) }
            put("quick tap at $letter") { touch(letter, 0) }
            put("long press at $letter") { touch(letter, 700) }
        }
        put("double tap at 6") { repeat(2) { touch(6, 30) } }
        put("long press and drag from 6 to 9") { touch(6, 700, thenTo = 9) }
    }

    private fun outcomes(old: Boolean): Map<String, Outcome> {
        val before = AddressIn110()
        show { modifier -> if (old) AddressFieldIn110(before, modifier) else AddressField(address, onEdit = address::edit, onGo = {}, modifier = modifier) }
        val clipboard = activity.getSystemService(ClipboardManager::class.java)
        return waysToUseACompletion.mapValues { (name, use) ->
            if (old) before.clear() else address.replace("")
            settle()
            type("ex") {}
            if (old) before.complete("ex", "ample.com") else assertTrue(name, address.complete("ex", "ample.com"))
            settle()
            clipboard.setPrimaryClip(ClipData.newPlainText("", "nothing"))
            use()
            val field = if (old) before.field else address.field
            val typed = if (old) before.typed else address.typed
            val copied = clipboard.primaryClip?.getItemAt(0)?.text?.toString()
            type("z") {}
            Outcome(field.text, field.selection, typed, copied, if (old) before.field.text else address.entered)
        }
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun everyKeyAndTouchUsesACompletionAsItDidIn110() {
        val before = outcomes(old = true)
        val now = outcomes(old = false)
        val different = before.keys.filter { before[it] != now[it] }
        assertEquals("different: $different", different.associateWith { before[it] }, different.associateWith { now[it] })
        for (name in listOf("Copy", "Cut", "Ctrl Insert")) assertEquals(name, "ample.com", now.getValue(name).copied)
        assertTrue(now.values.toSet().size > 10)
    }

    @Test
    fun typingGoesOnAfterBackspaceRemovesACompletion() {
        openField()
        type("ex") {}
        assertTrue(address.complete("ex", "ample.com"))
        settle()
        checkNotNull(KeyboardConnection.current).deleteSurroundingText(1, 0)
        settle()
        assertEquals("ex", address.entered)
        type("it") {}
        assertEquals("exit", address.entered)
    }

    @Test
    fun lettersOnTheirWayWhenAKeywordOpensItsSearchAllArrive() {
        openField()
        type("yt") {}
        val sentTo = checkNotNull(KeyboardConnection.current)
        for (letter in " cats") {
            sentTo.commitText(letter.toString(), 1)
            settle()
        }
        assertEquals("cats", address.typed)
        assertEquals("keyboard restarts", 0, KeyboardConnection.restarts)
    }
}
