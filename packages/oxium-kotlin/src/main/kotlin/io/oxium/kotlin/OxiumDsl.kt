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
inline fun <R> oxiumSession(
    target: String? = null,
    configPath: String? = null,
    serialOrAddr: String? = null,
    reportDir: String? = null,
    block: OxiumSession.() -> R,
): R = Oxium.connect(target, configPath, serialOrAddr, reportDir).use(block)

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

/**
 * Driving states supported by Android Automotive OS (AAOS) `cmd car_service`.
 */
enum class DrivingState(val wireValue: String) {
    PARKED("parked"),
    IDLING("idling"),
    DRIVE("drive"),
    MOVING("moving"),
    REVERSE("reverse"),
}

/**
 * Scopes UI captures and atomic input actions inside [block] to a specific AAOS / multi-display
 * [displayId], restoring the previously active display when [block] finishes.
 */
inline fun <R> AppDriver.onDisplay(displayId: Int, block: AppDriver.() -> R): R {
    val previous = getActiveDisplay()
    setActiveDisplay(displayId)
    return try {
        block()
    } finally {
        setActiveDisplay(previous)
    }
}

/** Emulates an AAOS driving state (`parked`, `idling`, `drive`, `moving`, `reverse`). */
fun AppDriver.setDrivingState(state: DrivingState) = emulateDrivingState(state.wireValue)

/** Injects rotary controller clicks via `cmd car_service inject-rotary`. */
fun AppDriver.carRotary(clockwise: Boolean, steps: Int = 1) = injectCarRotary(clockwise, steps)

/** Returns the JSON array of distraction-optimized activities for [packageName] on AAOS. */
fun AppDriver.distractionOptimizedActivitiesJson(packageName: String? = null): String =
    getDistractionOptimizedActivitiesJson(packageName)

/** Injects a rotary scroll action (`AXIS_SCROLL`: `delta > 0` up, `delta < 0` down). */
fun AppDriver.rotaryScroll(delta: Int, timeoutMs: Long = 0L): String =
    nativeSession().actJson(
        """{"kind":"test_id","value":"__rotary_scroll__"}""",
        """{"op":"rotary_scroll","delta":$delta}""",
        timeoutMs,
    )
