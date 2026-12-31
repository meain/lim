package dev.lim.app

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ReviewTest {
    /** Line 3 of a ten line file changes. */
    private fun file(path: String, hash: String = "h") = JSONObject(
        """{"path":"$path","change":"modified","hash":"$hash","hunks":[{"old_start":1,"new_start":1,"lines":[
            {"kind":"context","text":"a"},{"kind":"context","text":"b"},
            {"kind":"remove","text":"let x = 1"},{"kind":"add","text":"let x = 2"},
            {"kind":"context","text":"d"},{"kind":"context","text":"e"},{"kind":"context","text":"f"}]}]}""",
    )

    private val text = listOf("a", "b", "let x = 2", "d", "e", "f", "g", "h", "i", "j")

    private fun comment(id: String, line: Int, quote: String, side: String = "new") = JSONObject()
        .put("id", id).put(
            "anchor",
            JSONObject().put("type", "line").put("path", "f").put("line", line).put("side", side).put("quote", quote),
        )

    private fun step(title: String, path: String) =
        JSONObject().put("title", title).put("reason", "r").put("files", JSONArray().put(file(path)))

    private fun rows(
        files: List<JSONObject>, comments: List<JSONObject> = emptyList(), viewed: Map<String, String>? = emptyMap(),
        unfolded: Set<String> = emptySet(), texts: Map<String, List<String>> = emptyMap(),
        folded: Map<String, Boolean> = emptyMap(),
    ) = reviewRows(listOf(FileGroup("", "", emptyList(), files)), comments, viewed, folded, unfolded, texts)

    @Test
    fun filesGoByTheStepsAndElseByFolder() {
        val changes = JSONObject().put("files", JSONArray().put(file("src/b")).put(file("a")).put(file("src/a")))
        val byFolder = changeGroups(changes, emptyList(), emptyList())
        assertEquals(listOf("", "src/"), byFolder.map { it.title })
        assertEquals(listOf("src/a", "src/b"), byFolder[1].files.map { it.getString("path") })
        val bySteps = changeGroups(changes, listOf(step("First", "src/a")), emptyList())
        assertEquals(listOf("First", "Other changes"), bySteps.map { it.title })
        assertEquals(listOf("src/b", "a"), bySteps[1].files.map { it.getString("path") })
    }

    @Test
    fun unchangedLinesAreCountedAndOpenOnce() {
        val shut = rows(listOf(file("f")))
        val below = shut.rows.filterIsInstance<ReviewRow.Gap>().single()
        assertNull(below.hidden)
        assertEquals(emptySet<String>(), shut.wanted)

        val asked = rows(listOf(file("f")), unfolded = setOf(gapKey("f", below.n)))
        assertEquals(setOf("f"), asked.wanted)

        val read = rows(listOf(file("f")), unfolded = setOf(gapKey("f", below.n)), texts = mapOf("f" to text))
        assertEquals(emptyList<ReviewRow.Gap>(), read.rows.filterIsInstance<ReviewRow.Gap>())
        val last = read.lines.getValue("f").last()
        assertEquals(CodeLine(10, 10, "context", "j"), last)
    }

    @Test
    fun commentsSitUnderTheirLinesOrAreLost() {
        val found = rows(
            listOf(file("f")),
            listOf(comment("range", 3, "let x = 1\nlet x = 2", "old"), comment("gone", 3, "nothing")),
        )
        val keys = found.rows.map { it.key }
        assertEquals("ogone", keys.first())
        assertEquals("lf:null:3", keys[keys.indexOf("crange") - 1])
    }

    @Test
    fun aCommentInAGapOpensItOnceTheFileIsRead() {
        val comments = listOf(comment("c", 9, "i"))
        val before = rows(listOf(file("f")), comments)
        assertEquals(setOf("f"), before.wanted)
        assertEquals(emptyList<ReviewRow.Lost>(), before.rows.filterIsInstance<ReviewRow.Lost>())
        val after = rows(listOf(file("f")), comments, texts = mapOf("f" to text))
        assertEquals("lf:9:9", after.rows[after.rows.indexOfFirst { it.key == "cc" } - 1].key)
    }

    @Test
    fun viewedFilesFoldAndTheNextOneIsFound() {
        val files = listOf(file("a"), file("b"), file("c"))
        val model = rows(files, viewed = mapOf("b" to "h", "c" to "old"))
        assertEquals(listOf(true, false, true), model.files.map { it.open })
        assertEquals("c", model.nextUnviewed("a")?.key)
        assertEquals("a", model.nextUnviewed("c")?.key)
        assertEquals(listOf("ea", "ec"), model.rows.filterIsInstance<ReviewRow.End>().map { it.key })
        assertEquals(true, rows(files, viewed = mapOf("b" to "h"), folded = mapOf("b" to false)).files[1].open)
        // The turns tab marks nothing.
        assertEquals(emptyList<ReviewRow.End>(), rows(files, viewed = null).rows.filterIsInstance<ReviewRow.End>())
    }

    @Test
    fun theChangedWordsAreMarked() {
        val (a, b) = changedWords("let total = 10", "let total = 12")!!
        assertEquals("10", "let total = 10".substring(a))
        assertEquals("12", "let total = 12".substring(b))
        assertNull(changedWords("abc", "xyz"))
    }

    @Test
    fun coloursAreCutIntoLines() {
        val cut = perLine(listOf("ab", "cd"), listOf(Span(1, 4, "s")))
        assertEquals(listOf(listOf(Span(1, 2, "s")), listOf(Span(0, 1, "s"))), cut)
        val seen = mutableListOf<String>()
        colourDiff(codeLines(file("f")).single()) { seen.add(it); emptyList<Span<Int>>() }
        assertEquals(listOf("a\nb\nlet x = 1\nd\ne\nf", "a\nb\nlet x = 2\nd\ne\nf"), seen)
        assertEquals(5, untabbed("\tab", 2))
    }

    @Test
    fun aRangeCommentNamesItsEnd() {
        val lines = codeLines(file("f")).single().subList(3, 5)
        val anchor = JSONObject(Commands.lineComment("n", "f", lines, "why", ask = false)).getJSONObject("anchor")
        assertEquals("let x = 2\nd", anchor.getString("quote"))
        assertEquals(3, anchor.getInt("line"))
        assertEquals(4, anchor.getInt("end"))
    }
}
