package dev.lim.app

import java.net.URLDecoder

data class Pairing(val url: String, val token: String)

private val URL_IN = Regex("""\bws://[^\s"'<>?&#]+""")
private val QUERY = Regex("""[?&](url|token)=([^&#\s]+)""")
private val LABELLED = Regex("""(?im)\btoken\b\s*[:=]?\s*["']?([A-Za-z0-9._~+/=-]{8,})""")

/**
 * Reads what was pasted: the output of `lim-server pair`, a link with `url` and
 * `token` parameters, or a url and a token typed apart.
 */
fun parsePairing(text: String): Pairing? {
    val query = QUERY.findAll(text).associate { it.groupValues[1] to URLDecoder.decode(it.groupValues[2], "UTF-8") }
    val url = query["url"]?.takeIf { it.startsWith("ws://") } ?: URL_IN.find(text)?.value ?: return null
    val token = query["token"]
        ?: LABELLED.find(text)?.groupValues?.get(1)
        // Else the one other word on it.
        ?: text.split(Regex("""\s+""")).filter { it.length >= 8 && "://" !in it }.singleOrNull()
        ?: return null
    return Pairing(url.trimEnd('/', '.', ','), token)
}
