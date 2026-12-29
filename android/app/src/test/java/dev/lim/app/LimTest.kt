package dev.lim.app

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class LimTest {
    private val want = Pairing("ws://100.64.0.1:7340", "abc123def456")

    @Test
    fun pairingIsReadFromWhateverIsPasted() {
        for (text in listOf(
            "url: ws://100.64.0.1:7340\ntoken: abc123def456",
            "ws://100.64.0.1:7340 abc123def456",
            "lim://pair?url=ws%3A%2F%2F100.64.0.1%3A7340&token=abc123def456",
            "URL   ws://100.64.0.1:7340/\nToken abc123def456\n",
        )) assertEquals(text, want, parsePairing(text))
        assertNull(parsePairing("wss://host token=abc123def456"))
        assertNull(parsePairing("ws://100.64.0.1:7340"))
    }

    @Test
    fun pagesAreToldApartAndGetTheirPolicyFirst() {
        fun of(kind: String) = node(JSONObject("""{"id":"n","parent":null,"title":"n","kind":$kind}"""))
        assertEquals(true, of("""{"type":"artifact","mime":"text/html","blob":""}""").isPage)
        assertEquals(true, of("""{"type":"file","path":"/tmp/A.HTML"}""").isPage)
        assertEquals(false, of("""{"type":"artifact","mime":"text/markdown","blob":""}""").isPage)
        assertEquals(false, of("""{"type":"note"}""").isPage)
        val page = withPolicy("<!DOCTYPE html><script>x()</script>")
        assertEquals(true, page.startsWith("<!DOCTYPE html><meta http-equiv=\"Content-Security-Policy\""))
        assertEquals(true, page.endsWith("<script>x()</script>"))
        assertEquals(true, withPolicy("<p>hi</p>").startsWith("<meta "))
    }

    @Test
    fun marksAreRead() {
        fun of(mark: String) = node(JSONObject("""{"id":"n","parent":null,"title":"n","kind":{"type":"note"}$mark}"""))
        val marked = of(""","mark":{"color":"teal","emoji":"⭐"}""")
        assertEquals("teal", marked.markColor)
        assertEquals("⭐", marked.markEmoji)
        assertEquals(null, of("").markColor)
        assertEquals(null, of(""","mark":{"color":"red"}""").markEmoji)
    }

    @Test
    fun blockOffsetsAreBytes() {
        val source = "# Né\n\ntwo\nlines\n\n- [x] done\n```\ncode\n```"
        val parsed = blocks(source)
        assertEquals(listOf("Né", "two lines", "☑  done", "code"), parsed.map { it.text })
        val bytes = source.toByteArray()
        for (b in parsed) assertEquals(b.source, String(bytes.copyOfRange(b.start, b.end)))
    }

    @Test
    fun inlineMarks() {
        assertEquals(
            listOf(Span("a ", Style.Plain), Span("b", Style.Code), Span(" ", Style.Plain), Span("c", Style.Bold)),
            spans("a `b` **c**"),
        )
    }

    @Test
    fun collapsingHidesTheWholeSubtree() {
        val tree = listOf("a" to 0, "b" to 1, "c" to 2, "d" to 0).map { (id, depth) ->
            Row(depth, node(JSONObject("""{"id":"$id","parent":null,"title":"$id","kind":{"type":"note"}}""")))
        }
        assertEquals(listOf("a", "d"), visible(tree, setOf("a", "b")).map { it.node.id })
        assertEquals(listOf("a", "b", "d"), visible(tree, setOf("b")).map { it.node.id })
    }

    @Test
    fun startOptionsFromTheServer() {
        val options = startOptions(
            """{"harnesses":[{"id":"claude","label":"Claude Code","unavailable":null,
               "models":[{"id":"m","label":"M"}],"modes":[]}],"default_cwd":null,
               "directories":["/a"],"recent":["/b","/a"]}""",
        )
        assertNull(options.harnesses[0].unavailable)
        assertEquals("M", options.harnesses[0].models[0].label)
        assertNull(options.defaultCwd)
        assertEquals(listOf("/a", "/b"), options.directories)
        assertEquals(StartOptions(), startOptions("{}"))
    }

    @Test
    fun asksOfEveryKind() {
        val parsed = asks(
            """[{"id":"1","agent":"a","at":0,"kind":{"type":"permission","title":"Run?","detail":null,"tool":null,
               "options":[{"id":"y","label":"Allow","kind":"allow_once"}]}},
               {"id":"2","agent":"a","at":0,"kind":{"type":"question","question":"Which?","options":[],"free_text":true}},
               {"id":"3","agent":"a","at":0,"kind":{"type":"review","summary":"Ready"}}]""",
        )
        assertEquals(listOf("Run?", "Which?", "Ready"), parsed.map { it.title })
        assertNull(parsed[0].detail)
        assertEquals("allow_once", parsed[0].options[0].kind)
    }

    @Test
    fun diffLinesAreNumberedAndCommentsPlaced() {
        val file = JSONObject(
            """{"path":"a","hunks":[{"old_start":3,"new_start":3,"lines":[
               {"kind":"context","text":"a"},{"kind":"remove","text":"b"},
               {"kind":"add","text":"B"},{"kind":"add","text":"C"},{"kind":"context","text":"d"}]}]}""",
        )
        val lines = codeLines(file).single()
        assertEquals(listOf(3, 4, 4, 5, 6), lines.map { it.number })
        assertEquals(listOf("new", "old", "new", "new", "new"), lines.map { it.side })
        fun anchor(line: Int, side: String, quote: String) =
            JSONObject().put("type", "line").put("line", line).put("side", side).put("quote", quote)
        assertEquals(1, placeOf(anchor(4, "old", "b"), lines))
        assertEquals(2, placeOf(anchor(4, "new", "B"), lines))
        // A range goes under its last line, over the other side's lines.
        assertEquals(3, placeOf(anchor(3, "new", "a\nB\nC"), lines))
        assertNull(placeOf(anchor(4, "new", "changed"), lines))
    }
}
