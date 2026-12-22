package com.ardia.android.ui

import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import com.ardia.android.theme.MaterialType

internal class AddressIn110 {
    var typed = ""
        private set
    private var completion = ""
    private var preventInline = false
    var field by mutableStateOf(TextFieldValue(""))
        private set

    fun clear() {
        typed = ""
        completion = ""
        field = TextFieldValue("")
    }

    fun complete(query: String, found: String) {
        completion = if (preventInline || found.isEmpty() || query.endsWith(' ')) "" else found
        field = TextFieldValue(query + completion, TextRange(query.length, query.length + completion.length))
    }

    fun edit(next: TextFieldValue) {
        if (next.text == field.text) {
            if (completion.isNotEmpty() && next.selection != field.selection) {
                typed = next.text
                completion = ""
            }
            field = next
            return
        }
        preventInline = next.text.length < typed.length + completion.length && next.text.length <= typed.length
        typed = next.text
        completion = ""
        field = next
    }
}

@Composable
internal fun AddressFieldIn110(address: AddressIn110, modifier: Modifier) = BasicTextField(
    value = address.field,
    onValueChange = address::edit,
    singleLine = true,
    textStyle = MaterialType.bodyLarge,
    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go, autoCorrectEnabled = false),
    modifier = modifier,
)
