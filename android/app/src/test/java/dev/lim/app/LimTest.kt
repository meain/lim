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
    fun callsFoldOnceAMessageFollows() {
        fun item(id: String, body: String) = JSONObject("""{"id":"$id","body":$body}""")
        fun call(id: String, status: String = "done") =
            item(id, """{"type":"tool","kind":"read","title":"Read a","status":"$status"}""")
        fun message(id: String) = item(id, """{"type":"message"}""")
        val items = listOf(
            call("1"), call("2", "failed"), call("3", "running"), message("4"),
            call("5"), message("6"), call("7"), call("8"),
        )
        val folded = entries(items, emptyList())
        assertEquals(listOf("3", "fold:4", "4", "5", "6", "7", "8"), folded.map { it.key })
        assertEquals("Read 1 file", summary(folded[1].items))
        assertEquals(1, failures(folded[1].items, emptyList()))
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
    fun aFenceEndsWithAsManyMarks() {
        val parsed = blocks("````draft https://x.y\nHi\n\n```sh\nls\n```\n````\nafter\n~~~\na\n```\n~~~\n```js\nopen")
        assertEquals(listOf("Hi\n\n```sh\nls\n```", "after", "a\n```", "open"), parsed.map { it.text })
        assertEquals(listOf(true, false, false, false), parsed.map { it.isLetter })
        assertEquals("draft https://x.y", parsed[0].info)
        assertEquals(BlockKind.Paragraph, blocks("```a``` b").single().kind)
    }

    @Test
    fun inlineMarks() {
        assertEquals(
            listOf(Span("a ", Style.Plain), Span("b", Style.Code), Span(" ", Style.Plain), Span("c", Style.Bold)),
            spans("a `b` **c**"),
        )
    }

    @Test
    fun finishedAgentsAreTheUnreadOnesThatAreDone() {
        fun of(id: String, status: String, seen: String) = Row(0, node(JSONObject(
            """{"id":"$id","parent":null,"title":"$id","kind":{"type":"agent","status":{"state":"$status"},"turns_ended":2$seen}}""",
        )))
        val rows = listOf(
            of("read", "idle", ",\"seen_turns\":2"),
            of("before", "idle", ""),
            of("a", "idle", ",\"seen_turns\":1"),
            of("busy", "running", ",\"seen_turns\":1"),
            of("asks", "idle", ",\"seen_turns\":1"),
            of("b", "failed", ",\"seen_turns\":0"),
        )
        assertEquals(listOf("a", "b"), finished(rows, setOf("asks"), emptyList()).map { it.id })
        assertEquals(listOf("b", "a"), finished(rows, setOf("asks"), listOf("a")).map { it.id })
    }

    @Test
    fun aCardSaysWhatWasAskedAndWhatCameOfIt() {
        fun message(turn: String, role: String, text: String, job: String = "") =
            JSONObject("""{"id":"x","turn":"$turn"$job,"body":{"type":"message","role":"$role","text":"$text"}}""")
        val detail = JSONObject(
            """{"turns":[{"id":"t1","prompt":"old","started_at":0,"ended_at":1000,"files":[]},
            {"id":"t2","prompt":"Last: `finish_run`\n\n---\n\nlook at CI","started_at":0,"ended_at":2520000,"files":[{},{}]}]}""",
        )
        val items = listOf(
            message("t1", "agent", "first"), message("t2", "agent", "done"),
            message("t2", "agent", "inner", ",\"job\":\"j\""),
        )
        assertEquals(Outcome("look at CI", "done", "42 min · 2 files changed"), outcome(detail, items))
        val never = outcome(JSONObject("{}"), listOf(message("t", "user", "hi")))
        assertEquals(Outcome("hi", null, "Did not start"), never)
        assertEquals("1 h 5 min", lasted(65 * 60_000L))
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
    fun defaultsGoBackAsTheyCame() {
        val defaults = Defaults(
            harness = "claude",
            agents = mapOf("claude" to AgentDefaults(model = "m", effort = "high")),
            spawnedUseDefaults = true,
        )
        val read = startOptions(JSONObject().put("defaults", defaults.json()).toString())
        assertEquals(defaults, read.defaults)
        val command = JSONObject(Commands.setDefaults(defaults))
        assertEquals("set_defaults", command.getString("type"))
    }

    @Test
    fun jobsAreATreeWithTheFinishedFolded() {
        val jobs = jobs(
            JSONObject(
                """{"jobs":[
                {"id":"a","kind":"subagent","title":"A","state":"done","started_at":1},
                {"id":"b","parent":"a","kind":"command","title":"B","state":"running","started_at":2},
                {"id":"c","parent":"a","kind":"subagent","title":"C","state":"done","started_at":3},
                {"id":"d","kind":"command","title":"D","state":"failed","started_at":4}]}""",
            ),
        )
        fun shown(shut: Set<String>, unfolded: Set<String?>) = jobRows(jobs, shut, unfolded).map {
            when (it) {
                is JobRow.One -> "${it.depth} ${it.job.id} ${it.live}"
                is JobRow.Finished -> "${it.depth} +${it.count}"
            }
        }
        // A finished one with something running under it is not folded away.
        assertEquals(listOf("0 a true", "1 b true", "1 +1", "0 +1"), shown(emptySet(), emptySet()))
        assertEquals(listOf("0 a true", "0 +1", "0 d false"), shown(setOf("a"), setOf(null)))
        assertEquals("1 command running", jobSummary(jobs))
        assertEquals("4 finished", jobSummary(jobs.map { it.copy(state = "done") }))
        assertEquals(emptyList<Job>(), jobs(JSONObject("{}")))
    }

    @Test
    fun asksOfEveryKind() {
        val parsed = asks(
            """[{"id":"1","agent":"a","at":0,"kind":{"type":"permission","title":"Run?","detail":null,"tool":null,
               "options":[{"id":"y","label":"Allow","kind":"allow_once"}]}},
               {"id":"2","agent":"a","at":0,"kind":{"type":"question","question":"Which?","options":[],"free_text":true}}]""",
        )
        assertEquals(listOf("Run?", "Which?"), parsed.map { it.title })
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

    @Test
    fun terminalScreensAreRead() {
        val parsed = screen(
            """{"cols":80,"lines":[{"runs":[{"col":2,"text":"hi","fg":1,"bg":[1,2,3],"flags":1}],"wrapped":true},
               {"runs":[]}],"cursor":{"row":1,"col":0,"shape":"bar"},
               "modes":{"app_cursor":true,"alt_screen":false},"history":7}""",
        )
        assertEquals(Run(2, "hi", TermColor.Indexed(1), TermColor.Rgb(0x010203), Flags.BOLD), parsed.lines[0].runs[0])
        assertEquals(Cursor(1, 0, "bar"), parsed.cursor)
        assertEquals(true, parsed.appCursor)
        assertEquals(7, parsed.history)
        assertEquals(1, used(parsed.lines).size)
        assertEquals(2, used(parsed.lines, parsed.cursor).size)
        assertNull(screen("""{"cols":80,"lines":[],"cursor":null,"modes":{},"history":0}""").cursor)
        assertEquals(listOf(Line(listOf(Run(0, "a")))), lines("""[{"runs":[{"col":0,"text":"a"}]}]"""))
    }

    @Test
    fun onlyAsciiIsDrawnAsOnePiece() {
        assertEquals(listOf(3 to "a b"), pieces(Run(3, "a b")))
        assertEquals(listOf(1 to "─", 2 to "e\u0301", 3 to "x"), pieces(Run(1, "─e\u0301x")))
        assertEquals(listOf(4 to "漢"), pieces(Run(4, "漢", flags = Flags.WIDE)))
        assertEquals(0xb42318, ansi(1, false))
        assertEquals(0xff8a80, ansi(1, true))
        assertEquals(0xff0000, ansi(196, false))
        assertEquals(0x080808, ansi(232, false))
    }

    @Test
    fun terminalKeysAreEncodedAsXtermDoes() {
        assertEquals("\u001b", keyData(Key.Esc, false, false))
        assertEquals("\t", keyData(Key.Tab, false, false))
        assertEquals("\u001b[A", keyData(Key.Up, false, false))
        assertEquals("\u001bOD", keyData(Key.Left, false, true))
        assertEquals("\u001b[1;5C", keyData(Key.Right, true, true))
        assertEquals("\u0003", control('c'))
        assertEquals("\u0003", control('C'))
        assertEquals("\u001b", control('['))
        assertEquals("\u0000", control(' '))
        assertNull(control('1'))
        assertEquals('c', typed("ls", "lsc"))
        assertEquals('x', typed("ls", "xls"))
        assertNull(typed("ls", "l"))
    }

    @Test
    fun terminalsSayWhyTheyStopped() {
        fun of(status: String) = node(
            JSONObject("""{"id":"n","parent":null,"title":"n","kind":{"type":"terminal","cwd":"/","command":null,"status":$status}}"""),
        )
        assertNull(ended(of("""{"state":"running"}""")))
        assertEquals("Exited with 2", ended(of("""{"state":"exited","code":2}""")))
        assertEquals("Exited", ended(of("""{"state":"exited","code":0}""")))
        assertNull(endedTag(of("""{"state":"exited","code":0}""")))
        assertEquals("Stopped", ended(of("""{"state":"exited","code":null}""")))
        assertEquals("Lost when the server stopped", ended(of("""{"state":"lost"}""")))
        assertEquals("lost", endedTag(of("""{"state":"lost"}""")))
    }
}
