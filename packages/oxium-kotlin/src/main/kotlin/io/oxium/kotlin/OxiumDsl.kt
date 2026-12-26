package io.oxium.kotlin

import io.oxium.AppDriver
import io.oxium.ElementHandle
import io.oxium.NetMock
import io.oxium.Oxium
import io.oxium.OxiumAssertions
import io.oxium.OxiumSession
import io.oxium.StubHandle

val OxiumSession.app: AppDriver get() = app()
val OxiumSession.net: NetMock get() = net()

/**
 * Idiomatic Kotlin DSL layered over `io.oxium` (zero extra engine logic).
 */
inline fun oxiumSession(
    target: String? = null,
    configPath: String? = null,
    serialOrAddr: String? = null,
    reportDir: String? = null,
    block: OxiumSession.() -> Unit,
) {
    Oxium.connect(target, configPath, serialOrAddr, reportDir).use(block)
}

inline fun NetMock.stub(
    method: String,
    urlPath: String,
    block: NetMock.StubBuilder.() -> Unit,
): StubHandle = stub(method, urlPath).apply(block).register()

inline fun NetMock.sequence(
    method: String,
    urlPath: String,
    block: NetMock.SequenceBuilder.() -> Unit,
): StubHandle = sequence(method, urlPath).apply(block).register()

fun expect(element: ElementHandle): OxiumAssertions.ElementAssertion = OxiumAssertions.expect(element)
fun expect(stub: StubHandle): OxiumAssertions.StubAssertion = OxiumAssertions.expect(stub)
fun expect(net: NetMock): OxiumAssertions.NetworkAssertion = OxiumAssertions.expect(net)

fun NetMock.StubBuilder.json(body: Map<String, Any?>): NetMock.StubBuilder = jsonBody(body)

fun NetMock.SequenceBuilder.respond(status: Int, json: Map<String, Any?>? = null): NetMock.SequenceBuilder =
    thenRespond(status, json)

fun NetMock.wsChannel(urlPath: String, host: String? = null, block: NetMock.WsChannel.() -> Unit = {}): NetMock.WsChannel =
    ws(urlPath, host).apply(block)
