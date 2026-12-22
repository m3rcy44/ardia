package com.ardia.android.ui

import android.view.View
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.LocalTextSelectionColors
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEvent
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isAltPressed
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isMetaPressed
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.PointerInputChange
import androidx.compose.ui.input.pointer.PointerInputScope
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.editableText
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.textSelectionRange
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.withStyle
import com.ardia.android.theme.MaterialType
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch

internal data class AddressLook(val hidden: Int, val completion: String, val highlight: Color) : VisualTransformation {
    override fun filter(text: AnnotatedString): TransformedText {
        val shown = buildAnnotatedString {
            append(text.subSequence(hidden, text.length))
            withStyle(SpanStyle(background = highlight)) { append(completion) }
        }
        return TransformedText(shown, object : OffsetMapping {
            override fun originalToTransformed(offset: Int): Int = (offset - hidden).coerceAtLeast(0)
            override fun transformedToOriginal(offset: Int): Int = (offset + hidden).coerceAtMost(text.length)
        })
    }
}

private val movesTheCursor = setOf(
    Key.DirectionLeft, Key.DirectionRight, Key.DirectionUp, Key.DirectionDown, Key.MoveHome, Key.MoveEnd, Key.PageUp, Key.PageDown,
    Key.NumPadDirectionLeft, Key.NumPadDirectionRight, Key.NumPadDirectionUp, Key.NumPadDirectionDown,
    Key.NumPadMoveHome, Key.NumPadMoveEnd, Key.NumPadPageUp, Key.NumPadPageDown,
)
private val usesTheSelection = movesTheCursor + setOf(Key.Copy, Key.Cut, Key.Delete)
private val usesTheSelectionWithCtrl = setOf(Key.A, Key.C, Key.X, Key.H, Key.Backslash, Key.Insert, Key.NumPadInsert)

private const val FIELD_UPDATE_MS = 100L

private class CompletionActions(private val address: AddressText, private val view: View, private val scope: CoroutineScope) {
    var fieldHasIt = false
    var layout: TextLayoutResult? = null
    private val waiting = ArrayDeque<android.view.KeyEvent>()
    private var replaying = false

    fun press(event: KeyEvent): Boolean {
        if (replaying || event.type != KeyEventType.KeyDown) return false
        if (waiting.isEmpty()) {
            if (address.drawn.isEmpty()) return false
            val plain = !event.isShiftPressed && !event.isCtrlPressed && !event.isAltPressed && !event.isMetaPressed
            if (event.key == Key.Backspace || (event.key == Key.Delete && plain)) {
                address.refuseCompletion()
                return true
            }
            if (event.key !in usesTheSelection && !(event.isCtrlPressed && event.key in usesTheSelectionWithCtrl)) return false
            address.writeCompletion()
            scope.launch { replayOnceTheFieldHasIt() }
        }
        return waiting.add(event.nativeKeyEvent)
    }

    private suspend fun replayOnceTheFieldHasIt() {
        while (address.written && !fieldHasIt) withFrameNanos { }
        replaying = true
        while (waiting.isNotEmpty()) view.dispatchKeyEvent(waiting.removeFirst())
        replaying = false
    }

    suspend fun touch(scope: PointerInputScope) = scope.awaitEachGesture {
        val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
        if (address.drawn.isEmpty()) return@awaitEachGesture
        val shown = layout
        val writingWouldScroll = shown != null && shown.size.width > size.width
        if (!writingWouldScroll) address.writeCompletion()
        var up: PointerInputChange? = null
        val beforeALongPress = viewConfiguration.longPressTimeoutMillis - FIELD_UPDATE_MS
        val lifted = withTimeoutOrNull(beforeALongPress) {
            up = waitForUpOrCancellation(PointerEventPass.Initial)
            true
        }
        if (lifted == null) {
            if (address.drawn.isNotEmpty()) address.writeCompletion()
            return@awaitEachGesture
        }
        val at = up?.position ?: return@awaitEachGesture
        val fieldHandlesIt = if (writingWouldScroll) (at - down.position).getDistance() > viewConfiguration.touchSlop else !address.written || fieldHasIt
        if (fieldHandlesIt || shown == null) return@awaitEachGesture
        val scrolled = shown.getCursorRect(address.typed.length).right > size.width
        val cursor = if (scrolled) address.entered.length else shown.getOffsetForPosition(at)
        address.writeCompletion()
        address.moveCursor(cursor)
        up?.consume()
    }
}

@Composable
internal fun AddressField(address: AddressText, onEdit: (TextFieldValue) -> Unit, onGo: () -> Unit, modifier: Modifier = Modifier) {
    val scheme = MaterialTheme.colorScheme
    val view = LocalView.current
    val scope = rememberCoroutineScope()
    val actions = remember(address, view) { CompletionActions(address, view, scope) }
    val written = address.written
    SideEffect { actions.fieldHasIt = written }
    BasicTextField(
        value = address.field,
        onValueChange = onEdit,
        singleLine = true,
        textStyle = MaterialType.bodyLarge.copy(color = scheme.onSurface),
        cursorBrush = SolidColor(if (address.drawn.isEmpty()) scheme.secondary else Color.Transparent),
        onTextLayout = { actions.layout = it },
        visualTransformation = AddressLook(address.hidden.length, address.drawn, LocalTextSelectionColors.current.backgroundColor),
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go, autoCorrectEnabled = false),
        keyboardActions = KeyboardActions(onGo = { onGo() }),
        modifier = modifier
            .onPreviewKeyEvent(actions::press)
            .pointerInput(actions) { actions.touch(this) }
            .semantics {
                contentDescription = if (address.completion.isEmpty()) "Address" else "Address, suggested: ${address.entered}"
                editableText = AnnotatedString(address.typed)
                textSelectionRange = address.typedSelection
            },
    )
}
