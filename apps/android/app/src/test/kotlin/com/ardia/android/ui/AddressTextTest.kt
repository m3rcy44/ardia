package com.ardia.android.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AddressTextTest {
    private fun AddressText.press(letter: Char) {
        val at = field.selection
        edit(TextFieldValue(field.text.replaceRange(at.min, at.max, letter.toString()), TextRange(at.min + 1)))
    }

    private fun completionFor(query: String) = if ("example.com".startsWith(query)) "example.com".removePrefix(query) else ""

    @Test
    fun lettersTypedDuringALookupAreKeptHoweverLateItsAnswerIs() {
        for (late in 0..11) {
            val text = AddressText("")
            val asked = ArrayDeque<String>()
            for (letter in "example.org") {
                text.press(letter)
                asked += text.typed
                if (asked.size > late) asked.removeFirst().let { text.complete(it, completionFor(it)) }
            }
            while (asked.isNotEmpty()) asked.removeFirst().let { text.complete(it, completionFor(it)) }
            assertEquals("answers $late letters late", "example.org", text.entered)
        }
    }

    @Test
    fun aCompletionIsKeptApartFromWhatWasTypedUntilItIsUsed() {
        val text = AddressText("")
        text.press('e')
        assertTrue(text.complete("e", "xample.com"))
        assertEquals(TextFieldValue("e", TextRange(1)), text.field)
        assertEquals("example.com", text.entered)
        text.press('x')
        assertEquals("ex", text.entered)
    }

    @Test
    fun anAnswerNeverRefillsAClearedField() {
        val text = AddressText("")
        text.press('e')
        text.replace("")
        assertFalse(text.complete("e", "xample.com"))
        assertEquals("", text.entered)
    }

    @Test
    fun anAnswerLeavesTheCursorWhereItIsInTheMiddleOfAWord() {
        val text = AddressText("")
        text.replace("exmple")
        text.edit(TextFieldValue("exmple", TextRange(2)))
        text.press('a')
        for (found in listOf("", ".com")) {
            assertTrue(text.complete("example", found))
            assertEquals(TextFieldValue("example", TextRange(3)), text.field)
            assertEquals("example", text.entered)
        }
    }

    @Test
    fun theOpenedAddressStaysSelectedSoTypingReplacesIt() {
        val text = AddressText("https://example.com/")
        assertTrue(text.complete("https://example.com/", ""))
        assertEquals(TextRange(0, 20), text.field.selection)
        text.press('a')
        assertEquals("a", text.field.text)
    }

    @Test
    fun backspaceRemovesOnlyTheCompletionAndDoesNotBringItBack() {
        val text = AddressText("")
        text.press('e')
        text.press('x')
        text.complete("ex", "ample.com")
        text.edit(TextFieldValue("e", TextRange(1)))
        assertEquals("ex", text.entered)
        assertTrue(text.complete("ex", "ample.com"))
        assertEquals("ex", text.entered)
        text.edit(TextFieldValue("e", TextRange(1)))
        assertEquals("e", text.entered)
    }

    @Test
    fun aKeywordStaysHiddenInItsSearchAndAfterBackspaceLeavesIt() {
        val text = AddressText("")
        text.startScope(TextFieldValue("yt ", TextRange(3)))
        assertEquals("", text.typed)
        text.press('c')
        assertEquals("c", text.typed)
        text.edit(text.field.copy(selection = TextRange(0, 4)))
        text.press('d')
        assertEquals("d", text.typed)
        text.edit(TextFieldValue("yt ", TextRange(3)))
        assertTrue(text.scoped)
        text.edit(TextFieldValue("yt", TextRange(2)))
        assertFalse(text.scoped)
        assertEquals("", text.typed)
        text.press('g')
        assertEquals("g", text.typed)
        assertEquals("gh", text.typedIn(TextFieldValue("ytgh")))
    }

    @Test
    fun leavingASearchKeepsWhatWasTypedInIt() {
        val text = AddressText("")
        text.startScope(TextFieldValue("yt ", TextRange(3)))
        text.press('c')
        text.endScope()
        assertEquals("c", text.typed)
        text.press('a')
        assertEquals("ca", text.typed)
    }

    @Test
    fun backspaceOverACompletionKeepsALetterOfAnySize() {
        for (letter in listOf("e", "\uD842\uDFB7", "e\u0301")) {
            val leftByKeyboards = listOf(letter.length, Character.charCount(letter.codePointBefore(letter.length)), 1).map { letter.dropLast(it) }
            for (left in leftByKeyboards) {
                val text = AddressText("")
                text.edit(TextFieldValue(letter, TextRange(letter.length)))
                assertTrue(text.complete(letter, ".com"))
                text.edit(TextFieldValue(left, TextRange(left.length)))
                assertEquals(letter, text.entered)
            }
        }
    }

    @Test
    fun clearingALongerTextWithACompletionClearsIt() {
        val text = AddressText("")
        text.press('e')
        text.press('x')
        text.complete("ex", "ample.com")
        text.edit(TextFieldValue(""))
        assertEquals("", text.entered)
    }

    @Test
    fun theFieldShowsTheCompletionAndHidesTheKeyword() {
        val completed = AddressLook(0, "ample.com", Color.Red).filter(AnnotatedString("ex"))
        assertEquals("example.com", completed.text.text)
        assertEquals(listOf(0, 1, 2, 2, 2), listOf(0, 1, 2, 3, 11).map(completed.offsetMapping::transformedToOriginal))
        val scoped = AddressLook(3, "", Color.Red).filter(AnnotatedString("yt cats"))
        assertEquals("cats", scoped.text.text)
        assertEquals(listOf(0, 0, 0, 4), listOf(0, 2, 3, 7).map(scoped.offsetMapping::originalToTransformed))
        assertEquals(listOf(3, 7), listOf(0, 4).map(scoped.offsetMapping::transformedToOriginal))
    }
}
