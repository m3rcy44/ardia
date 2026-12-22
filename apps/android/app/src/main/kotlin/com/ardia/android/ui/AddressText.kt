package com.ardia.android.ui

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.coerceIn
import androidx.compose.ui.text.input.TextFieldValue
import java.text.BreakIterator

internal class AddressText(start: String) {
    var field by mutableStateOf(TextFieldValue(start, TextRange(0, start.length)))
        private set
    var hidden by mutableStateOf("")
        private set
    var scoped by mutableStateOf(false)
        private set
    var completion by mutableStateOf("")
        private set
    var preventInline by mutableStateOf(false)
        private set
    var written by mutableStateOf(false)
        private set

    val drawn get() = if (written) "" else completion
    val typed get() = if (written) field.text.removeSuffix(completion) else field.text.removePrefix(hidden)
    val entered get() = typed + completion
    val typedSelection get() = shown(field.selection).coerceIn(0, typed.length)

    fun typedIn(next: TextFieldValue): String = next.text.removePrefix(hidden.commonPrefixWith(next.text))

    fun edit(next: TextFieldValue) {
        val moved = next.selection != field.selection
        if (drawn.isNotEmpty() && lostItsLastLetter(next.text)) return refuseCompletion()
        if (drawn.isNotEmpty() && moved && next.text == field.text) {
            val everything = !next.selection.collapsed && typed.length == shown(next.selection).length
            return write(entered, if (everything) TextRange(0, entered.length) else shown(next.selection))
        }
        if (next.text != field.text) {
            preventInline = next.text.length < typed.length + hidden.length + completion.length && next.text.length <= typed.length + hidden.length
        }
        if (next.text != field.text || moved) {
            completion = ""
            written = false
        }
        if (!next.text.startsWith(hidden)) {
            hidden = hidden.commonPrefixWith(next.text)
            scoped = false
        }
        field = next.copy(selection = next.selection.coerceIn(hidden.length, next.text.length))
    }

    fun replace(text: String) = write(text, TextRange(text.length))

    fun writeCompletion() {
        if (written) return
        val (typed, found) = typed to completion
        write(typed + found, TextRange(typed.length, typed.length + found.length))
        completion = found
        written = true
    }

    fun moveCursor(to: Int) = edit(field.copy(selection = TextRange(to.coerceIn(0, field.text.length))))

    fun refuseCompletion() {
        completion = ""
        preventInline = true
    }

    fun startScope(from: TextFieldValue = field) {
        hidden = from.text
        scoped = true
        completion = ""
        written = false
        field = from.copy(selection = TextRange(from.text.length))
    }

    fun endScope() {
        scoped = false
    }

    fun complete(query: String, found: String): Boolean {
        if (query != typed) return false
        if (written) return true
        val cursorAtEnd = field.selection == TextRange(field.text.length)
        completion = if (!cursorAtEnd || preventInline || query.endsWith(' ')) "" else found
        return true
    }

    private fun write(text: String, cursor: TextRange) {
        hidden = ""
        scoped = false
        completion = ""
        written = false
        field = TextFieldValue(text, cursor)
    }

    private fun shown(range: TextRange) = TextRange((range.start - hidden.length).coerceAtLeast(0), (range.end - hidden.length).coerceAtLeast(0))

    private fun lostItsLastLetter(next: String): Boolean {
        val text = field.text
        if (text.isEmpty() || !text.startsWith(next)) return false
        val letterStart = BreakIterator.getCharacterInstance().run {
            setText(text)
            last()
            previous()
        }
        return next.length in setOf(text.length - 1, text.offsetByCodePoints(text.length, -1), letterStart)
    }
}
