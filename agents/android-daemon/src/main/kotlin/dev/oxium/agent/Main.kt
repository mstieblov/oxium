package dev.oxium.agent

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.AccessibilityServiceInfo
import android.app.UiAutomation
import android.graphics.Bitmap
import android.graphics.Point
import android.graphics.Rect
import android.net.LocalServerSocket
import android.net.LocalSocket
import android.os.Build
import android.os.Bundle
import android.os.HandlerThread
import android.os.Looper
import android.os.SystemClock
import android.view.Display
import android.view.InputDevice
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityWindowInfo
import org.json.JSONArray
import org.json.JSONObject
import java.io.BufferedReader
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.InputStreamReader
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.StandardCharsets
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import java.util.regex.Pattern
import kotlin.math.hypot

/**
 * Oxium Android Shell-Privilege Micro-Daemon (`UID 2000` via `app_process`).
 *
 * Launched directly over ADB without installing or resigning any APK:
 *   `CLASSPATH=/data/local/tmp/oxium-agent-<sha256>.dex app_process / dev.oxium.agent.Main --socket oxium_agent`
 *
 * Speaks Oxium's 16-byte Little-Endian `FrameHeader` (0x4F58 "OX"), LZ4 size-prepended framing,
 * and 48-byte `FlatUiNode` ("OXUI") binary wire protocol directly over a persistent Unix abstract socket.
 */
object Main {
    private const val OXIUM_MAGIC: Short = 0x4F58
    private const val PROTOCOL_VERSION: Byte = 1
    private const val MAX_FRAME_PAYLOAD_BYTES: Int = 16 * 1024 * 1024

    private const val FLAG_RESPONSE: Int = 1 shl 0
    private const val FLAG_ERROR: Int = 1 shl 1
    private const val FLAG_STREAM_EVENT: Int = 1 shl 2
    private const val FLAG_LZ4_COMPRESSED: Int = 1 shl 3

    private const val OP_PING: Short = 0x0001
    private const val OP_DEVICE_INFO: Short = 0x0002
    private const val OP_CAPTURE_ARENA: Short = 0x0010
    private const val OP_CAPTURE_SCREENSHOT: Short = 0x0011
    private const val OP_EXECUTE_ACTION: Short = 0x0020
    private const val OP_GLOBAL_ACTION: Short = 0x0021
    private const val OP_CLEAR_CACHE: Short = 0x0022
    private const val OP_FIND_FOCUS: Short = 0x0023
    private const val OP_SET_SERVICE_CONFIG: Short = 0x0024
    private const val OP_WAIT_FOR_IDLE: Short = 0x0025
    private const val OP_SET_ROTATION: Short = 0x0026
    private const val OP_FRAME_STATS: Short = 0x0027
    private const val OP_EXECUTE_AND_WAIT_EVENT: Short = 0x0028
    private const val OP_LIST_DISPLAYS: Short = 0x0029
    private const val OP_SET_CLIPBOARD: Short = 0x002E
    private const val OP_GET_CLIPBOARD: Short = 0x002F
    private const val OP_SET_RECORD_MODE: Short = 0x0030
    private const val OP_EVENT_TOUCH_CAPTURED: Short = 0x0100
    private const val OP_EVENT_ACCESSIBILITY: Short = 0x0103

    private const val NONE_IDX: Int = -1 // 0xFFFF_FFFF unsigned u32

    private val recordMode = AtomicBoolean(false)
    private val streamA11yEvents = AtomicBoolean(false)
    private val injectWaitForAnimations = ThreadLocal.withInitial { false }
    private val injectDisplayId = ThreadLocal<Int?>()
    private val lastEvdevTouchMs = AtomicLong(0L)
    private val activeOutputs = CopyOnWriteArrayList<DataOutputStream>()
    private val daemonEpochMs: Long = SystemClock.uptimeMillis()
    @Volatile private var evdevProcess: Process? = null
    @Volatile private var cachedPreTouchSnap: LiveSnapshot? = null

    private data class TouchAxisRange(
        val minX: Int,
        val maxX: Int,
        val initX: Int,
        val minY: Int,
        val maxY: Int,
        val initY: Int
    )

    private data class CapturedNode(
        val idx: Int,
        val parentIdx: Int,
        val flags: Int,
        val role: Short,
        val layer: Int,
        val bounds: Rect,
        val testId: String?,
        val label: String?,
        val text: String?,
        val placeholder: String?,
        val className: String?,
        val liveRef: AccessibilityNodeInfo?
    ) {
        val isVisible: Boolean get() = (flags and 1) != 0 && bounds.width() > 0 && bounds.height() > 0
        val isEnabled: Boolean get() = (flags and 2) != 0
        val isClickable: Boolean get() = (flags and 4) != 0
        val isScrollable: Boolean get() = (flags and 8) != 0
        val isFocused: Boolean get() = (flags and 16) != 0
        val isChecked: Boolean get() = (flags and 32) != 0
        val isEditable: Boolean get() = (flags and 64) != 0
    }

    private data class LiveSnapshot(
        val screenWidth: Int,
        val screenHeight: Int,
        val activePackage: String?,
        val nodes: List<CapturedNode>,
        val wireBytes: ByteArray,
        val structuralHash: Long
    )

    @JvmStatic
    fun main(args: Array<String>) {
        var socketName = "oxium_agent"
        var coexistingServices = true
        var i = 0
        while (i < args.size) {
            when {
                args[i] == "--socket" && i + 1 < args.size -> {
                    socketName = args[i + 1]
                    i += 2
                }
                args[i] == "--exclusive-a11y" -> {
                    coexistingServices = false
                    i++
                }
                else -> i++
            }
        }

        if (Looper.myLooper() == null) {
            Looper.prepareMainLooper()
        }

        val handlerThread = HandlerThread("OxiumUiAutomationThread").apply { start() }
        val uiAutomation = connectShellUiAutomation(handlerThread.looper, coexistingServices)
        installLiveRecorderListener(uiAutomation)

        val server = LocalServerSocket(socketName)
        while (true) {
            val client = server.accept()
            Thread { handleClient(client, uiAutomation) }.apply {
                isDaemon = true
                start()
            }
        }
    }

    /**
     * Binds hidden Android `UiAutomationConnection` directly under `shell` (`UID 2000`),
     * matching Android's `uiautomator` / `scrcpy` pattern across API 28–36+.
     * Includes constructor and `connect` signature fallbacks for forward AOSP compatibility.
     */
    private fun connectShellUiAutomation(looper: Looper, coexisting: Boolean): UiAutomation {
        val connClass = Class.forName("android.app.UiAutomationConnection")
        val iConnClass = Class.forName("android.app.IUiAutomationConnection")
        val connCtor = connClass.getDeclaredConstructor().apply { isAccessible = true }
        val connInstance = connCtor.newInstance()

        val uiAuto: UiAutomation = try {
            val ctor = UiAutomation::class.java
                .getDeclaredConstructor(Looper::class.java, iConnClass)
                .apply { isAccessible = true }
            ctor.newInstance(looper, connInstance)
        } catch (_: NoSuchMethodException) {
            val handlerClass = android.os.Handler::class.java
            val ctor = UiAutomation::class.java
                .getDeclaredConstructor(handlerClass, iConnClass)
                .apply { isAccessible = true }
            ctor.newInstance(android.os.Handler(looper), connInstance)
        }

        val connectFlags = if (coexisting) UiAutomation.FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES else 0
        var lastErr: Throwable? = null
        for (attempt in 1..8) {
            try {
                try {
                    val connectWithFlags = UiAutomation::class.java
                        .getDeclaredMethod("connect", Int::class.javaPrimitiveType)
                        .apply { isAccessible = true }
                    connectWithFlags.invoke(uiAuto, connectFlags)
                } catch (_: NoSuchMethodException) {
                    val connectNoArgs = UiAutomation::class.java
                        .getDeclaredMethod("connect")
                        .apply { isAccessible = true }
                    connectNoArgs.invoke(uiAuto)
                }
                lastErr = null
                break
            } catch (t: Throwable) {
                // AccessibilityManagerService may take ~150-300ms to process Binder death of a previous UiAutomation session
                lastErr = t
                Thread.sleep(150L)
            }
        }
        if (lastErr != null) throw lastErr

        uiAuto.serviceInfo = uiAuto.serviceInfo?.apply {
            eventTypes = AccessibilityEvent.TYPES_ALL_MASK
            flags = flags or
                AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS or
                AccessibilityServiceInfo.FLAG_REPORT_VIEW_IDS or
                AccessibilityServiceInfo.FLAG_INCLUDE_NOT_IMPORTANT_VIEWS
        }
        return uiAuto
    }

    /**
     * Enables or disables live recording (`AccessibilityEvent` + kernel `/dev/input/event*` `getevent` stream).
     */
    @Synchronized
    private fun setRecordMode(uiAuto: UiAutomation, enabled: Boolean) {
        val wasEnabled = recordMode.getAndSet(enabled)
        if (enabled && !wasEnabled) {
            cachedPreTouchSnap = try {
                captureLiveSnapshot(uiAuto, retainRefs = false)
            } catch (_: Throwable) {
                null
            }
            startEvdevTouchRecorder(uiAuto)
        } else if (!enabled) {
            stopEvdevTouchRecorder()
            cachedPreTouchSnap = null
        }
    }

    private fun stopEvdevTouchRecorder() {
        val proc = evdevProcess
        evdevProcess = null
        try {
            proc?.destroy()
        } catch (_: Throwable) {
        }
    }

    private fun discoverTouchAxisRanges(): Map<String, TouchAxisRange> {
        val ranges = HashMap<String, TouchAxisRange>()
        try {
            val proc = ProcessBuilder("getevent", "-lp").redirectErrorStream(true).start()
            val lines = proc.inputStream.bufferedReader(StandardCharsets.UTF_8).readLines()
            proc.waitFor()

            var curDev: String? = null
            var minX = 0
            var maxX = 0
            var initX = 0
            var minY = 0
            var maxY = 0
            var initY = 0
            var hasX = false
            var hasY = false

            fun commitCurrent() {
                val dev = curDev
                if (dev != null && hasX && hasY && maxX > minX && maxY > minY) {
                    ranges[dev] = TouchAxisRange(minX, maxX, initX, minY, maxY, initY)
                }
            }

            val rangeRegex = Pattern.compile("value\\s+(-?\\d+),\\s+min\\s+(-?\\d+),\\s+max\\s+(-?\\d+)")
            for (line in lines) {
                val trimmed = line.trim()
                if (trimmed.startsWith("add device ")) {
                    commitCurrent()
                    curDev = trimmed.substringAfter(": ", "").trim().takeIf { it.isNotEmpty() }
                    hasX = false
                    hasY = false
                } else if (curDev != null && (trimmed.startsWith("ABS_MT_POSITION_X") || (!hasX && trimmed.contains("ABS_X ")))) {
                    val m = rangeRegex.matcher(trimmed)
                    if (m.find()) {
                        initX = m.group(1)?.toIntOrNull() ?: 0
                        minX = m.group(2)?.toIntOrNull() ?: 0
                        maxX = m.group(3)?.toIntOrNull() ?: 0
                        hasX = true
                    }
                } else if (curDev != null && (trimmed.startsWith("ABS_MT_POSITION_Y") || (!hasY && trimmed.contains("ABS_Y ")))) {
                    val m = rangeRegex.matcher(trimmed)
                    if (m.find()) {
                        initY = m.group(1)?.toIntOrNull() ?: 0
                        minY = m.group(2)?.toIntOrNull() ?: 0
                        maxY = m.group(3)?.toIntOrNull() ?: 0
                        hasY = true
                    }
                }
            }
            commitCurrent()
        } catch (_: Throwable) {
        }
        return ranges
    }

    /**
     * Captures physical & emulator touchscreen gestures directly from `/dev/input/event*` via `getevent -l`
     * (accessible to `UID 2000` `shell` / `GID 1004` `input` on unrooted retail Android phones and emulators),
     * ensuring React Native `<Pressable>`, Jetpack Compose `Modifier.clickable`, Flutter, and WebView taps
     * are recorded even when views do not emit `AccessibilityEvent.TYPE_VIEW_CLICKED`.
     */
    private fun startEvdevTouchRecorder(uiAuto: UiAutomation) {
        stopEvdevTouchRecorder()
        val axisMap = discoverTouchAxisRanges()
        if (axisMap.isEmpty()) return

        val proc = try {
            ProcessBuilder("getevent", "-l").redirectErrorStream(true).start()
        } catch (_: Throwable) {
            return
        }
        evdevProcess = proc

        Thread {
            class DevTouchState(
                var curX: Int,
                var curY: Int,
                var active: Boolean = false,
                var downX: Int = 0,
                var downY: Int = 0,
                var downMs: Long = 0L,
                var sawXInTouch: Boolean = false,
                var sawYInTouch: Boolean = false,
                var sawDownPending: Boolean = false,
                var sawUpPending: Boolean = false,
                var preSnap: LiveSnapshot? = null
            )

            val states = HashMap<String, DevTouchState>()
            try {
                BufferedReader(InputStreamReader(proc.inputStream, StandardCharsets.UTF_8)).use { reader ->
                    while (recordMode.get()) {
                        val rawLine = reader.readLine() ?: break
                        val colonIdx = rawLine.indexOf(':')
                        if (colonIdx <= 0) continue
                        val dev = rawLine.substring(0, colonIdx).trim()
                        val parts = rawLine.substring(colonIdx + 1).trim().split(Regex("\\s+"))
                        if (parts.size < 3) continue

                        val evType = parts[0]
                        val evCode = parts[1]
                        val evVal = parts[2]

                        // Capture hardware remote / Wear OS keys & rotary wheel events without altering touchscreen EV_ABS handling.
                        if (evType == "EV_KEY" && evCode != "BTN_TOUCH") {
                            val mappedKey = mapEvdevKeyCode(evCode)
                            if (mappedKey != null && (evVal == "UP" || evVal == "00000000")) {
                                val actionJson = JSONObject()
                                    .put("op", "press_key")
                                    .put("key", mappedKey)
                                val selectorJson = JSONObject()
                                    .put("kind", "test_id")
                                    .put("value", "__device_key__")
                                emitRecordedTouchFrame(0, 0, actionJson, selectorJson)
                            }
                            continue
                        }
                        if (evType == "EV_REL" && evCode == "REL_WHEEL") {
                            val rawDelta = evVal.toLongOrNull(16)?.toInt() ?: 0
                            if (rawDelta != 0) {
                                val actionJson = JSONObject()
                                    .put("op", "rotary_scroll")
                                    .put("delta", rawDelta.coerceIn(-32768, 32767))
                                val selectorJson = JSONObject()
                                    .put("kind", "test_id")
                                    .put("value", "__rotary_scroll__")
                                emitRecordedTouchFrame(0, 0, actionJson, selectorJson)
                            }
                            continue
                        }

                        val range = axisMap[dev] ?: continue
                        val st = states.getOrPut(dev) { DevTouchState(curX = range.initX, curY = range.initY) }

                        when (evType) {
                            "EV_ABS" -> when (evCode) {
                                "ABS_MT_POSITION_X", "ABS_X" -> {
                                    evVal.toLongOrNull(16)?.toInt()?.let {
                                        st.curX = it
                                        if (st.active && !st.sawXInTouch) {
                                            st.downX = it
                                        }
                                        st.sawXInTouch = true
                                    }
                                }
                                "ABS_MT_POSITION_Y", "ABS_Y" -> {
                                    evVal.toLongOrNull(16)?.toInt()?.let {
                                        st.curY = it
                                        if (st.active && !st.sawYInTouch) {
                                            st.downY = it
                                        }
                                        st.sawYInTouch = true
                                    }
                                }
                                "ABS_MT_TRACKING_ID" -> {
                                    if (evVal.equals("ffffffff", ignoreCase = true)) {
                                        if (st.active) st.sawUpPending = true
                                    } else if (!st.active) {
                                        st.sawDownPending = true
                                    }
                                }
                            }
                            "EV_KEY" -> if (evCode == "BTN_TOUCH") {
                                if (evVal == "DOWN" || evVal == "00000001") {
                                    if (!st.active) st.sawDownPending = true
                                } else if (evVal == "UP" || evVal == "00000000") {
                                    if (st.active) st.sawUpPending = true
                                }
                            }
                            "EV_SYN" -> if (evCode == "SYN_REPORT") {
                                if (st.sawDownPending) {
                                    st.sawDownPending = false
                                    st.active = true
                                    st.downX = st.curX
                                    st.downY = st.curY
                                    st.downMs = SystemClock.uptimeMillis()
                                    st.preSnap = try {
                                        captureLiveSnapshot(uiAuto, retainRefs = false)
                                    } catch (_: Throwable) {
                                        cachedPreTouchSnap
                                    }
                                }
                                if (st.sawUpPending) {
                                    st.sawUpPending = false
                                    st.active = false
                                    st.sawXInTouch = false
                                    st.sawYInTouch = false
                                    val upMs = SystemClock.uptimeMillis()
                                    val snap = st.preSnap ?: cachedPreTouchSnap ?: try {
                                        captureLiveSnapshot(uiAuto, retainRefs = false)
                                    } catch (_: Throwable) {
                                        null
                                    }
                                    st.preSnap = null
                                    if (snap != null) {
                                        val downPx = scaleAxis(st.downX, range.minX, range.maxX, snap.screenWidth)
                                        val downPy = scaleAxis(st.downY, range.minY, range.maxY, snap.screenHeight)
                                        val upPx = scaleAxis(st.curX, range.minX, range.maxX, snap.screenWidth)
                                        val upPy = scaleAxis(st.curY, range.minY, range.maxY, snap.screenHeight)
                                        val hit = hitTestSnapshot(snap, downPx, downPy)
                                        // Ignore soft-keyboard (`layer == 3`) key taps — `TYPE_VIEW_TEXT_CHANGED` records typed text semantically!
                                        if (hit != null && hit.layer != 3) {
                                            lastEvdevTouchMs.set(upMs)
                                            val dx = upPx - downPx
                                            val dy = upPy - downPy
                                            val heldMs = (upMs - st.downMs).coerceAtLeast(10L)
                                            val actionJson = when {
                                                hypot(dx.toDouble(), dy.toDouble()) >= 48.0 ->
                                                    JSONObject()
                                                        .put("op", "swipe")
                                                        .put("dx", dx.coerceIn(-32768, 32767))
                                                        .put("dy", dy.coerceIn(-32768, 32767))
                                                        .put("duration_ms", heldMs.coerceIn(120L, 1500L))
                                                heldMs >= 500L ->
                                                    JSONObject()
                                                        .put("op", "long_press")
                                                        .put("duration_ms", heldMs.coerceIn(500L, 3000L))
                                                else -> JSONObject().put("op", "tap")
                                            }
                                            val selectorJson = synthesizeSelectorJson(
                                                snap = snap,
                                                testId = hit.testId,
                                                label = hit.label,
                                                text = if (roleSnakeName(hit.role) == "text_input") null else hit.text,
                                                placeholder = hit.placeholder,
                                                roleSnake = roleSnakeName(hit.role)
                                            )
                                            emitRecordedTouchFrame(downPx, downPy, actionJson, selectorJson)
                                            // Refresh pre-touch snapshot after UI reacts to the gesture
                                            Thread {
                                                try {
                                                    Thread.sleep(180L)
                                                    if (recordMode.get()) {
                                                        cachedPreTouchSnap = captureLiveSnapshot(uiAuto, retainRefs = false)
                                                    }
                                                } catch (_: Throwable) {
                                                }
                                            }.apply { isDaemon = true; start() }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            } catch (_: Throwable) {
            }
        }.apply {
            name = "OxiumEvdevRecorder"
            isDaemon = true
            start()
        }
    }

    private fun scaleAxis(raw: Int, minVal: Int, maxVal: Int, screenSpan: Int): Int {
        val span = (maxVal - minVal).coerceAtLeast(1)
        val scaled = ((raw - minVal).toLong() * screenSpan.toLong()) / span.toLong()
        return scaled.toInt().coerceIn(0, (screenSpan - 1).coerceAtLeast(0))
    }

    private fun hitTestSnapshot(snap: LiveSnapshot, x: Int, y: Int): CapturedNode? {
        fun nodeScore(n: CapturedNode): Int {
            if (n.testId == "android:id/content" || n.testId?.endsWith(":id/action_bar_root") == true) {
                return -1
            }
            val isInteractive = n.isClickable || n.isEditable ||
                n.role.toInt() == 3 || n.role.toInt() == 5 || n.role.toInt() == 8 || n.role.toInt() == 9
            val hasIdent = !n.testId.isNullOrEmpty() || !n.label.isNullOrEmpty() || !n.placeholder.isNullOrEmpty()
            val hasAnySemantics = hasIdent || !n.text.isNullOrEmpty()
            return when {
                isInteractive && hasIdent -> 4
                isInteractive && hasAnySemantics -> 3
                hasIdent && n.role.toInt() != 7 && n.bounds.width() * n.bounds.height() < (snap.screenWidth * snap.screenHeight / 2) -> 2
                hasAnySemantics && n.role.toInt() != 7 -> 1
                else -> 0
            }
        }

        var best: CapturedNode? = null
        var bestScore = -1
        var bestArea = Long.MAX_VALUE
        for (node in snap.nodes) {
            if (!node.isVisible) continue
            if (!node.bounds.contains(x, y)) continue
            val score = nodeScore(node)
            if (node.layer != 3 && score <= 0) continue
            val area = node.bounds.width().toLong() * node.bounds.height().toLong()
            val replace = if (best == null) {
                true
            } else if (node.layer != best.layer) {
                node.layer > best.layer
            } else if (score != bestScore) {
                score > bestScore
            } else {
                area <= bestArea
            }
            if (replace) {
                best = node
                bestScore = score
                bestArea = area
            }
        }
        var chosen = best ?: return null
        // If leaf decoration view has no semantic attributes, climb up to nearest ancestor WITH real semantic identity
        var hops = 0
        while (hops < 10 &&
            chosen.testId.isNullOrEmpty() &&
            chosen.label.isNullOrEmpty() &&
            chosen.text.isNullOrEmpty() &&
            chosen.placeholder.isNullOrEmpty() &&
            chosen.parentIdx != NONE_IDX
        ) {
            val parent = snap.nodes.getOrNull(chosen.parentIdx) ?: break
            chosen = parent
            if (!chosen.testId.isNullOrEmpty() || !chosen.label.isNullOrEmpty() || !chosen.placeholder.isNullOrEmpty()) {
                break
            }
            hops++
        }
        return chosen
    }

    private fun emitRecordedTouchFrame(x: Int, y: Int, actionJson: JSONObject, selectorJson: JSONObject) {
        val evJson = JSONObject()
            .put("mono_ms", (SystemClock.uptimeMillis() - daemonEpochMs).coerceAtLeast(0L))
            .put("x", x.coerceIn(-32768, 32767))
            .put("y", y.coerceIn(-32768, 32767))
            .put("action", actionJson)
            .put("selector", selectorJson)
            .put("post_landmark", JSONObject.NULL)

        val payload = evJson.toString().toByteArray(StandardCharsets.UTF_8)
        for (out in activeOutputs) {
            try {
                writeFrame(out, OP_EVENT_TOUCH_CAPTURED, 0, FLAG_STREAM_EVENT, payload)
            } catch (_: Throwable) {
            }
        }
    }

    /**
     * Streams live human interactions (`TYPE_VIEW_CLICKED`, `TYPE_VIEW_LONG_CLICKED`, `TYPE_VIEW_TEXT_CHANGED`)
     * as `OP_EVENT_TOUCH_CAPTURED` (`0x0100`) binary stream frames whenever `recordMode` is active.
     */
    private fun installLiveRecorderListener(uiAuto: UiAutomation) {
        uiAuto.setOnAccessibilityEventListener { event ->
            if (event == null) return@setOnAccessibilityEventListener
            if (streamA11yEvents.get()) {
                try {
                    val payload = encodeAccessibilityEventRecord(event).toString().toByteArray(StandardCharsets.UTF_8)
                    for (out in activeOutputs) {
                        try {
                            writeFrame(out, OP_EVENT_ACCESSIBILITY, 0, FLAG_STREAM_EVENT, payload)
                        } catch (_: Throwable) {
                        }
                    }
                } catch (_: Throwable) {
                }
            }
            if (!recordMode.get()) return@setOnAccessibilityEventListener
            val type = event.eventType
            if (type != AccessibilityEvent.TYPE_VIEW_CLICKED &&
                type != AccessibilityEvent.TYPE_VIEW_LONG_CLICKED &&
                type != AccessibilityEvent.TYPE_VIEW_TEXT_CHANGED
            ) {
                return@setOnAccessibilityEventListener
            }
            // Deduplicate click/long-click already captured at touch-up by `OxiumEvdevRecorder`
            if (type != AccessibilityEvent.TYPE_VIEW_TEXT_CHANGED &&
                SystemClock.uptimeMillis() - lastEvdevTouchMs.get() < 260L
            ) {
                return@setOnAccessibilityEventListener
            }

            try {
                val src = event.source ?: return@setOnAccessibilityEventListener
                val rect = Rect()
                src.getBoundsInScreen(rect)
                val cx = rect.centerX()
                val cy = rect.centerY()

                val snap = cachedPreTouchSnap ?: try {
                    captureLiveSnapshot(uiAuto, retainRefs = false)
                } catch (_: Throwable) {
                    null
                }
                val testId = extractNodeTestId(src)
                if (type != AccessibilityEvent.TYPE_VIEW_TEXT_CHANGED &&
                    (testId == "android:id/content" || testId?.endsWith(":id/action_bar_root") == true)
                ) {
                    return@setOnAccessibilityEventListener
                }
                val label = src.contentDescription?.toString()?.takeIf { it.isNotEmpty() }
                val text = src.text?.toString()?.takeIf { it.isNotEmpty() }
                val placeholder = if (Build.VERSION.SDK_INT >= 26) {
                    src.hintText?.toString()?.takeIf { it.isNotEmpty() }
                } else {
                    null
                }
                val roleName = roleSnakeName(classifyRole(src.className?.toString()))
                val ignoreCurrentText =
                    type == AccessibilityEvent.TYPE_VIEW_TEXT_CHANGED || roleName == "text_input"
                val selectorJson = synthesizeSelectorJson(
                    snap = snap,
                    testId = testId,
                    label = label,
                    text = if (ignoreCurrentText) null else text,
                    placeholder = placeholder,
                    roleSnake = roleName
                )

                val actionJson = when (type) {
                    AccessibilityEvent.TYPE_VIEW_LONG_CLICKED ->
                        JSONObject().put("op", "long_press").put("duration_ms", 600)
                    AccessibilityEvent.TYPE_VIEW_TEXT_CHANGED ->
                        JSONObject()
                            .put("op", "type_text")
                            .put("text", event.text.joinToString("") { it.toString() })
                            .put("clear_first", true)
                    else -> JSONObject().put("op", "tap")
                }

                emitRecordedTouchFrame(cx, cy, actionJson, selectorJson)
                cachedPreTouchSnap = try {
                    captureLiveSnapshot(uiAuto, retainRefs = false)
                } catch (_: Throwable) {
                    cachedPreTouchSnap
                }
            } catch (_: Throwable) {
            }
        }
    }

    private fun handleClient(socket: LocalSocket, uiAuto: UiAutomation) {
        socket.use { sock ->
            val input = DataInputStream(sock.inputStream)
            val output = DataOutputStream(sock.outputStream)
            activeOutputs.add(output)
            val hdrBytes = ByteArray(16)

            try {
                while (true) {
                    input.readFully(hdrBytes)
                    val hdr = ByteBuffer.wrap(hdrBytes).order(ByteOrder.LITTLE_ENDIAN)
                    val magic = hdr.short
                    if (magic != OXIUM_MAGIC) break
                    val version = hdr.get()
                    if (version != PROTOCOL_VERSION) break
                    val frameFlags = hdr.get().toInt() and 0xFF
                    val reqId = hdr.int
                    val opcode = hdr.short
                    val _reserved = hdr.short
                    val payloadLen = hdr.int
                    if (payloadLen < 0 || payloadLen > MAX_FRAME_PAYLOAD_BYTES) break

                    val wirePayload = ByteArray(payloadLen)
                    if (payloadLen > 0) input.readFully(wirePayload)
                    val payload = if ((frameFlags and FLAG_LZ4_COMPRESSED) != 0) {
                        decompressLz4SizePrepended(wirePayload)
                    } else {
                        wirePayload
                    }

                    try {
                        val replyPayload: ByteArray = when (opcode) {
                            OP_PING -> "PONG".toByteArray(StandardCharsets.UTF_8)
                            OP_DEVICE_INFO -> buildDeviceInfoJson(uiAuto)
                            OP_CAPTURE_ARENA -> {
                                val displayId = if (payload.isNotEmpty()) {
                                    try {
                                        val obj = JSONObject(String(payload, StandardCharsets.UTF_8))
                                        if (obj.has("display_id") && !obj.isNull("display_id")) obj.getInt("display_id") else null
                                    } catch (_: Throwable) {
                                        null
                                    }
                                } else {
                                    null
                                }
                                captureLiveSnapshot(uiAuto, retainRefs = false, displayId = displayId).wireBytes
                            }
                            OP_CAPTURE_SCREENSHOT -> capturePngScreenshot(uiAuto, payload)
                            OP_EXECUTE_ACTION -> try {
                                executeAtomicActionJson(uiAuto, payload)
                            } finally {
                                injectDisplayId.remove()
                                injectWaitForAnimations.remove()
                            }
                            OP_GLOBAL_ACTION -> executeGlobalActionRpc(uiAuto, payload)
                            OP_CLEAR_CACHE -> executeClearCacheRpc(uiAuto)
                            OP_FIND_FOCUS -> executeFindFocusRpc(uiAuto, payload)
                            OP_SET_SERVICE_CONFIG -> executeSetServiceConfigRpc(uiAuto, payload)
                            OP_WAIT_FOR_IDLE -> executeWaitForIdleRpc(uiAuto, payload)
                            OP_SET_ROTATION -> executeSetRotationRpc(uiAuto, payload)
                            OP_FRAME_STATS -> executeFrameStatsRpc(uiAuto, payload)
                            OP_EXECUTE_AND_WAIT_EVENT -> executeAndWaitEventRpc(uiAuto, payload)
                            OP_LIST_DISPLAYS -> executeListDisplaysRpc(uiAuto)
                            OP_SET_CLIPBOARD -> executeSetClipboardRpc(payload)
                            OP_GET_CLIPBOARD -> executeGetClipboardRpc()
                            OP_SET_RECORD_MODE -> {
                                val enabled = payload.isNotEmpty() && payload[0].toInt() != 0
                                setRecordMode(uiAuto, enabled)
                                byteArrayOf(if (enabled) 1 else 0)
                            }
                            else -> throw IllegalArgumentException("Unsupported opcode: $opcode")
                        }
                        writeFrame(output, opcode, reqId, FLAG_RESPONSE, replyPayload)
                    } catch (t: Throwable) {
                        val err = (t.message ?: "daemon exception").toByteArray(StandardCharsets.UTF_8)
                        writeFrame(output, opcode, reqId, FLAG_RESPONSE or FLAG_ERROR, err)
                    }
                }
            } catch (_: java.io.EOFException) {
                // Clean client disconnect — keep daemon alive for subsequent sessions.
            } catch (_: java.io.IOException) {
                // Socket reset / peer closed — keep daemon alive for subsequent sessions.
            } finally {
                activeOutputs.remove(output)
                if (activeOutputs.isEmpty()) {
                    setRecordMode(uiAuto, false)
                    streamA11yEvents.set(false)
                }
            }
        }
    }

    private fun writeFrame(
        out: DataOutputStream,
        opcode: Short,
        reqId: Int,
        flags: Int,
        payload: ByteArray
    ) {
        val hdr = ByteBuffer.allocate(16).order(ByteOrder.LITTLE_ENDIAN)
        hdr.putShort(OXIUM_MAGIC)
        hdr.put(PROTOCOL_VERSION)
        hdr.put(flags.toByte())
        hdr.putInt(reqId)
        hdr.putShort(opcode)
        hdr.putShort(0)
        hdr.putInt(payload.size)
        synchronized(out) {
            out.write(hdr.array())
            if (payload.isNotEmpty()) out.write(payload)
            out.flush()
        }
    }

    /**
     * Decodes `lz4_flex::compress_prepend_size` frames (4-byte LE uncompressed length + raw LZ4 tokens).
     */
    private fun decompressLz4SizePrepended(src: ByteArray): ByteArray {
        require(src.size >= 4) { "truncated LZ4 size header" }
        val uncompressedLen = ByteBuffer.wrap(src, 0, 4).order(ByteOrder.LITTLE_ENDIAN).int
        require(uncompressedLen in 0..MAX_FRAME_PAYLOAD_BYTES) {
            "LZ4 uncompressed size $uncompressedLen exceeds safety limit"
        }
        val dst = ByteArray(uncompressedLen)
        var s = 4
        var d = 0
        while (s < src.size && d < uncompressedLen) {
            val token = src[s++].toInt() and 0xFF
            var literalLen = token ushr 4
            if (literalLen == 15) {
                while (s < src.size) {
                    val extra = src[s++].toInt() and 0xFF
                    literalLen += extra
                    if (extra != 255) break
                }
            }
            System.arraycopy(src, s, dst, d, literalLen)
            s += literalLen
            d += literalLen
            if (s >= src.size || d >= uncompressedLen) break

            val offset = (src[s].toInt() and 0xFF) or ((src[s + 1].toInt() and 0xFF) shl 8)
            s += 2
            require(offset > 0 && offset <= d) { "corrupt LZ4 match offset $offset" }

            var matchLen = (token and 0x0F) + 4
            if (matchLen == 19) {
                while (s < src.size) {
                    val extra = src[s++].toInt() and 0xFF
                    matchLen += extra
                    if (extra != 255) break
                }
            }
            var matchPos = d - offset
            repeat(matchLen) {
                dst[d++] = dst[matchPos++]
            }
        }
        return dst
    }

    private fun resolveDisplaySize(uiAuto: UiAutomation, displayId: Int? = null): Point {
        val targetId = if (displayId != null && displayId >= 0) displayId else Display.DEFAULT_DISPLAY
        try {
            val dmGlobalClass = Class.forName("android.hardware.display.DisplayManagerGlobal")
            val instance = dmGlobalClass.getDeclaredMethod("getInstance").invoke(null)
            // Prefer DisplayInfo (`logicalWidth` / `logicalHeight`) on API 31+ to avoid deprecated Display.getRealSize
            try {
                val displayInfo = dmGlobalClass
                    .getDeclaredMethod("getDisplayInfo", Int::class.javaPrimitiveType)
                    .invoke(instance, targetId)
                if (displayInfo != null) {
                    val infoClass = displayInfo.javaClass
                    val w = infoClass.getField("logicalWidth").getInt(displayInfo)
                    val h = infoClass.getField("logicalHeight").getInt(displayInfo)
                    if (w > 0 && h > 0) return Point(w, h)
                }
            } catch (_: Throwable) {
            }
            val realDisplay = dmGlobalClass
                .getDeclaredMethod("getRealDisplay", Int::class.javaPrimitiveType)
                .invoke(instance, targetId) as? Display
            if (realDisplay != null) {
                val pt = Point()
                @Suppress("DEPRECATION")
                realDisplay.getRealSize(pt)
                if (pt.x > 0 && pt.y > 0) return pt
            }
        } catch (_: Throwable) {
        }

        val fallbackWins: List<AccessibilityWindowInfo> =
            if (displayId != null && displayId >= 0 && Build.VERSION.SDK_INT >= 30) {
                uiAuto.windowsOnAllDisplays.get(displayId) ?: emptyList()
            } else {
                uiAuto.windows
            }
        var maxW = 0
        var maxH = 0
        for (win in fallbackWins) {
            val b = Rect()
            win.getBoundsInScreen(b)
            if (b.right > maxW) maxW = b.right
            if (b.bottom > maxH) maxH = b.bottom
        }
        return if (maxW > 0 && maxH > 0) Point(maxW, maxH) else Point(1080, 2400)
    }

    private fun detectAutomotiveFormFactor(): Boolean {
        return try {
            val sysProps = Class.forName("android.os.SystemProperties")
            val get = sysProps.getMethod("get", String::class.java, String::class.java)
            val characteristics = (get.invoke(null, "ro.build.characteristics", "") as? String) ?: ""
            characteristics.split(',').any { it.trim().equals("automotive", ignoreCase = true) }
        } catch (_: Throwable) {
            false
        }
    }

    private fun buildDeviceInfoJson(uiAuto: UiAutomation): ByteArray {
        val sdk = Build.VERSION.SDK_INT
        val model = Build.MODEL.replace("\"", "")
        val size = resolveDisplaySize(uiAuto)
        val obj = JSONObject()
            .put("platform", "android")
            .put("device_id", model)
            .put("os_version", "API $sdk")
            .put("screen_width", size.x)
            .put("screen_height", size.y)
            .put("agent_version", "0.3.0")
        if (detectAutomotiveFormFactor()) {
            obj.put("form_factor", "automotive")
        }
        return obj.toString().toByteArray(StandardCharsets.UTF_8)
    }

    private fun extractNodeTestId(node: AccessibilityNodeInfo): String? {
        node.viewIdResourceName?.takeIf { it.isNotEmpty() }?.let { return it }
        // Jetpack Compose semantics `Modifier.testTag(...)` fallback when `testTagsAsResourceId` is not set
        val extras = node.extras
        for (key in arrayOf("androidx.compose.ui.semantics.testTag", "testTag", "testID")) {
            val v = extras?.getCharSequence(key)?.toString() ?: extras?.getString(key)
            if (!v.isNullOrEmpty()) return v
        }
        return null
    }

    private fun classifyRole(clsName: String?): Short = when {
        clsName == null -> 0
        clsName.contains("EditText") -> 5
        clsName.contains("Button") -> 3
        clsName.contains("Switch") || clsName.contains("ToggleButton") -> 8
        clsName.contains("CheckBox") || clsName.contains("RadioButton") -> 9
        clsName.contains("ScrollView") || clsName.contains("RecyclerView") || clsName.contains("ViewPager") -> 7
        clsName.contains("ListView") -> 10
        clsName.contains("ImageView") -> 6
        clsName.contains("Dialog") -> 12
        clsName.contains("TextView") -> 4
        else -> 2
    }

    private fun roleSnakeName(role: Short): String = when (role.toInt()) {
        1 -> "window"
        2 -> "view"
        3 -> "button"
        4 -> "text"
        5 -> "text_input"
        6 -> "image"
        7 -> "scroll_view"
        8 -> "switch"
        9 -> "checkbox"
        10 -> "list"
        11 -> "list_item"
        12 -> "dialog"
        13 -> "alert"
        14 -> "keyboard"
        else -> "unknown"
    }

    /**
     * Captures all interactive windows (`AccessibilityWindowInfo` + `AccessibilityNodeInfo`)
     * into both an in-memory `CapturedNode` list (for `OP_EXECUTE_ACTION`) and Oxium's 48-byte `OXUI` wire arena.
     */
    private fun captureLiveSnapshot(uiAuto: UiAutomation, retainRefs: Boolean, displayId: Int? = null): LiveSnapshot {
        val displaySize = resolveDisplaySize(uiAuto, displayId)
        val stringMap = HashMap<String, Int>()
        val endOffsets = ArrayList<Int>()
        val strBytes = ByteArrayOutputStream(8192)

        fun intern(value: CharSequence?): Int {
            val s = value?.toString() ?: return NONE_IDX
            if (s.isEmpty()) return NONE_IDX
            stringMap[s]?.let { return it }
            val utf8 = s.toByteArray(StandardCharsets.UTF_8)
            strBytes.write(utf8)
            val id = endOffsets.size
            endOffsets.add(strBytes.size())
            stringMap[s] = id
            return id
        }

        val nodeBuffers = ArrayList<ByteBuffer>(256)
        val capturedNodes = ArrayList<CapturedNode>(256)
        val windows: List<AccessibilityWindowInfo> = if (displayId != null && Build.VERSION.SDK_INT >= 30) {
            uiAuto.windowsOnAllDisplays.get(displayId) ?: emptyList()
        } else {
            uiAuto.windows
        }
        var activePkgName: String? = null
        var activePkgId = NONE_IDX
        var hash = -3750763034362895579L // 64-bit FNV-1a offset basis

        fun mixHash(v: Long) {
            hash = (hash xor v) * 1099511628211L
        }

        fun traverse(node: AccessibilityNodeInfo, parentIdx: Int, layer: Int, depth: Int): Int {
            if (depth > 96 || nodeBuffers.size >= 16384) return NONE_IDX
            val myIdx = nodeBuffers.size
            val nodeBuf = ByteBuffer.allocate(48).order(ByteOrder.LITTLE_ENDIAN)
            nodeBuffers.add(nodeBuf)

            val rect = Rect()
            node.getBoundsInScreen(rect)

            var bitFlags = 0
            if (node.isVisibleToUser) bitFlags = bitFlags or (1 shl 0)
            if (node.isEnabled) bitFlags = bitFlags or (1 shl 1)
            if (node.isClickable) bitFlags = bitFlags or (1 shl 2)
            if (node.isScrollable) bitFlags = bitFlags or (1 shl 3)
            if (node.isFocused) bitFlags = bitFlags or (1 shl 4)
            if (node.isChecked) bitFlags = bitFlags or (1 shl 5)
            if (node.isEditable) bitFlags = bitFlags or (1 shl 6)

            val clsName = node.className?.toString()
            val role = classifyRole(clsName)
            val testId = extractNodeTestId(node)
            val label = node.contentDescription?.toString()
            val text = node.text?.toString()
            val hint = if (Build.VERSION.SDK_INT >= 26) node.hintText?.toString() else null
            val rangeInfo = node.rangeInfo
            val stateDesc = if (Build.VERSION.SDK_INT >= 30) node.stateDescription?.toString() else null

            val isProgressWidget = clsName != null && (
                clsName.contains("ProgressBar") || clsName.contains("CircularProgressIndicator")
            )
            val isIncompleteProgress = isProgressWidget && (rangeInfo == null || rangeInfo.current < rangeInfo.max)
            val isBusyDesc = stateDesc != null && (
                stateDesc.contains("loading", ignoreCase = true) ||
                    stateDesc.contains("busy", ignoreCase = true)
            )
            if (isIncompleteProgress || isBusyDesc) {
                bitFlags = bitFlags or (1 shl 8) // BUSY_LOADING
            }
            if (clsName != null && clsName.contains("WebView")) {
                bitFlags = bitFlags or (1 shl 9) // WEB_CONTENT
            }

            capturedNodes.add(
                CapturedNode(
                    idx = myIdx,
                    parentIdx = parentIdx,
                    flags = bitFlags,
                    role = role,
                    layer = layer,
                    bounds = rect,
                    testId = testId,
                    label = label,
                    text = text,
                    placeholder = hint,
                    className = clsName,
                    liveRef = if (retainRefs) node else null
                )
            )

            val isPassiveSystemChrome = layer == 2 &&
                role.toInt() != 12 && role.toInt() != 13 &&
                (bitFlags and (1 shl 4)) == 0 &&
                (testId?.startsWith("com.android.systemui") == true || node.packageName?.toString() == "com.android.systemui")
            if ((bitFlags and 1) != 0 && rect.width() > 0 && rect.height() > 0 && !isPassiveSystemChrome) {
                mixHash(role.toLong())
                mixHash(layer.toLong())
                mixHash(bitFlags.toLong())
                mixHash(rect.left.toLong())
                mixHash(rect.top.toLong())
                mixHash(rect.width().toLong())
                mixHash(rect.height().toLong())
                if (testId != null) mixHash(testId.hashCode().toLong())
                if (label != null) mixHash(label.hashCode().toLong())
                if (text != null) mixHash(text.hashCode().toLong())
                if (rangeInfo != null) {
                    mixHash(rangeInfo.type.toLong())
                    mixHash(java.lang.Float.floatToRawIntBits(rangeInfo.current).toLong())
                    mixHash(java.lang.Float.floatToRawIntBits(rangeInfo.max).toLong())
                }
                if (stateDesc != null) mixHash(stateDesc.hashCode().toLong())
            }

            var firstChild = NONE_IDX
            var prevChildBuf: ByteBuffer? = null
            for (c in 0 until node.childCount) {
                val child = node.getChild(c) ?: continue
                val childIdx = traverse(child, myIdx, layer, depth + 1)
                if (childIdx != NONE_IDX) {
                    if (firstChild == NONE_IDX) firstChild = childIdx
                    prevChildBuf?.putInt(8, childIdx)
                    prevChildBuf = nodeBuffers[childIdx]
                }
            }

            nodeBuf.putInt(0, parentIdx)
            nodeBuf.putInt(4, firstChild)
            nodeBuf.putInt(8, NONE_IDX)
            nodeBuf.putInt(12, bitFlags)
            nodeBuf.putShort(16, role)
            nodeBuf.put(18, layer.toByte())
            nodeBuf.put(19, 255.toByte())
            nodeBuf.putShort(20, rect.left.coerceIn(-32768, 32767).toShort())
            nodeBuf.putShort(22, rect.top.coerceIn(-32768, 32767).toShort())
            nodeBuf.putShort(24, rect.width().coerceIn(0, 32767).toShort())
            nodeBuf.putShort(26, rect.height().coerceIn(0, 32767).toShort())
            nodeBuf.putInt(28, intern(testId))
            nodeBuf.putInt(32, intern(label))
            nodeBuf.putInt(36, intern(text))
            nodeBuf.putInt(40, intern(hint))
            nodeBuf.putInt(44, intern(clsName))
            return myIdx
        }

        var capturedAppWindow = false
        var interactiveWinCount = 0
        for (win in windows) {
            val root = win.root ?: continue
            // Skip Android SystemUI status-bar / navigation-bar chrome while keeping runtime permission dialogs
            if (root.packageName?.toString() == "com.android.systemui") continue
            val layer = when (win.type) {
                AccessibilityWindowInfo.TYPE_INPUT_METHOD -> 3
                AccessibilityWindowInfo.TYPE_SYSTEM -> 2
                else -> 0
            }
            interactiveWinCount++
            val winBounds = Rect()
            win.getBoundsInScreen(winBounds)
            mixHash(layer.toLong())
            mixHash(winBounds.left.toLong())
            mixHash(winBounds.top.toLong())
            mixHash(winBounds.width().toLong())
            mixHash(winBounds.height().toLong())
            if (layer == 0) {
                capturedAppWindow = true
                if (activePkgId == NONE_IDX && root.packageName != null) {
                    activePkgName = root.packageName.toString()
                    activePkgId = intern(activePkgName)
                }
            }
            traverse(root, NONE_IDX, layer, 0)
        }
        mixHash(interactiveWinCount.toLong())
        if (!capturedAppWindow) {
            val fallbackRoot = try {
                uiAuto.rootInActiveWindow
            } catch (_: Throwable) {
                null
            }
            if (fallbackRoot != null) {
                if (activePkgId == NONE_IDX && fallbackRoot.packageName != null) {
                    activePkgName = fallbackRoot.packageName.toString()
                    activePkgId = intern(activePkgName)
                }
                traverse(fallbackRoot, NONE_IDX, 0, 0)
            }
        }

        val totalSize = 32 + (nodeBuffers.size * 48) + (endOffsets.size * 4) + strBytes.size()
        val out = ByteBuffer.allocate(totalSize).order(ByteOrder.LITTLE_ENDIAN)
        out.put("OXUI".toByteArray(StandardCharsets.US_ASCII))
        out.putLong((SystemClock.uptimeMillis() - daemonEpochMs).coerceAtLeast(0L))
        out.putShort(displaySize.x.coerceIn(1, 32767).toShort())
        out.putShort(displaySize.y.coerceIn(1, 32767).toShort())
        out.putInt(activePkgId)
        out.putInt(nodeBuffers.size)
        out.putInt(endOffsets.size)
        out.putInt(strBytes.size())
        for (n in nodeBuffers) out.put(n.array())
        for (off in endOffsets) out.putInt(off)
        out.put(strBytes.toByteArray())

        return LiveSnapshot(
            screenWidth = displaySize.x,
            screenHeight = displaySize.y,
            activePackage = activePkgName,
            nodes = capturedNodes,
            wireBytes = out.array(),
            structuralHash = hash
        )
    }

    /**
     * Executes an atomic `ActionRequest` (`OP_EXECUTE_ACTION`) with Two-Tier Hybrid quiescence:
     * Tier 1 (structural hash, window bounds, occlusion hit-test, bounded busy soft-wait) +
     * Tier 2 (bookended in-memory `16x16` Target-ROI quantized luma check with bounded degradation).
     */
    private fun executeAtomicActionJson(uiAuto: UiAutomation, payload: ByteArray): ByteArray {
        val req = JSONObject(String(payload, StandardCharsets.UTF_8))
        val selectorObj = req.getJSONObject("selector")
        val actionObj = req.getJSONObject("action")
        val timeoutMs = req.optLong("timeout_ms", 5000L).coerceAtLeast(50L)
        val requiredStable = req.optInt("quiescence_frames", 3).coerceAtLeast(1)
        val quiescenceMode = req.optString("quiescence_mode", "hybrid")
        val visualCapMs = req.optLong("visual_settle_cap_ms", 500L).coerceAtLeast(0L)
        val waitForAnimations = req.optBoolean("wait_for_animations", false)
        val targetDisplayId: Int? = if (req.has("display_id") && !req.isNull("display_id")) {
            req.optInt("display_id", -1).takeIf { it >= 0 }
        } else {
            null
        }
        injectWaitForAnimations.set(waitForAnimations)
        injectDisplayId.set(targetDisplayId)
        val busyCapMs = minOf(visualCapMs, timeoutMs / 3L, 600L)

        val op = actionObj.getString("op")
        val enforceOcclusion = op == "tap" || op == "double_tap" || op == "long_press" || op == "swipe" || op == "type_text"
        val startedMs = SystemClock.uptimeMillis()

        var stableStreak = 0
        var prevHash: Long? = null
        var prevBounds: Rect? = null
        var lastMismatchReason: String? = null
        var swipesPerformed = 0
        var dpadStepsPerformed = 0
        var busyWaitStartedMs: Long? = null
        var roiSamplePrev: IntArray? = null
        var roiSamplePrevMs = 0L

        while (true) {
            val snap = captureLiveSnapshot(uiAuto, retainRefs = true, displayId = targetDisplayId)
            val matches = resolveSelector(snap, selectorObj)

            if (op == "scroll_until_visible" && matches.isEmpty()) {
                val maxSwipes = actionObj.optInt("max_swipes", 5)
                if (swipesPerformed < maxSwipes) {
                    swipesPerformed++
                    val dx = actionObj.optInt("dx", 0).toFloat()
                    val defaultDy = -((snap.screenHeight * 0.45f).toInt().coerceAtMost(600))
                    val rawDy = if (actionObj.has("dy")) actionObj.optInt("dy", defaultDy) else defaultDy
                    val dy = if (rawDy == 0 && dx == 0f) defaultDy.toFloat() else rawDy.toFloat()
                    val duration = actionObj.optLong("duration_ms", 260L)
                    val cx = (snap.screenWidth / 2).toFloat()
                    val cy = (snap.screenHeight * 0.65f)
                    val marginX = (snap.screenWidth * 0.08f).coerceAtMost(40f)
                    val marginY = (snap.screenHeight * 0.08f).coerceAtMost(40f)
                    injectSwipe(
                        uiAuto,
                        cx,
                        cy,
                        (cx + dx).coerceIn(marginX, (snap.screenWidth - marginX).coerceAtLeast(marginX)),
                        (cy + dy).coerceIn(marginY, (snap.screenHeight - marginY).coerceAtLeast(marginY)),
                        duration
                    )
                    stableStreak = 0
                    prevHash = null
                    prevBounds = null
                    busyWaitStartedMs = null
                    roiSamplePrev = null
                    Thread.sleep(45L)
                    continue
                }
            }

            if (op == "focus_with_dpad") {
                val targetFocused = matches.any { snap.nodes[it].isFocused }
                if (!targetFocused) {
                    val maxSteps = actionObj.optInt("max_steps", 15)
                    val keyName = actionObj.optString("key", "dpad_down")
                    val keyCode = mapDeviceKeyCode(keyName)
                        ?: return buildActionResponseJson(
                            ok = false,
                            settledFrames = stableStreak,
                            elapsedMs = SystemClock.uptimeMillis() - startedMs,
                            bounds = null,
                            matchedText = null,
                            diagnostic = "unsupported device key '$keyName'",
                            visualSettled = null
                        )
                    if (dpadStepsPerformed < maxSteps) {
                        dpadStepsPerformed++
                        injectKeyPress(uiAuto, keyCode, 20L)
                        stableStreak = 0
                        prevHash = null
                        prevBounds = null
                        busyWaitStartedMs = null
                        roiSamplePrev = null
                        Thread.sleep(60L)
                        continue
                    }
                }
            }

            val eval = evaluateCandidate(snap, matches, actionObj)
            when {
                eval.satisfiedNoElement -> {
                    if (prevHash == snap.structuralHash) {
                        stableStreak++
                    } else {
                        stableStreak = 1
                        prevHash = snap.structuralHash
                        roiSamplePrev = null
                    }
                    val runTier2 = shouldRunTier2(quiescenceMode, op, isWebContent = false) && visualCapMs > 0L
                    val roi = if (runTier2) computeRoiBounds(null, snap.screenWidth, snap.screenHeight, false) else null
                    if (runTier2 && roi != null && stableStreak == (requiredStable - 1).coerceAtLeast(1) && roiSamplePrev == null) {
                        roiSamplePrev = sampleRoiLuma16x16(uiAuto, roi)
                        roiSamplePrevMs = SystemClock.uptimeMillis()
                    }
                    if (stableStreak >= requiredStable) {
                        val visualSettled: Boolean? = if (!runTier2) {
                            null
                        } else if (roi == null) {
                            false
                        } else {
                            val remainingMs = (timeoutMs - (SystemClock.uptimeMillis() - startedMs)).coerceAtLeast(0L)
                            val expectedHash = snap.structuralHash
                            val res = runTier2VisualSettle(uiAuto, roi, false, roiSamplePrev, roiSamplePrevMs, visualCapMs, remainingMs) {
                                captureLiveSnapshot(uiAuto, retainRefs = false).structuralHash == expectedHash
                            }
                            if (res == null) {
                                stableStreak = 0
                                prevHash = null
                                prevBounds = null
                                roiSamplePrev = null
                                continue
                            }
                            res
                        }
                        if (op == "press_back") {
                            val preHash = snap.structuralHash
                            uiAuto.performGlobalAction(AccessibilityService.GLOBAL_ACTION_BACK)
                            waitPostGestureSettle(uiAuto, preHash)
                        } else if (op == "press_key") {
                            val keyName = actionObj.optString("key", "")
                            val keyCode = mapDeviceKeyCode(keyName)
                                ?: return buildActionResponseJson(
                                    ok = false,
                                    settledFrames = stableStreak,
                                    elapsedMs = SystemClock.uptimeMillis() - startedMs,
                                    bounds = null,
                                    matchedText = null,
                                    diagnostic = "unsupported device key '$keyName'",
                                    visualSettled = visualSettled
                                )
                            val durationMs = if (actionObj.has("duration_ms") && !actionObj.isNull("duration_ms")) {
                                actionObj.optLong("duration_ms", 20L).coerceIn(10L, 5000L)
                            } else {
                                20L
                            }
                            val preHash = snap.structuralHash
                            injectKeyPress(uiAuto, keyCode, durationMs)
                            waitPostGestureSettle(uiAuto, preHash)
                        } else if (op == "rotary_scroll") {
                            val delta = actionObj.optInt("delta", 0)
                            val preHash = snap.structuralHash
                            injectRotaryScroll(uiAuto, delta.toFloat())
                            waitPostGestureSettle(uiAuto, preHash)
                        } else if (op == "hide_keyboard") {
                            if (hasVisibleImeWindow(uiAuto)) {
                                val preHash = snap.structuralHash
                                uiAuto.performGlobalAction(AccessibilityService.GLOBAL_ACTION_BACK)
                                waitPostGestureSettle(uiAuto, preHash)
                            }
                        } else if (op == "tap_at") {
                            val x = actionObj.optInt("x", 0).toFloat()
                            val y = actionObj.optInt("y", 0).toFloat()
                            val preHash = snap.structuralHash
                            injectTap(uiAuto, x, y)
                            waitPostGestureSettle(uiAuto, preHash)
                        } else if (op == "long_press_at") {
                            val x = actionObj.optInt("x", 0).toFloat()
                            val y = actionObj.optInt("y", 0).toFloat()
                            val duration = actionObj.optLong("duration_ms", 600L)
                            val preHash = snap.structuralHash
                            injectHold(uiAuto, x, y, duration)
                            waitPostGestureSettle(uiAuto, preHash)
                        } else if (op == "swipe_at") {
                            val x1 = actionObj.optInt("x1", 0).toFloat()
                            val y1 = actionObj.optInt("y1", 0).toFloat()
                            val x2 = actionObj.optInt("x2", 0).toFloat()
                            val y2 = actionObj.optInt("y2", 0).toFloat()
                            val duration = actionObj.optLong("duration_ms", 300L)
                            val preHash = snap.structuralHash
                            injectSwipe(uiAuto, x1, y1, x2, y2, duration)
                            waitPostGestureSettle(uiAuto, preHash)
                        } else if (op == "global_action") {
                            val actionName = actionObj.optString("action", "")
                            val preHash = snap.structuralHash
                            val ok = performNamedGlobalAction(uiAuto, actionName)
                            if (!ok) {
                                return buildActionResponseJson(
                                    ok = false,
                                    settledFrames = stableStreak,
                                    elapsedMs = SystemClock.uptimeMillis() - startedMs,
                                    bounds = null,
                                    matchedText = null,
                                    diagnostic = "global_action '$actionName' failed or unsupported on API ${Build.VERSION.SDK_INT}",
                                    visualSettled = visualSettled
                                )
                            }
                            waitPostGestureSettle(uiAuto, preHash)
                        } else if (op == "press_key_combo") {
                            val keyName = actionObj.optString("key", "")
                            val keyCode = mapDeviceKeyCode(keyName)
                                ?: return buildActionResponseJson(
                                    ok = false,
                                    settledFrames = stableStreak,
                                    elapsedMs = SystemClock.uptimeMillis() - startedMs,
                                    bounds = null,
                                    matchedText = null,
                                    diagnostic = "unsupported device key '$keyName'",
                                    visualSettled = visualSettled
                                )
                            val metaState = actionObj.optInt("meta_state", 0)
                            val durationMs = if (actionObj.has("duration_ms") && !actionObj.isNull("duration_ms")) {
                                actionObj.optLong("duration_ms", 20L).coerceIn(10L, 5000L)
                            } else {
                                20L
                            }
                            val preHash = snap.structuralHash
                            injectKeyPress(uiAuto, keyCode, durationMs, metaState)
                            waitPostGestureSettle(uiAuto, preHash)
                        } else if (op == "multi_touch_gesture") {
                            val strokes = actionObj.optJSONArray("strokes") ?: JSONArray()
                            val preHash = snap.structuralHash
                            injectMultiTouchGesture(uiAuto, strokes)
                            waitPostGestureSettle(uiAuto, preHash)
                        } else if (op == "stylus_tap") {
                            val x = actionObj.optInt("x", 0).toFloat()
                            val y = actionObj.optInt("y", 0).toFloat()
                            val pressure = if (actionObj.has("pressure_percent") && !actionObj.isNull("pressure_percent")) {
                                (actionObj.optInt("pressure_percent", 100).coerceIn(1, 100)) / 100f
                            } else {
                                1f
                            }
                            val preHash = snap.structuralHash
                            injectStylusTap(uiAuto, x, y, pressure)
                            waitPostGestureSettle(uiAuto, preHash)
                        } else if (op == "hover_at") {
                            val x = actionObj.optInt("x", 0).toFloat()
                            val y = actionObj.optInt("y", 0).toFloat()
                            val preHash = snap.structuralHash
                            injectHover(uiAuto, x, y)
                            waitPostGestureSettle(uiAuto, preHash)
                        }
                        return buildActionResponseJson(
                            ok = true,
                            settledFrames = stableStreak,
                            elapsedMs = SystemClock.uptimeMillis() - startedMs,
                            bounds = null,
                            matchedText = null,
                            diagnostic = null,
                            visualSettled = visualSettled
                        )
                    }
                    lastMismatchReason = null
                }
                eval.matchedNode != null -> {
                    val target = eval.matchedNode
                    val occluderIdx = if (enforceOcclusion) isTargetOccluded(snap, target.idx) else null
                    if (occluderIdx != null) {
                        val occ = snap.nodes[occluderIdx]
                        val desc = occ.testId ?: occ.label ?: roleSnakeName(occ.role)
                        stableStreak = 0
                        prevHash = null
                        prevBounds = null
                        busyWaitStartedMs = null
                        roiSamplePrev = null
                        lastMismatchReason = "target center (${target.bounds.centerX()}, ${target.bounds.centerY()}) occluded by layer ${occ.layer} overlay ($desc)"
                    } else if (hasBusyLoadingInActiveLayers(snap) && (SystemClock.uptimeMillis() - (busyWaitStartedMs ?: SystemClock.uptimeMillis().also { busyWaitStartedMs = it })) < busyCapMs) {
                        stableStreak = 0
                        prevHash = null
                        prevBounds = null
                        roiSamplePrev = null
                        lastMismatchReason = "waiting for BUSY_LOADING indicator to settle"
                    } else {
                        if (prevHash == snap.structuralHash && prevBounds == target.bounds) {
                            stableStreak++
                        } else {
                            stableStreak = 1
                            prevHash = snap.structuralHash
                            prevBounds = Rect(target.bounds)
                            roiSamplePrev = null
                        }

                        val isWeb = hasWebContentAncestorOrSelf(snap, target.idx)
                        val isTextInput = target.role.toInt() == 5
                        val runTier2 = shouldRunTier2(quiescenceMode, op, isWeb) && visualCapMs > 0L
                        val roi = if (runTier2) computeRoiBounds(target.bounds, snap.screenWidth, snap.screenHeight, isWeb) else null
                        if (runTier2 && roi != null && stableStreak == (requiredStable - 1).coerceAtLeast(1) && roiSamplePrev == null) {
                            roiSamplePrev = sampleRoiLuma16x16(uiAuto, roi)
                            roiSamplePrevMs = SystemClock.uptimeMillis()
                        }

                        if (stableStreak >= requiredStable) {
                            val visualSettled: Boolean? = if (!runTier2) {
                                null
                            } else if (roi == null) {
                                false
                            } else {
                                val remainingMs = (timeoutMs - (SystemClock.uptimeMillis() - startedMs)).coerceAtLeast(0L)
                                val expectedHash = snap.structuralHash
                                val expectedBounds = Rect(target.bounds)
                                val res = runTier2VisualSettle(uiAuto, roi, isTextInput, roiSamplePrev, roiSamplePrevMs, visualCapMs, remainingMs) {
                                    val reSnap = captureLiveSnapshot(uiAuto, retainRefs = false)
                                    if (reSnap.structuralHash != expectedHash) return@runTier2VisualSettle false
                                    val reMatches = resolveSelector(reSnap, selectorObj)
                                    val reEval = evaluateCandidate(reSnap, reMatches, actionObj)
                                    val reTarget = reEval.matchedNode ?: return@runTier2VisualSettle false
                                    reTarget.bounds == expectedBounds && (!enforceOcclusion || isTargetOccluded(reSnap, reTarget.idx) == null)
                                }
                                if (res == null) {
                                    stableStreak = 0
                                    prevHash = null
                                    prevBounds = null
                                    roiSamplePrev = null
                                    continue
                                }
                                res
                            }
                            if (op != "assert_visible" && op != "expect" && op != "scroll_until_visible") {
                                val preHash = snap.structuralHash
                                performGestureOnTarget(uiAuto, target, actionObj)
                                waitPostGestureSettle(uiAuto, preHash)
                            }
                            return buildActionResponseJson(
                                ok = true,
                                settledFrames = stableStreak,
                                elapsedMs = SystemClock.uptimeMillis() - startedMs,
                                bounds = target.bounds,
                                matchedText = target.text,
                                diagnostic = null,
                                visualSettled = visualSettled
                            )
                        }
                        lastMismatchReason = null
                    }
                }
                else -> {
                    stableStreak = 0
                    prevHash = null
                    prevBounds = null
                    busyWaitStartedMs = null
                    roiSamplePrev = null
                    lastMismatchReason = eval.mismatchReason
                }
            }

            val elapsed = SystemClock.uptimeMillis() - startedMs
            if (elapsed >= timeoutMs) {
                val visibleIds = snap.nodes
                    .asSequence()
                    .filter { it.isVisible && it.layer == 0 }
                    .mapNotNull { node ->
                        node.testId?.takeUnless { it.startsWith("com.android.systemui:") }
                            ?: node.label
                    }
                    .distinct()
                    .take(20)
                    .toList()
                val reason = lastMismatchReason ?: when (matches.size) {
                    0 -> "selector matched 0 nodes (not found)"
                    1 -> "selector matched 1 node, timed out waiting for quiescence/actionable state"
                    else -> "selector matched ${matches.size} nodes (ambiguous; narrow your selector)"
                }
                return buildActionResponseJson(
                    ok = false,
                    settledFrames = stableStreak,
                    elapsedMs = elapsed,
                    bounds = null,
                    matchedText = null,
                    diagnostic = "$reason after ${elapsed}ms (visible app ids/labels: $visibleIds)",
                    visualSettled = null
                )
            }
            Thread.sleep(16L)
        }
    }

    private fun shouldRunTier2(mode: String, op: String, isWebContent: Boolean): Boolean = when (mode) {
        "structural" -> false
        "visual" -> true
        else -> when (op) {
            "assert_visible", "assert_not_visible", "expect" -> isWebContent
            "scroll_until_visible" -> false
            else -> true
        }
    }

    private fun isTargetOccluded(snap: LiveSnapshot, targetIdx: Int): Int? {
        val target = snap.nodes.getOrNull(targetIdx) ?: return null
        val cx = target.bounds.centerX()
        val cy = target.bounds.centerY()
        var sameLayerBlocker: Int? = null
        for (node in snap.nodes) {
            if (node.idx == targetIdx || !node.isVisible || !node.bounds.contains(cx, cy)) continue
            if (node.layer > target.layer && !isAncestor(snap, node.idx, targetIdx)) return node.idx
            if (node.layer == target.layer && node.idx > targetIdx &&
                !isAncestor(snap, targetIdx, node.idx) && !isAncestor(snap, node.idx, targetIdx)
            ) {
                val isClickable = (node.flags and (1 shl 2)) != 0
                val isBusy = (node.flags and (1 shl 8)) != 0
                val isDialogOrAlert = node.role.toInt() == 12 || node.role.toInt() == 13
                if (isClickable || isDialogOrAlert || isBusy) {
                    sameLayerBlocker = node.idx
                }
            }
        }
        return sameLayerBlocker
    }

    private fun hasBusyLoadingInActiveLayers(snap: LiveSnapshot): Boolean =
        snap.nodes.any { it.isVisible && it.layer <= 1 && (it.flags and (1 shl 8)) != 0 }

    private fun hasWebContentAncestorOrSelf(snap: LiveSnapshot, nodeIdx: Int): Boolean {
        var cur = nodeIdx
        var hops = 0
        while (hops <= snap.nodes.size) {
            val n = snap.nodes.getOrNull(cur) ?: return false
            if ((n.flags and (1 shl 9)) != 0) return true
            if (n.parentIdx == NONE_IDX) return false
            cur = n.parentIdx
            hops++
        }
        return false
    }

    private fun computeRoiBounds(target: Rect?, screenW: Int, screenH: Int, isWebContent: Boolean): Rect? {
        if (screenW <= 0 || screenH <= 0) return null
        val x0: Int
        val y0: Int
        val x1: Int
        val y1: Int
        if (target != null) {
            val margin = if (isWebContent) 48 else 24
            x0 = (target.left - margin).coerceIn(0, screenW)
            y0 = (target.top - margin).coerceIn(0, screenH)
            x1 = (target.right + margin).coerceIn(0, screenW)
            y1 = (target.bottom + margin).coerceIn(0, screenH)
        } else {
            x0 = 0
            y0 = (screenH * 8) / 100
            x1 = screenW
            y1 = (screenH * 92) / 100
        }
        return if (x1 > x0 && y1 > y0) Rect(x0, y0, x1, y1) else null
    }

    private fun sampleRoiLuma16x16(uiAuto: UiAutomation, roi: Rect): IntArray? {
        val bmp: Bitmap = try {
            uiAuto.takeScreenshot() ?: return null
        } catch (_: Throwable) {
            return null
        }
        try {
            val bw = bmp.width
            val bh = bmp.height
            if (bw <= 0 || bh <= 0) return null
            val rx0 = roi.left.coerceIn(0, bw - 1)
            val ry0 = roi.top.coerceIn(0, bh - 1)
            val rx1 = roi.right.coerceIn(rx0 + 1, bw)
            val ry1 = roi.bottom.coerceIn(ry0 + 1, bh)
            val rw = rx1 - rx0
            val rh = ry1 - ry0
            val out = IntArray(256)
            var idx = 0
            for (gy in 0 until 16) {
                val py = (ry0 + ((gy * 2 + 1) * rh) / 32).coerceIn(0, bh - 1)
                for (gx in 0 until 16) {
                    val px = (rx0 + ((gx * 2 + 1) * rw) / 32).coerceIn(0, bw - 1)
                    val argb = bmp.getPixel(px, py)
                    val r = (argb ushr 16) and 0xFF
                    val g = (argb ushr 8) and 0xFF
                    val b = argb and 0xFF
                    out[idx++] = (77 * r + 150 * g + 29 * b) ushr 8
                }
            }
            return out
        } catch (_: Throwable) {
            return null
        } finally {
            try { bmp.recycle() } catch (_: Throwable) {}
        }
    }

    private fun isRoiLumaSettled(prev: IntArray, curr: IntArray, isTextInput: Boolean): Boolean {
        var stableCells = 0
        for (i in 0 until 256) {
            val diff = kotlin.math.abs(prev[i] - curr[i])
            if (diff <= 6) {
                stableCells++
            } else if (!isTextInput && diff > 32) {
                return false
            }
        }
        return stableCells >= 252
    }

    private fun runTier2VisualSettle(
        uiAuto: UiAutomation,
        roi: Rect,
        isTextInput: Boolean,
        initialSample: IntArray?,
        initialSampleMs: Long,
        visualCapMs: Long,
        remainingTimeoutMs: Long,
        tier1StillValid: () -> Boolean
    ): Boolean? {
        val minGapMs = 24L
        val capMs = minOf(visualCapMs, remainingTimeoutMs)
        val visualStartedMs = SystemClock.uptimeMillis()

        var prev: IntArray = if (initialSample != null) {
            val elapsed = SystemClock.uptimeMillis() - initialSampleMs
            if (elapsed < minGapMs) Thread.sleep(minGapMs - elapsed)
            initialSample
        } else {
            val first = sampleRoiLuma16x16(uiAuto, roi) ?: return false
            Thread.sleep(minGapMs)
            first
        }

        while (true) {
            if (!tier1StillValid()) return null
            val curr = sampleRoiLuma16x16(uiAuto, roi) ?: return false
            if (isRoiLumaSettled(prev, curr, isTextInput)) return true
            if (SystemClock.uptimeMillis() - visualStartedMs >= capMs) return false
            prev = curr
            Thread.sleep(minGapMs)
        }
    }

    private data class EvalOutcome(
        val satisfiedNoElement: Boolean = false,
        val matchedNode: CapturedNode? = null,
        val mismatchReason: String? = null
    )

    private fun evaluateCandidate(
        snap: LiveSnapshot,
        matches: List<Int>,
        actionObj: JSONObject
    ): EvalOutcome {
        val op = actionObj.getString("op")
        if (op == "press_back" || op == "press_key" || op == "press_key_combo" ||
            op == "rotary_scroll" || op == "hide_keyboard" || op == "tap_at" ||
            op == "long_press_at" || op == "swipe_at" || op == "global_action" ||
            op == "multi_touch_gesture" || op == "stylus_tap" || op == "hover_at") {
            return EvalOutcome(satisfiedNoElement = true)
        }

        if (op == "focus_with_dpad") {
            return when {
                matches.isEmpty() -> EvalOutcome(mismatchReason = "target element not visible yet")
                matches.size == 1 -> {
                    val node = snap.nodes[matches[0]]
                    if (node.isFocused) {
                        EvalOutcome(matchedNode = node)
                    } else {
                        EvalOutcome(mismatchReason = "target element is visible but not focused yet")
                    }
                }
                else -> EvalOutcome(mismatchReason = "ambiguous focus target: matched ${matches.size} visible nodes")
            }
        }

        if (op == "assert_not_visible" || (op == "expect" && actionObj.optString("condition") == "not_to_be_visible")) {
            return if (matches.isEmpty()) {
                EvalOutcome(satisfiedNoElement = true)
            } else {
                EvalOutcome(mismatchReason = "expected element not to be visible, matched ${matches.size}")
            }
        }

        if (op == "expect") {
            val cond = actionObj.getString("condition")
            if (cond == "to_have_count") {
                val expectedCount = actionObj.getInt("count")
                return if (matches.size == expectedCount) {
                    if (matches.size == 1) EvalOutcome(matchedNode = snap.nodes[matches[0]])
                    else EvalOutcome(satisfiedNoElement = true)
                } else {
                    EvalOutcome(mismatchReason = "expected count $expectedCount, actual count ${matches.size}")
                }
            }

            if (matches.size != 1) {
                return EvalOutcome(mismatchReason = "expected 1 matching visible element for $cond, got ${matches.size}")
            }
            val node = snap.nodes[matches[0]]
            val txt = node.text ?: ""
            return when (cond) {
                "to_be_visible" -> EvalOutcome(matchedNode = node)
                "to_be_enabled" -> if (node.isEnabled) EvalOutcome(matchedNode = node)
                else EvalOutcome(mismatchReason = "expected element to be enabled, but it is disabled")
                "to_be_disabled" -> if (!node.isEnabled) EvalOutcome(matchedNode = node)
                else EvalOutcome(mismatchReason = "expected element to be disabled, but it is enabled")
                "to_be_checked" -> if (node.isChecked) EvalOutcome(matchedNode = node)
                else EvalOutcome(mismatchReason = "expected element to be checked, but it is unchecked")
                "not_to_be_checked" -> if (!node.isChecked) EvalOutcome(matchedNode = node)
                else EvalOutcome(mismatchReason = "expected element not to be checked, but it is checked")
                "to_be_focused" -> if (node.isFocused) EvalOutcome(matchedNode = node)
                else EvalOutcome(mismatchReason = "expected element to be focused")
                "to_have_text" -> {
                    val exp = actionObj.getString("expected")
                    if (txt == exp) EvalOutcome(matchedNode = node)
                    else EvalOutcome(mismatchReason = "expected text '$exp', actual '$txt'")
                }
                "to_contain_text" -> {
                    val sub = actionObj.getString("substring")
                    if (txt.contains(sub)) EvalOutcome(matchedNode = node)
                    else EvalOutcome(mismatchReason = "expected text containing '$sub', actual '$txt'")
                }
                "to_match_text" -> {
                    val pat = actionObj.getString("pattern")
                    if (Pattern.compile(pat).matcher(txt).find()) EvalOutcome(matchedNode = node)
                    else EvalOutcome(mismatchReason = "expected text matching /$pat/, actual '$txt'")
                }
                else -> EvalOutcome(mismatchReason = "unknown expect condition '$cond'")
            }
        }

        return if (matches.size == 1) {
            EvalOutcome(matchedNode = snap.nodes[matches[0]])
        } else {
            EvalOutcome(mismatchReason = "expected unique visible element, matched ${matches.size}")
        }
    }

    private fun resolveSelector(snap: LiveSnapshot, sel: JSONObject): List<Int> {
        val kind = sel.getString("kind")
        if (kind == "within") {
            val valueObj = sel.getJSONObject("value")
            val ancestors = resolveSelector(snap, valueObj.getJSONObject("ancestor"))
            if (ancestors.isEmpty()) return emptyList()
            val candidates = resolveSelector(snap, valueObj.getJSONObject("target"))
            return candidates.filter { idx -> ancestors.any { anc -> isAncestor(snap, anc, idx) } }
        }
        val out = ArrayList<Int>()
        for (node in snap.nodes) {
            if (node.isVisible && matchesSingleNode(snap, node, sel)) {
                out.add(node.idx)
            }
        }
        return out
    }

    private fun isAncestor(snap: LiveSnapshot, ancestorIdx: Int, nodeIdx: Int): Boolean {
        var cur = nodeIdx
        var hops = 0
        while (hops <= snap.nodes.size) {
            val p = snap.nodes[cur].parentIdx
            if (p == NONE_IDX) return false
            if (p == ancestorIdx) return true
            cur = p
            hops++
        }
        return false
    }

    private fun matchesSingleNode(snap: LiveSnapshot, node: CapturedNode, sel: JSONObject): Boolean {
        return when (sel.getString("kind")) {
            "test_id" -> {
                val exp = sel.getString("value")
                val tid = node.testId ?: return false
                tid == exp || tid.endsWith(":id/$exp")
            }
            "text" -> node.text == sel.getString("value")
            "text_contains" -> node.text?.contains(sel.getString("value")) == true
            "label" -> node.label == sel.getString("value")
            "placeholder" -> node.placeholder == sel.getString("value")
            "role" -> roleSnakeName(node.role) == sel.getString("value")
            "all" -> {
                val arr: JSONArray = sel.getJSONArray("value")
                for (i in 0 until arr.length()) {
                    if (!matchesSingleNode(snap, node, arr.getJSONObject(i))) return false
                }
                true
            }
            "within" -> {
                val v = sel.getJSONObject("value")
                matchesSingleNode(snap, node, v.getJSONObject("target")) &&
                    resolveSelector(snap, v.getJSONObject("ancestor")).any { anc -> isAncestor(snap, anc, node.idx) }
            }
            else -> false
        }
    }

    private fun performGestureOnTarget(uiAuto: UiAutomation, target: CapturedNode, actionObj: JSONObject) {
        val cx = target.bounds.exactCenterX()
        val cy = target.bounds.exactCenterY()
        when (actionObj.getString("op")) {
            "tap" -> injectTap(uiAuto, cx, cy)
            "double_tap" -> {
                injectTap(uiAuto, cx, cy)
                Thread.sleep(55L)
                injectTap(uiAuto, cx, cy)
            }
            "long_press" -> {
                val duration = actionObj.optLong("duration_ms", 600L)
                injectHold(uiAuto, cx, cy, duration)
            }
            "swipe" -> {
                val dx = actionObj.optInt("dx", 0).toFloat()
                val defaultDy = -((uiAuto.rootInActiveWindow?.let {
                    val r = Rect(); it.getBoundsInScreen(r); (r.height() * 0.45f).toInt()
                } ?: 400).coerceAtMost(400))
                val dy = (if (actionObj.has("dy")) actionObj.optInt("dy", defaultDy) else defaultDy).toFloat()
                val duration = actionObj.optLong("duration_ms", 250L)
                injectSwipe(uiAuto, cx, cy, cx + dx, cy + dy, duration)
            }
            "pinch" -> {
                val scalePct = actionObj.optInt("scale_percent", 150).coerceIn(10, 500)
                val duration = actionObj.optLong("duration_ms", 300L).coerceIn(80L, 3000L)
                val span = (minOf(target.bounds.width(), target.bounds.height()) * 0.3f).coerceIn(60f, 320f)
                val scale = scalePct / 100f
                injectPinch(uiAuto, cx, cy, span, (span * scale).coerceIn(20f, 600f), duration)
            }
            "drag_to" -> {
                val dstSelector = actionObj.optJSONObject("target")
                val duration = actionObj.optLong("duration_ms", 400L).coerceIn(120L, 4000L)
                if (dstSelector != null) {
                    val snap = captureLiveSnapshot(uiAuto, retainRefs = false)
                    val dstMatches = resolveSelector(snap, dstSelector)
                    val dstIdx = dstMatches.firstOrNull()
                        ?: throw IllegalStateException("drag_to target selector did not match any visible element")
                    val dstNode = snap.nodes[dstIdx]
                    injectSwipe(uiAuto, cx, cy, dstNode.bounds.centerX().toFloat(), dstNode.bounds.centerY().toFloat(), duration)
                }
            }
            "set_value" -> {
                val valueStr = actionObj.optString("value", "")
                val live = target.liveRef
                val floatVal = valueStr.toFloatOrNull()
                if (live != null && floatVal != null && Build.VERSION.SDK_INT >= 24) {
                    val args = Bundle().apply {
                        putFloat(AccessibilityNodeInfo.ACTION_ARGUMENT_PROGRESS_VALUE, floatVal)
                    }
                    val ok = live.performAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SET_PROGRESS.id, args)
                    if (!ok) {
                        val txtArgs = Bundle().apply {
                            putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, valueStr)
                        }
                        live.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, txtArgs)
                    }
                } else if (live != null) {
                    val txtArgs = Bundle().apply {
                        putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, valueStr)
                    }
                    live.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, txtArgs)
                }
            }
            "type_text" -> {
                val text = actionObj.getString("text")
                val clearFirst = actionObj.optBoolean("clear_first", true)
                val live = target.liveRef
                val hadImeBefore = hasVisibleImeWindow(uiAuto)
                // Tap first when unfocused so React Native Fabric, Jetpack Compose, and WebViews establish real View input focus
                if (!target.isFocused) {
                    injectTap(uiAuto, cx, cy)
                    Thread.sleep(75L)
                    // Fallback for Android TV fields that ignore touchscreen taps
                    live?.performAction(AccessibilityNodeInfo.ACTION_FOCUS)
                } else {
                    live?.performAction(AccessibilityNodeInfo.ACTION_FOCUS)
                }
                if (clearFirst && !target.text.isNullOrEmpty() && live != null) {
                    val clearArgs = Bundle().apply {
                        putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, "")
                    }
                    live.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, clearArgs)
                    Thread.sleep(25L)
                }
                val isPrintableAscii = text.isNotEmpty() && text.all { it.code in 0x20..0x7E }
                val keyEvents = if (isPrintableAscii) {
                    try {
                        KeyCharacterMap.load(KeyCharacterMap.VIRTUAL_KEYBOARD).getEvents(text.toCharArray())
                    } catch (_: Throwable) {
                        null
                    }
                } else {
                    null
                }
                if (keyEvents != null) {
                    for (ev in keyEvents) {
                        injectEvent(uiAuto, ev, true)
                    }
                } else if (text.isNotEmpty() && live != null) {
                    val newValue = if (clearFirst || target.text.isNullOrEmpty()) text else (target.text + text)
                    val args = Bundle().apply {
                        putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, newValue)
                    }
                    live.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)
                }
                // Trigger optional IME action (done / search / next / send / go) before dismissing keyboard
                val imeAction = actionObj.optString("ime_action", "").takeIf { !actionObj.isNull("ime_action") && it.isNotEmpty() }
                if (imeAction != null) {
                    val sentIme = if (Build.VERSION.SDK_INT >= 30 && live != null) {
                        live.performAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_IME_ENTER.id)
                    } else {
                        false
                    }
                    if (!sentIme) {
                        injectKeyPress(uiAuto, KeyEvent.KEYCODE_ENTER, 20L)
                    }
                    Thread.sleep(60L)
                } else {
                    // Dismiss soft keyboard if `type_text` opened it so bottom tabs & submit buttons are never occluded
                    Thread.sleep(45L)
                    if (!hadImeBefore && hasVisibleImeWindow(uiAuto)) {
                        uiAuto.performGlobalAction(AccessibilityService.GLOBAL_ACTION_BACK)
                        Thread.sleep(60L)
                    }
                }
            }
            "clear_text" -> {
                val live = target.liveRef
                if (live != null) {
                    val args = Bundle().apply {
                        putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, "")
                    }
                    live.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)
                }
            }
            "set_selection" -> {
                val live = target.liveRef ?: throw IllegalStateException("missing live node ref for set_selection")
                val args = Bundle().apply {
                    putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, actionObj.optInt("start", 0))
                    putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, actionObj.optInt("end", 0))
                }
                if (!live.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, args)) {
                    throw IllegalStateException("ACTION_SET_SELECTION failed on node")
                }
            }
            "clipboard_action" -> {
                val live = target.liveRef ?: throw IllegalStateException("missing live node ref for clipboard_action")
                val actionId = when (actionObj.optString("action", "")) {
                    "copy" -> AccessibilityNodeInfo.ACTION_COPY
                    "cut" -> AccessibilityNodeInfo.ACTION_CUT
                    "paste" -> AccessibilityNodeInfo.ACTION_PASTE
                    else -> throw IllegalArgumentException("unsupported clipboard_action '${actionObj.optString("action", "")}'")
                }
                if (!live.performAction(actionId)) {
                    throw IllegalStateException("clipboard AccessibilityNodeInfo action failed")
                }
            }
            "node_action" -> {
                val live = target.liveRef ?: throw IllegalStateException("missing live node ref for node_action")
                val kind = actionObj.optString("action", "")
                val actionId = when (kind) {
                    "expand" -> AccessibilityNodeInfo.ACTION_EXPAND
                    "collapse" -> AccessibilityNodeInfo.ACTION_COLLAPSE
                    "dismiss" -> AccessibilityNodeInfo.ACTION_DISMISS
                    "select" -> AccessibilityNodeInfo.ACTION_SELECT
                    "scroll_forward" -> AccessibilityNodeInfo.ACTION_SCROLL_FORWARD
                    "scroll_backward" -> AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD
                    else -> throw IllegalArgumentException("unsupported node_action '$kind'")
                }
                if (!live.performAction(actionId)) {
                    throw IllegalStateException("node_action '$kind' returned false")
                }
            }
            "custom_action" -> {
                val live = target.liveRef ?: throw IllegalStateException("missing live node ref for custom_action")
                val wanted = actionObj.optString("action_label", "")
                val match = live.actionList.firstOrNull { a ->
                    val lbl = a.label?.toString()
                    (lbl != null && (lbl == wanted || lbl.equals(wanted, ignoreCase = true))) ||
                        a.id.toString() == wanted
                } ?: throw IllegalStateException(
                    "custom action '$wanted' not found (available: ${live.actionList.map { "${it.id}:${it.label}" }})"
                )
                if (!live.performAction(match.id)) {
                    throw IllegalStateException("custom action '$wanted' (id=${match.id}) returned false")
                }
            }
        }
    }

    private fun buildActionResponseJson(
        ok: Boolean,
        settledFrames: Int,
        elapsedMs: Long,
        bounds: Rect?,
        matchedText: String?,
        diagnostic: String?,
        visualSettled: Boolean? = null
    ): ByteArray {
        val obj = JSONObject()
            .put("ok", ok)
            .put("settled_frames", settledFrames)
            .put("elapsed_ms", elapsedMs.coerceAtLeast(0L))
        if (bounds != null) {
            obj.put(
                "matched_bounds",
                JSONObject()
                    .put("x", bounds.left.coerceIn(-32768, 32767))
                    .put("y", bounds.top.coerceIn(-32768, 32767))
                    .put("w", bounds.width().coerceIn(0, 32767))
                    .put("h", bounds.height().coerceIn(0, 32767))
            )
        } else {
            obj.put("matched_bounds", JSONObject.NULL)
        }
        obj.put("matched_text", matchedText ?: JSONObject.NULL)
        obj.put("diagnostic", diagnostic ?: JSONObject.NULL)
        obj.put("visual_settled", visualSettled ?: JSONObject.NULL)
        return obj.toString().toByteArray(StandardCharsets.UTF_8)
    }

    private fun hasVisibleImeWindow(uiAuto: UiAutomation): Boolean {
        return try {
            uiAuto.windows.any { it.type == AccessibilityWindowInfo.TYPE_INPUT_METHOD }
        } catch (_: Throwable) {
            false
        }
    }

    /**
     * Waits briefly after a mutating gesture for the first frame reaction (up to ~140ms) and 2 stable frames
     * so follow-up `oxium_inspect_ui` / `capture_arena` calls immediately observe the updated UI state.
     */
    private fun waitPostGestureSettle(uiAuto: UiAutomation, preHash: Long) {
        val started = SystemClock.uptimeMillis()
        var reacted = false
        var prev = preHash
        var settled = 0
        while (SystemClock.uptimeMillis() - started < 240L) {
            Thread.sleep(24L)
            val h = try {
                captureLiveSnapshot(uiAuto, retainRefs = false).structuralHash
            } catch (_: Throwable) {
                return
            }
            if (!reacted) {
                if (h != preHash) {
                    reacted = true
                    prev = h
                    settled = 1
                } else if (SystemClock.uptimeMillis() - started >= 110L) {
                    return
                }
            } else {
                if (h == prev) {
                    settled++
                    if (settled >= 2) return
                } else {
                    prev = h
                    settled = 1
                }
            }
        }
    }

    private fun synthesizeSelectorJson(
        snap: LiveSnapshot?,
        testId: String?,
        label: String?,
        text: String?,
        placeholder: String?,
        roleSnake: String
    ): JSONObject {
        val candidates = ArrayList<JSONObject>(5)
        if (!testId.isNullOrEmpty()) {
            val shortId = testId.substringAfter(":id/", testId)
            candidates.add(JSONObject().put("kind", "test_id").put("value", shortId))
        }
        if (!label.isNullOrEmpty()) {
            candidates.add(JSONObject().put("kind", "label").put("value", label))
        }
        if (!text.isNullOrEmpty()) {
            if (roleSnake != "unknown" && roleSnake != "view") {
                val arr = JSONArray()
                    .put(JSONObject().put("kind", "role").put("value", roleSnake))
                    .put(JSONObject().put("kind", "text").put("value", text))
                candidates.add(JSONObject().put("kind", "all").put("value", arr))
            }
            candidates.add(JSONObject().put("kind", "text").put("value", text))
        }
        if (!placeholder.isNullOrEmpty()) {
            candidates.add(JSONObject().put("kind", "placeholder").put("value", placeholder))
        }
        candidates.add(JSONObject().put("kind", "role").put("value", roleSnake))

        if (snap != null) {
            for (cand in candidates) {
                if (resolveSelector(snap, cand).size == 1) {
                    return cand
                }
            }
        }
        return candidates[0]
    }

    private fun capturePngScreenshot(uiAuto: UiAutomation, @Suppress("UNUSED_PARAMETER") payload: ByteArray): ByteArray {
        val finalBmp = uiAuto.takeScreenshot() ?: return ByteArray(0)
        val out = ByteArrayOutputStream(65536)
        finalBmp.compress(Bitmap.CompressFormat.PNG, 90, out)
        finalBmp.recycle()
        return out.toByteArray()
    }

    private fun applyDisplayId(event: android.view.InputEvent, displayId: Int?) {
        if (displayId == null || displayId < 0) return
        try {
            val setDisplay = android.view.InputEvent::class.java.getMethod(
                "setDisplayId",
                Int::class.javaPrimitiveType
            )
            setDisplay.invoke(event, displayId)
        } catch (_: Throwable) {
            // Gracefully ignore when InputEvent.setDisplayId is unavailable on older API levels.
        }
    }

    private fun injectEvent(
        uiAuto: UiAutomation,
        event: android.view.InputEvent,
        sync: Boolean = true,
        waitForAnimations: Boolean = injectWaitForAnimations.get() == true,
        displayId: Int? = injectDisplayId.get()
    ) {
        applyDisplayId(event, displayId)
        if (waitForAnimations && Build.VERSION.SDK_INT >= 33) {
            try {
                val m = UiAutomation::class.java.getMethod(
                    "injectInputEvent",
                    android.view.InputEvent::class.java,
                    Boolean::class.javaPrimitiveType,
                    Boolean::class.javaPrimitiveType
                )
                m.invoke(uiAuto, event, sync, true)
                return
            } catch (_: Throwable) {
            }
        }
        uiAuto.injectInputEvent(event, sync)
    }

    private fun performNamedGlobalAction(uiAuto: UiAutomation, name: String): Boolean {
        val actionId = when (name.trim().lowercase()) {
            "back" -> AccessibilityService.GLOBAL_ACTION_BACK
            "home" -> AccessibilityService.GLOBAL_ACTION_HOME
            "recents", "app_switch" -> AccessibilityService.GLOBAL_ACTION_RECENTS
            "notifications" -> AccessibilityService.GLOBAL_ACTION_NOTIFICATIONS
            "quick_settings" -> AccessibilityService.GLOBAL_ACTION_QUICK_SETTINGS
            "power_dialog" -> AccessibilityService.GLOBAL_ACTION_POWER_DIALOG
            "toggle_split_screen", "split_screen" -> AccessibilityService.GLOBAL_ACTION_TOGGLE_SPLIT_SCREEN
            "lock_screen", "lock" -> if (Build.VERSION.SDK_INT >= 28) AccessibilityService.GLOBAL_ACTION_LOCK_SCREEN else return false
            "take_screenshot", "screenshot" -> if (Build.VERSION.SDK_INT >= 28) AccessibilityService.GLOBAL_ACTION_TAKE_SCREENSHOT else return false
            "dismiss_notification_shade", "dismiss_notifications" -> {
                if (Build.VERSION.SDK_INT >= 31) AccessibilityService.GLOBAL_ACTION_DISMISS_NOTIFICATION_SHADE else return false
            }
            else -> throw IllegalArgumentException("unsupported global_action '$name'")
        }
        return uiAuto.performGlobalAction(actionId)
    }

    private fun executeGlobalActionRpc(uiAuto: UiAutomation, payload: ByteArray): ByteArray {
        val req = JSONObject(String(payload, StandardCharsets.UTF_8))
        val name = req.getString("action")
        val ok = performNamedGlobalAction(uiAuto, name)
        return JSONObject().put("ok", ok).put("action", name).toString().toByteArray(StandardCharsets.UTF_8)
    }

    private fun executeClearCacheRpc(uiAuto: UiAutomation): ByteArray {
        var cleared = false
        if (Build.VERSION.SDK_INT >= 33) {
            try {
                val m = UiAutomation::class.java.getMethod("clearCache")
                cleared = (m.invoke(uiAuto) as? Boolean) ?: true
            } catch (_: Throwable) {
            }
        }
        return JSONObject().put("ok", cleared).toString().toByteArray(StandardCharsets.UTF_8)
    }

    private fun executeFindFocusRpc(uiAuto: UiAutomation, payload: ByteArray): ByteArray {
        val focusName = if (payload.isNotEmpty()) {
            JSONObject(String(payload, StandardCharsets.UTF_8)).optString("kind", "input")
        } else {
            "input"
        }
        val focusType = when (focusName.lowercase()) {
            "accessibility", "a11y" -> AccessibilityNodeInfo.FOCUS_ACCESSIBILITY
            else -> AccessibilityNodeInfo.FOCUS_INPUT
        }
        val node = try {
            uiAuto.findFocus(focusType)
        } catch (_: Throwable) {
            null
        }
        val out = JSONObject()
        try {
            if (node == null) {
                out.put("found", false)
                    .put("test_id", JSONObject.NULL)
                    .put("label", JSONObject.NULL)
                    .put("text", JSONObject.NULL)
                    .put("role", JSONObject.NULL)
                    .put("bounds", JSONObject.NULL)
                    .put("window_id", JSONObject.NULL)
            } else {
                val rect = Rect()
                node.getBoundsInScreen(rect)
                out.put("found", true)
                    .put("test_id", extractNodeTestId(node) ?: JSONObject.NULL)
                    .put("label", node.contentDescription?.toString() ?: JSONObject.NULL)
                    .put("text", node.text?.toString() ?: JSONObject.NULL)
                    .put("role", roleSnakeName(classifyRole(node.className?.toString())))
                    .put(
                        "bounds",
                        JSONObject()
                            .put("x", rect.left.coerceIn(-32768, 32767))
                            .put("y", rect.top.coerceIn(-32768, 32767))
                            .put("w", rect.width().coerceIn(0, 32767))
                            .put("h", rect.height().coerceIn(0, 32767))
                    )
                    .put("window_id", node.windowId)
            }
        } finally {
            if (Build.VERSION.SDK_INT < 34) {
                @Suppress("DEPRECATION")
                try { node?.recycle() } catch (_: Throwable) {}
            }
        }
        return out.toString().toByteArray(StandardCharsets.UTF_8)
    }

    private fun executeSetServiceConfigRpc(uiAuto: UiAutomation, payload: ByteArray): ByteArray {
        val req = JSONObject(String(payload, StandardCharsets.UTF_8))
        val info = uiAuto.serviceInfo ?: AccessibilityServiceInfo()
        var f = info.flags
        if (req.has("include_not_important_views") && !req.isNull("include_not_important_views")) {
            f = if (req.getBoolean("include_not_important_views")) {
                f or AccessibilityServiceInfo.FLAG_INCLUDE_NOT_IMPORTANT_VIEWS
            } else {
                f and AccessibilityServiceInfo.FLAG_INCLUDE_NOT_IMPORTANT_VIEWS.inv()
            }
        }
        if (req.has("report_view_ids") && !req.isNull("report_view_ids")) {
            f = if (req.getBoolean("report_view_ids")) {
                f or AccessibilityServiceInfo.FLAG_REPORT_VIEW_IDS
            } else {
                f and AccessibilityServiceInfo.FLAG_REPORT_VIEW_IDS.inv()
            }
        }
        if (req.has("retrieve_interactive_windows") && !req.isNull("retrieve_interactive_windows")) {
            f = if (req.getBoolean("retrieve_interactive_windows")) {
                f or AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS
            } else {
                f and AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS.inv()
            }
        }
        if (req.has("enable_accessibility_volume") && !req.isNull("enable_accessibility_volume")) {
            f = if (req.getBoolean("enable_accessibility_volume")) {
                f or AccessibilityServiceInfo.FLAG_ENABLE_ACCESSIBILITY_VOLUME
            } else {
                f and AccessibilityServiceInfo.FLAG_ENABLE_ACCESSIBILITY_VOLUME.inv()
            }
        }
        info.flags = f
        if (req.has("event_types_mask") && !req.isNull("event_types_mask")) {
            info.eventTypes = req.getInt("event_types_mask")
        }
        uiAuto.serviceInfo = info
        if (req.has("stream_events") && !req.isNull("stream_events")) {
            streamA11yEvents.set(req.getBoolean("stream_events"))
        }
        return JSONObject()
            .put("ok", true)
            .put("flags", info.flags)
            .put("event_types_mask", info.eventTypes)
            .put("stream_events", streamA11yEvents.get())
            .toString()
            .toByteArray(StandardCharsets.UTF_8)
    }

    private fun executeWaitForIdleRpc(uiAuto: UiAutomation, payload: ByteArray): ByteArray {
        val req = JSONObject(String(payload, StandardCharsets.UTF_8))
        val idleMs = req.optLong("idle_timeout_ms", 250L).coerceIn(10L, 10_000L)
        val globalMs = req.optLong("timeout_ms", 5000L).coerceIn(idleMs, 60_000L)
        var timedOut = false
        try {
            uiAuto.waitForIdle(idleMs, globalMs)
        } catch (_: java.util.concurrent.TimeoutException) {
            timedOut = true
        }
        return JSONObject().put("ok", !timedOut).put("timed_out", timedOut).toString().toByteArray(StandardCharsets.UTF_8)
    }

    private fun executeSetRotationRpc(uiAuto: UiAutomation, payload: ByteArray): ByteArray {
        val req = JSONObject(String(payload, StandardCharsets.UTF_8))
        val rotName = req.getString("rotation").lowercase()
        val rotConst = when (rotName) {
            "freeze_0", "0", "portrait" -> UiAutomation.ROTATION_FREEZE_0
            "freeze_90", "90", "landscape", "landscape_left" -> UiAutomation.ROTATION_FREEZE_90
            "freeze_180", "180", "portrait_upside_down" -> UiAutomation.ROTATION_FREEZE_180
            "freeze_270", "270", "landscape_right" -> UiAutomation.ROTATION_FREEZE_270
            "freeze_current", "freeze", "lock" -> UiAutomation.ROTATION_FREEZE_CURRENT
            "unfreeze", "auto", "unlock" -> UiAutomation.ROTATION_UNFREEZE
            else -> throw IllegalArgumentException("unsupported rotation '$rotName'")
        }
        val ok = uiAuto.setRotation(rotConst)
        return JSONObject().put("ok", ok).put("rotation", rotName).toString().toByteArray(StandardCharsets.UTF_8)
    }

    private fun executeFrameStatsRpc(uiAuto: UiAutomation, payload: ByteArray): ByteArray {
        val req = JSONObject(String(payload, StandardCharsets.UTF_8))
        val op = req.getString("op")
        val out = JSONObject()
        when (op) {
            "clear_animation" -> {
                uiAuto.clearWindowAnimationFrameStats()
                out.put("ok", true).put("refresh_period_ns", 0L).put("frame_count", 0)
            }
            "get_animation" -> {
                val stats = uiAuto.windowAnimationFrameStats
                out.put("ok", stats != null)
                if (stats != null) {
                    val ts = JSONArray()
                    for (i in 0 until stats.frameCount) ts.put(stats.getFramePresentedTimeNano(i))
                    out.put("refresh_period_ns", stats.refreshPeriodNano)
                        .put("frame_count", stats.frameCount)
                        .put("timestamps_ns", ts)
                        .put("rendered_timestamps_ns", JSONArray())
                } else {
                    out.put("refresh_period_ns", 0L).put("frame_count", 0)
                        .put("timestamps_ns", JSONArray()).put("rendered_timestamps_ns", JSONArray())
                }
            }
            "clear_content" -> {
                val winId = req.optInt("window_id", uiAuto.windows.firstOrNull { it.isActive }?.id ?: -1)
                val ok = if (winId >= 0) uiAuto.clearWindowContentFrameStats(winId) else false
                out.put("ok", ok).put("refresh_period_ns", 0L).put("frame_count", 0)
            }
            "get_content" -> {
                val winId = req.optInt("window_id", uiAuto.windows.firstOrNull { it.isActive }?.id ?: -1)
                val stats = if (winId >= 0) uiAuto.getWindowContentFrameStats(winId) else null
                out.put("ok", stats != null)
                if (stats != null) {
                    val posted = JSONArray()
                    val rendered = JSONArray()
                    for (i in 0 until stats.frameCount) {
                        posted.put(stats.getFramePostedTimeNano(i))
                        rendered.put(stats.getFrameReadyTimeNano(i))
                    }
                    out.put("refresh_period_ns", stats.refreshPeriodNano)
                        .put("frame_count", stats.frameCount)
                        .put("timestamps_ns", posted)
                        .put("rendered_timestamps_ns", rendered)
                } else {
                    out.put("refresh_period_ns", 0L).put("frame_count", 0)
                        .put("timestamps_ns", JSONArray()).put("rendered_timestamps_ns", JSONArray())
                }
            }
            else -> throw IllegalArgumentException("unsupported frame_stats op '$op'")
        }
        return out.toString().toByteArray(StandardCharsets.UTF_8)
    }

    private fun encodeAccessibilityEventRecord(event: AccessibilityEvent): JSONObject {
        val texts = JSONArray()
        for (c in event.text) {
            texts.put(c.toString())
        }
        return JSONObject()
            .put("event_type", event.eventType)
            .put("event_type_name", AccessibilityEvent.eventTypeToString(event.eventType))
            .put("package_name", event.packageName?.toString() ?: JSONObject.NULL)
            .put("class_name", event.className?.toString() ?: JSONObject.NULL)
            .put("text", texts)
            .put("content_description", event.contentDescription?.toString() ?: JSONObject.NULL)
            .put("event_time_ms", event.eventTime)
    }

    private fun matchesEventFilter(event: AccessibilityEvent, filter: JSONObject): Boolean {
        if (filter.has("event_type") && !filter.isNull("event_type")) {
            if (event.eventType != filter.getInt("event_type")) return false
        }
        if (filter.has("package_name") && !filter.isNull("package_name")) {
            val exp = filter.getString("package_name")
            if (event.packageName?.toString() != exp) return false
        }
        if (filter.has("class_name") && !filter.isNull("class_name")) {
            val exp = filter.getString("class_name")
            if (event.className?.toString()?.contains(exp) != true) return false
        }
        if (filter.has("text_contains") && !filter.isNull("text_contains")) {
            val sub = filter.getString("text_contains")
            val combined = event.text.joinToString(" ") { it.toString() } +
                " " + (event.contentDescription?.toString() ?: "")
            if (!combined.contains(sub)) return false
        }
        return true
    }

    private fun executeAndWaitEventRpc(uiAuto: UiAutomation, payload: ByteArray): ByteArray {
        val req = JSONObject(String(payload, StandardCharsets.UTF_8))
        val filter = req.optJSONObject("filter") ?: JSONObject()
        val timeoutMs = req.optLong("timeout_ms", 5000L).coerceIn(50L, 60_000L)
        val actionPayload = if (req.has("action") && !req.isNull("action")) {
            req.getJSONObject("action").toString().toByteArray(StandardCharsets.UTF_8)
        } else {
            null
        }
        var actionFailure: String? = null
        val ev = try {
            uiAuto.executeAndWaitForEvent(
                {
                    if (actionPayload != null) {
                        val respBytes = executeAtomicActionJson(uiAuto, actionPayload)
                        val resp = JSONObject(String(respBytes, StandardCharsets.UTF_8))
                        if (!resp.optBoolean("ok", true)) {
                            actionFailure = resp.optString("diagnostic", "inline action failed")
                        }
                    }
                },
                { e -> e != null && matchesEventFilter(e, filter) },
                timeoutMs
            )
        } catch (_: java.util.concurrent.TimeoutException) {
            val suffix = actionFailure?.let { " (inline action error: $it)" } ?: ""
            throw IllegalStateException("executeAndWaitForEvent timed out after ${timeoutMs}ms$suffix")
        }
        if (actionFailure != null) {
            throw IllegalStateException("executeAndWaitForEvent inline action failed: $actionFailure")
        }
        return encodeAccessibilityEventRecord(ev).toString().toByteArray(StandardCharsets.UTF_8)
    }

    private fun windowTypeName(t: Int): String = when (t) {
        AccessibilityWindowInfo.TYPE_APPLICATION -> "application"
        AccessibilityWindowInfo.TYPE_INPUT_METHOD -> "input_method"
        AccessibilityWindowInfo.TYPE_SYSTEM -> "system"
        AccessibilityWindowInfo.TYPE_ACCESSIBILITY_OVERLAY -> "accessibility_overlay"
        AccessibilityWindowInfo.TYPE_SPLIT_SCREEN_DIVIDER -> "split_screen_divider"
        else -> "unknown_$t"
    }

    private fun getClipboardBinder(): Any {
        val serviceManager = Class.forName("android.os.ServiceManager")
        val getService = serviceManager.getMethod("getService", String::class.java)
        val binder = getService.invoke(null, "clipboard") as? android.os.IBinder
            ?: throw IllegalStateException("Android clipboard binder service unavailable")
        val stub = Class.forName("android.content.IClipboard\$Stub")
        val asInterface = stub.getMethod("asInterface", android.os.IBinder::class.java)
        return asInterface.invoke(null, binder)
            ?: throw IllegalStateException("IClipboard.Stub.asInterface returned null")
    }

    private fun isSupportedClipboardParam(t: Class<*>): Boolean {
        return t == android.content.ClipData::class.java ||
            t == String::class.java ||
            t == Int::class.javaPrimitiveType ||
            t == Int::class.javaObjectType
    }

    private fun invokeClipboardArgs(paramTypes: Array<Class<*>>, clip: android.content.ClipData?): Array<Any?> {
        val args = arrayOfNulls<Any?>(paramTypes.size)
        var strIdx = 0
        for (i in paramTypes.indices) {
            val t = paramTypes[i]
            args[i] = when {
                t == android.content.ClipData::class.java -> clip
                t == String::class.java -> {
                    val v = if (strIdx == 0) "com.android.shell" else null
                    strIdx++
                    v
                }
                t == Int::class.javaPrimitiveType || t == Int::class.javaObjectType -> 0 // userId = 0, deviceId = 0
                else -> throw IllegalStateException("Unsupported IClipboard parameter type: ${t.name}")
            }
        }
        return args
    }

    private fun invokeClipboardMethod(
        svc: Any,
        method: java.lang.reflect.Method,
        clip: android.content.ClipData?
    ): Any? {
        return try {
            method.invoke(svc, *invokeClipboardArgs(method.parameterTypes, clip))
        } catch (e: java.lang.reflect.InvocationTargetException) {
            throw e.targetException ?: e
        }
    }

    private fun executeSetClipboardRpc(payload: ByteArray): ByteArray {
        val text = if (payload.isNotEmpty()) {
            JSONObject(String(payload, StandardCharsets.UTF_8)).optString("text", "")
        } else {
            ""
        }
        val clip = android.content.ClipData.newPlainText("oxium", text)
        val svc = getClipboardBinder()
        val method = svc.javaClass.methods
            .filter {
                it.name == "setPrimaryClip" &&
                    it.parameterTypes.isNotEmpty() &&
                    it.parameterTypes[0] == android.content.ClipData::class.java &&
                    it.parameterTypes.all { p -> isSupportedClipboardParam(p) }
            }
            .maxByOrNull { it.parameterTypes.size }
            ?: throw IllegalStateException("Compatible IClipboard.setPrimaryClip method not found")
        invokeClipboardMethod(svc, method, clip)
        return JSONObject().put("ok", true).toString().toByteArray(StandardCharsets.UTF_8)
    }

    private fun executeGetClipboardRpc(): ByteArray {
        val svc = getClipboardBinder()
        val method = svc.javaClass.methods
            .filter {
                it.name == "getPrimaryClip" &&
                    it.parameterTypes.isNotEmpty() &&
                    it.parameterTypes[0] == String::class.java &&
                    it.parameterTypes.all { p -> isSupportedClipboardParam(p) }
            }
            .maxByOrNull { it.parameterTypes.size }
            ?: throw IllegalStateException("Compatible IClipboard.getPrimaryClip method not found")
        val clip = invokeClipboardMethod(svc, method, null) as? android.content.ClipData
        val text = if (clip != null && clip.itemCount > 0) {
            val item = clip.getItemAt(0)
            item?.text?.toString() ?: item?.htmlText ?: item?.uri?.toString() ?: ""
        } else {
            ""
        }
        return JSONObject().put("text", text).toString().toByteArray(StandardCharsets.UTF_8)
    }

    private fun executeListDisplaysRpc(uiAuto: UiAutomation): ByteArray {
        val displaysJson = JSONArray()
        fun serializeWindow(win: AccessibilityWindowInfo): JSONObject {
            val r = Rect()
            win.getBoundsInScreen(r)
            val title = if (Build.VERSION.SDK_INT >= 24) win.title?.toString() else null
            val pkg = try { win.root?.packageName?.toString() } catch (_: Throwable) { null }
            return JSONObject()
                .put("window_id", win.id)
                .put("window_type", windowTypeName(win.type))
                .put("layer", win.layer)
                .put("title", title ?: JSONObject.NULL)
                .put("package_name", pkg ?: JSONObject.NULL)
                .put(
                    "bounds",
                    JSONObject()
                        .put("x", r.left.coerceIn(-32768, 32767))
                        .put("y", r.top.coerceIn(-32768, 32767))
                        .put("w", r.width().coerceIn(0, 32767))
                        .put("h", r.height().coerceIn(0, 32767))
                )
                .put("focused", win.isFocused)
                .put("active", win.isActive)
        }

        if (Build.VERSION.SDK_INT >= 30) {
            val sparse = uiAuto.windowsOnAllDisplays
            for (i in 0 until sparse.size()) {
                val dispId = sparse.keyAt(i)
                val wins = JSONArray()
                for (w in sparse.valueAt(i) ?: emptyList()) {
                    wins.put(serializeWindow(w))
                }
                displaysJson.put(JSONObject().put("display_id", dispId).put("windows", wins))
            }
        } else {
            val wins = JSONArray()
            for (w in uiAuto.windows) {
                wins.put(serializeWindow(w))
            }
            displaysJson.put(JSONObject().put("display_id", Display.DEFAULT_DISPLAY).put("windows", wins))
        }
        return displaysJson.toString().toByteArray(StandardCharsets.UTF_8)
    }

    private fun injectTap(uiAuto: UiAutomation, x: Float, y: Float) {
        injectHold(uiAuto, x, y, 18L)
    }

    private fun injectHold(uiAuto: UiAutomation, x: Float, y: Float, holdMs: Long) {
        val downTime = SystemClock.uptimeMillis()
        val down = MotionEvent.obtain(downTime, downTime, MotionEvent.ACTION_DOWN, x, y, 0).apply {
            source = InputDevice.SOURCE_TOUCHSCREEN
        }
        injectEvent(uiAuto, down, true)
        down.recycle()

        Thread.sleep(holdMs.coerceAtLeast(10L))
        val upTime = SystemClock.uptimeMillis()
        val up = MotionEvent.obtain(downTime, upTime, MotionEvent.ACTION_UP, x, y, 0).apply {
            source = InputDevice.SOURCE_TOUCHSCREEN
        }
        injectEvent(uiAuto, up, true)
        up.recycle()
    }

    private fun injectSwipe(
        uiAuto: UiAutomation,
        x0: Float,
        y0: Float,
        x1: Float,
        y1: Float,
        durationMs: Long
    ) {
        val steps = (durationMs / 16L).toInt().coerceIn(4, 60)
        val stepSleep = (durationMs / steps).coerceAtLeast(4L)
        val downTime = SystemClock.uptimeMillis()
        val down = MotionEvent.obtain(downTime, downTime, MotionEvent.ACTION_DOWN, x0, y0, 0).apply {
            source = InputDevice.SOURCE_TOUCHSCREEN
        }
        injectEvent(uiAuto, down, true)
        down.recycle()

        for (s in 1..steps) {
            Thread.sleep(stepSleep)
            val t = s.toFloat() / steps.toFloat()
            val cx = x0 + (x1 - x0) * t
            val cy = y0 + (y1 - y0) * t
            val move = MotionEvent.obtain(downTime, SystemClock.uptimeMillis(), MotionEvent.ACTION_MOVE, cx, cy, 0).apply {
                source = InputDevice.SOURCE_TOUCHSCREEN
            }
            injectEvent(uiAuto, move, true)
            move.recycle()
        }

        val up = MotionEvent.obtain(downTime, SystemClock.uptimeMillis(), MotionEvent.ACTION_UP, x1, y1, 0).apply {
            source = InputDevice.SOURCE_TOUCHSCREEN
        }
        injectEvent(uiAuto, up, true)
        up.recycle()
    }

    private fun injectPinch(
        uiAuto: UiAutomation,
        cx: Float,
        cy: Float,
        startHalfSpan: Float,
        endHalfSpan: Float,
        durationMs: Long
    ) {
        val steps = (durationMs / 16L).toInt().coerceIn(5, 60)
        val stepSleep = (durationMs / steps).coerceAtLeast(4L)
        val downTime = SystemClock.uptimeMillis()

        val p0Props = MotionEvent.PointerProperties().apply { id = 0; toolType = MotionEvent.TOOL_TYPE_FINGER }
        val p1Props = MotionEvent.PointerProperties().apply { id = 1; toolType = MotionEvent.TOOL_TYPE_FINGER }
        val props = arrayOf(p0Props, p1Props)

        fun coords(halfSpan: Float): Array<MotionEvent.PointerCoords> {
            val c0 = MotionEvent.PointerCoords().apply { x = cx - halfSpan; y = cy; pressure = 1f; size = 1f }
            val c1 = MotionEvent.PointerCoords().apply { x = cx + halfSpan; y = cy; pressure = 1f; size = 1f }
            return arrayOf(c0, c1)
        }

        val cStart = coords(startHalfSpan)
        val down0 = MotionEvent.obtain(downTime, downTime, MotionEvent.ACTION_DOWN, 1, arrayOf(p0Props), arrayOf(cStart[0]), 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0)
        injectEvent(uiAuto, down0, true)
        down0.recycle()

        val p1DownAction = MotionEvent.ACTION_POINTER_DOWN or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)
        val down1 = MotionEvent.obtain(downTime, SystemClock.uptimeMillis(), p1DownAction, 2, props, cStart, 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0)
        injectEvent(uiAuto, down1, true)
        down1.recycle()

        for (s in 1..steps) {
            Thread.sleep(stepSleep)
            val t = s.toFloat() / steps.toFloat()
            val span = startHalfSpan + (endHalfSpan - startHalfSpan) * t
            val move = MotionEvent.obtain(downTime, SystemClock.uptimeMillis(), MotionEvent.ACTION_MOVE, 2, props, coords(span), 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0)
            injectEvent(uiAuto, move, true)
            move.recycle()
        }

        val cEnd = coords(endHalfSpan)
        val p1UpAction = MotionEvent.ACTION_POINTER_UP or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)
        val up1 = MotionEvent.obtain(downTime, SystemClock.uptimeMillis(), p1UpAction, 2, props, cEnd, 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0)
        injectEvent(uiAuto, up1, true)
        up1.recycle()

        val up0 = MotionEvent.obtain(downTime, SystemClock.uptimeMillis(), MotionEvent.ACTION_UP, 1, arrayOf(p0Props), arrayOf(cEnd[0]), 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0)
        injectEvent(uiAuto, up0, true)
        up0.recycle()
    }

    private fun mapDeviceKeyCode(name: String): Int? = when (name) {
        "back" -> KeyEvent.KEYCODE_BACK
        "home" -> KeyEvent.KEYCODE_HOME
        "menu" -> KeyEvent.KEYCODE_MENU
        "dpad_up" -> KeyEvent.KEYCODE_DPAD_UP
        "dpad_down" -> KeyEvent.KEYCODE_DPAD_DOWN
        "dpad_left" -> KeyEvent.KEYCODE_DPAD_LEFT
        "dpad_right" -> KeyEvent.KEYCODE_DPAD_RIGHT
        "dpad_center" -> KeyEvent.KEYCODE_DPAD_CENTER
        "enter" -> KeyEvent.KEYCODE_ENTER
        "volume_up" -> KeyEvent.KEYCODE_VOLUME_UP
        "volume_down" -> KeyEvent.KEYCODE_VOLUME_DOWN
        "volume_mute" -> KeyEvent.KEYCODE_VOLUME_MUTE
        "media_play_pause" -> KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE
        "media_next" -> KeyEvent.KEYCODE_MEDIA_NEXT
        "media_previous" -> KeyEvent.KEYCODE_MEDIA_PREVIOUS
        "power" -> KeyEvent.KEYCODE_POWER
        "stem_primary" -> KeyEvent.KEYCODE_STEM_PRIMARY
        "stem_1" -> KeyEvent.KEYCODE_STEM_1
        "stem_2" -> KeyEvent.KEYCODE_STEM_2
        "stem_3" -> KeyEvent.KEYCODE_STEM_3
        "wakeup" -> KeyEvent.KEYCODE_WAKEUP
        "app_switch" -> KeyEvent.KEYCODE_APP_SWITCH
        "search" -> KeyEvent.KEYCODE_SEARCH
        else -> null
    }

    private fun mapEvdevKeyCode(evCode: String): String? = when (evCode) {
        "KEY_BACK" -> "back"
        "KEY_HOMEPAGE", "KEY_HOME" -> "home"
        "KEY_MENU" -> "menu"
        "KEY_UP" -> "dpad_up"
        "KEY_DOWN" -> "dpad_down"
        "KEY_LEFT" -> "dpad_left"
        "KEY_RIGHT" -> "dpad_right"
        "KEY_DPAD_CENTER", "KEY_SELECT" -> "dpad_center"
        "KEY_ENTER" -> "enter"
        "KEY_VOLUMEUP" -> "volume_up"
        "KEY_VOLUMEDOWN" -> "volume_down"
        "KEY_MUTE" -> "volume_mute"
        "KEY_PLAYPAUSE" -> "media_play_pause"
        "KEY_NEXTSONG" -> "media_next"
        "KEY_PREVIOUSSONG" -> "media_previous"
        "KEY_POWER" -> "power"
        "KEY_SEARCH" -> "search"
        else -> null
    }

    private fun injectMultiTouchGesture(uiAuto: UiAutomation, strokesArr: JSONArray) {
        val count = strokesArr.length().coerceIn(0, 10)
        if (count == 0) return
        data class Pt(val x: Float, val y: Float, val t: Long)
        val strokes = ArrayList<List<Pt>>(count)
        var maxT = 0L
        for (i in 0 until count) {
            val ptsArr = strokesArr.getJSONObject(i).optJSONArray("points") ?: continue
            val ptCount = ptsArr.length().coerceIn(0, 500)
            val pts = ArrayList<Pt>(ptCount)
            for (j in 0 until ptCount) {
                val p = ptsArr.getJSONObject(j)
                val t = p.optLong("t_ms", j * 16L).coerceIn(0L, 10_000L)
                if (t > maxT) maxT = t
                pts.add(Pt(p.optInt("x", 0).toFloat(), p.optInt("y", 0).toFloat(), t))
            }
            if (pts.isNotEmpty()) strokes.add(pts)
        }
        if (strokes.isEmpty()) return

        fun interp(pts: List<Pt>, t: Long): Pair<Float, Float> {
            if (t <= pts.first().t) return pts.first().x to pts.first().y
            if (t >= pts.last().t) return pts.last().x to pts.last().y
            for (k in 0 until pts.size - 1) {
                val a = pts[k]
                val b = pts[k + 1]
                if (t in a.t..b.t) {
                    val span = (b.t - a.t).coerceAtLeast(1L).toFloat()
                    val f = (t - a.t).toFloat() / span
                    return (a.x + (b.x - a.x) * f) to (a.y + (b.y - a.y) * f)
                }
            }
            return pts.last().x to pts.last().y
        }

        val props = Array(strokes.size) { idx ->
            MotionEvent.PointerProperties().apply { id = idx; toolType = MotionEvent.TOOL_TYPE_FINGER }
        }
        fun coordsAt(t: Long): Array<MotionEvent.PointerCoords> = Array(strokes.size) { idx ->
            val (px, py) = interp(strokes[idx], t)
            MotionEvent.PointerCoords().apply { x = px; y = py; pressure = 1f; size = 1f }
        }

        val downTime = SystemClock.uptimeMillis()
        val c0 = coordsAt(0L)
        val down0 = MotionEvent.obtain(downTime, downTime, MotionEvent.ACTION_DOWN, 1, arrayOf(props[0]), arrayOf(c0[0]), 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0)
        injectEvent(uiAuto, down0, true)
        down0.recycle()

        for (i in 1 until strokes.size) {
            val action = MotionEvent.ACTION_POINTER_DOWN or (i shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)
            val ev = MotionEvent.obtain(downTime, SystemClock.uptimeMillis(), action, i + 1, props.copyOfRange(0, i + 1), c0.copyOfRange(0, i + 1), 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0)
            injectEvent(uiAuto, ev, true)
            ev.recycle()
        }

        val steps = (maxT / 16L).toInt().coerceIn(2, 120)
        for (s in 1..steps) {
            val t = (maxT * s) / steps
            Thread.sleep((maxT / steps).coerceIn(4L, 32L))
            val move = MotionEvent.obtain(downTime, SystemClock.uptimeMillis(), MotionEvent.ACTION_MOVE, strokes.size, props, coordsAt(t), 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0)
            injectEvent(uiAuto, move, true)
            move.recycle()
        }

        val cEnd = coordsAt(maxT)
        for (i in strokes.size - 1 downTo 1) {
            val action = MotionEvent.ACTION_POINTER_UP or (i shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)
            val ev = MotionEvent.obtain(downTime, SystemClock.uptimeMillis(), action, i + 1, props.copyOfRange(0, i + 1), cEnd.copyOfRange(0, i + 1), 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0)
            injectEvent(uiAuto, ev, true)
            ev.recycle()
        }
        val up0 = MotionEvent.obtain(downTime, SystemClock.uptimeMillis(), MotionEvent.ACTION_UP, 1, arrayOf(props[0]), arrayOf(cEnd[0]), 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0)
        injectEvent(uiAuto, up0, true)
        up0.recycle()
    }

    private fun injectStylusTap(uiAuto: UiAutomation, x: Float, y: Float, pressure: Float) {
        val downTime = SystemClock.uptimeMillis()
        val p = MotionEvent.PointerProperties().apply { id = 0; toolType = MotionEvent.TOOL_TYPE_STYLUS }
        val c = MotionEvent.PointerCoords().apply { this.x = x; this.y = y; this.pressure = pressure; size = 0.2f }
        val down = MotionEvent.obtain(downTime, downTime, MotionEvent.ACTION_DOWN, 1, arrayOf(p), arrayOf(c), 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_STYLUS, 0)
        injectEvent(uiAuto, down, true)
        down.recycle()
        Thread.sleep(24L)
        val up = MotionEvent.obtain(downTime, SystemClock.uptimeMillis(), MotionEvent.ACTION_UP, 1, arrayOf(p), arrayOf(c), 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_STYLUS, 0)
        injectEvent(uiAuto, up, true)
        up.recycle()
    }

    private fun injectHover(uiAuto: UiAutomation, x: Float, y: Float) {
        val now = SystemClock.uptimeMillis()
        val p = MotionEvent.PointerProperties().apply { id = 0; toolType = MotionEvent.TOOL_TYPE_MOUSE }
        val c = MotionEvent.PointerCoords().apply { this.x = x; this.y = y }
        val ev = MotionEvent.obtain(now, now, MotionEvent.ACTION_HOVER_MOVE, 1, arrayOf(p), arrayOf(c), 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_MOUSE, 0)
        injectEvent(uiAuto, ev, true)
        ev.recycle()
    }

    private fun injectKeyPress(uiAuto: UiAutomation, keyCode: Int, durationMs: Long = 20L, metaState: Int = 0) {
        val now = SystemClock.uptimeMillis()
        val source = when (keyCode) {
            KeyEvent.KEYCODE_DPAD_UP,
            KeyEvent.KEYCODE_DPAD_DOWN,
            KeyEvent.KEYCODE_DPAD_LEFT,
            KeyEvent.KEYCODE_DPAD_RIGHT,
            KeyEvent.KEYCODE_DPAD_CENTER -> InputDevice.SOURCE_DPAD
            else -> InputDevice.SOURCE_KEYBOARD
        }
        val down = KeyEvent(
            now, now, KeyEvent.ACTION_DOWN, keyCode, 0, metaState,
            KeyCharacterMap.VIRTUAL_KEYBOARD, 0, 0, source
        )
        injectEvent(uiAuto, down, true)
        if (durationMs >= 450L) {
            Thread.sleep(durationMs.coerceAtMost(5000L))
            val repeat = KeyEvent(
                now, SystemClock.uptimeMillis(), KeyEvent.ACTION_DOWN, keyCode, 1, metaState,
                KeyCharacterMap.VIRTUAL_KEYBOARD, 0, KeyEvent.FLAG_LONG_PRESS, source
            )
            injectEvent(uiAuto, repeat, true)
        } else {
            Thread.sleep(durationMs.coerceAtLeast(10L))
        }
        val up = KeyEvent(
            now, SystemClock.uptimeMillis(), KeyEvent.ACTION_UP, keyCode, 0, metaState,
            KeyCharacterMap.VIRTUAL_KEYBOARD, 0, 0, source
        )
        injectEvent(uiAuto, up, true)
    }

    private fun injectRotaryScroll(uiAuto: UiAutomation, delta: Float) {
        if (delta == 0f) return
        val now = SystemClock.uptimeMillis()
        val props = arrayOf(
            MotionEvent.PointerProperties().apply {
                id = 0
                toolType = MotionEvent.TOOL_TYPE_UNKNOWN
            }
        )
        val coords = arrayOf(
            MotionEvent.PointerCoords().apply {
                setAxisValue(MotionEvent.AXIS_SCROLL, delta)
            }
        )
        val ev = MotionEvent.obtain(
            now,
            now,
            MotionEvent.ACTION_SCROLL,
            1,
            props,
            coords,
            0,
            0,
            1f,
            1f,
            0,
            0,
            InputDevice.SOURCE_ROTARY_ENCODER,
            0
        )
        injectEvent(uiAuto, ev, true)
        ev.recycle()
    }
}
