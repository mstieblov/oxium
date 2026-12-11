package dev.oxium.agent

import android.accessibilityservice.AccessibilityServiceInfo
import android.app.UiAutomation
import android.graphics.Bitmap
import android.graphics.Rect
import android.net.LocalServerSocket
import android.net.LocalSocket
import android.os.HandlerThread
import android.os.Looper
import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityWindowInfo
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.StandardCharsets

/**
 * Oxium Android Shell-Privilege Micro-Daemon (`UID 2000` via `app_process`).
 *
 * Launched directly over ADB without installing or resigning any APK:
 *   `CLASSPATH=/data/local/tmp/oxium-agent-<sha256>.dex app_process / dev.oxium.agent.Main --socket oxium_agent`
 *
 * Speaks Oxium's 16-byte Little-Endian `FrameHeader` (0x4F58 "OX") and 48-byte `FlatUiNode` ("OXUI")
 * binary wire protocol directly over a persistent Unix abstract socket.
 */
object Main {
    private const val OXIUM_MAGIC: Short = 0x4F58
    private const val PROTOCOL_VERSION: Byte = 1
    private const val FLAG_RESPONSE: Int = 1 shl 0
    private const val FLAG_ERROR: Int = 1 shl 1

    private const val OP_PING: Short = 0x0001
    private const val OP_DEVICE_INFO: Short = 0x0002
    private const val OP_CAPTURE_ARENA: Short = 0x0010
    private const val OP_CAPTURE_SCREENSHOT: Short = 0x0011
    private const val OP_EXECUTE_ACTION: Short = 0x0020
    private const val OP_SET_RECORD_MODE: Short = 0x0030

    private const val NONE_IDX: Int = -1 // 0xFFFF_FFFF unsigned u32

    @JvmStatic
    fun main(args: Array<String>) {
        var socketName = "oxium_agent"
        var i = 0
        while (i < args.size) {
            if (args[i] == "--socket" && i + 1 < args.size) {
                socketName = args[i + 1]
                i += 2
            } else {
                i++
            }
        }

        if (Looper.myLooper() == null) {
            Looper.prepareMainLooper()
        }

        val handlerThread = HandlerThread("OxiumUiAutomationThread").apply { start() }
        val uiAutomation = connectShellUiAutomation(handlerThread.looper)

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
     * matching Android's `uiautomator` / `scrcpy` pattern across API 28–36.
     */
    private fun connectShellUiAutomation(looper: Looper): UiAutomation {
        val connClass = Class.forName("android.app.UiAutomationConnection")
        val iConnClass = Class.forName("android.app.IUiAutomationConnection")
        val connInstance = connClass.getDeclaredConstructor().newInstance()
        val ctor = UiAutomation::class.java.getDeclaredConstructor(Looper::class.java, iConnClass)
        val uiAuto = ctor.newInstance(looper, connInstance)
        val connectMethod = UiAutomation::class.java.getDeclaredMethod("connect", Int::class.javaPrimitiveType)
        connectMethod.invoke(uiAuto, UiAutomation.FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES)

        uiAuto.serviceInfo = uiAuto.serviceInfo?.apply {
            flags = flags or
                AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS or
                AccessibilityServiceInfo.FLAG_REPORT_VIEW_IDS or
                AccessibilityServiceInfo.FLAG_INCLUDE_NOT_IMPORTANT_VIEWS
        }
        return uiAuto
    }

    private fun handleClient(socket: LocalSocket, uiAuto: UiAutomation) {
        socket.use { sock ->
            val input = DataInputStream(sock.inputStream)
            val output = DataOutputStream(sock.outputStream)
            val hdrBytes = ByteArray(16)

            while (true) {
                input.readFully(hdrBytes)
                val hdr = ByteBuffer.wrap(hdrBytes).order(ByteOrder.LITTLE_ENDIAN)
                val magic = hdr.short
                if (magic != OXIUM_MAGIC) break
                val version = hdr.get()
                if (version != PROTOCOL_VERSION) break
                val _flags = hdr.get()
                val reqId = hdr.int
                val opcode = hdr.short
                val _reserved = hdr.short
                val payloadLen = hdr.int

                val payload = ByteArray(payloadLen)
                if (payloadLen > 0) input.readFully(payload)

                try {
                    val replyPayload: ByteArray = when (opcode) {
                        OP_PING -> "PONG".toByteArray(StandardCharsets.UTF_8)
                        OP_DEVICE_INFO -> buildDeviceInfoJson()
                        OP_CAPTURE_ARENA -> serializeLiveArena(uiAuto)
                        OP_CAPTURE_SCREENSHOT -> capturePngScreenshot(uiAuto)
                        OP_SET_RECORD_MODE -> byteArrayOf(1)
                        else -> ByteArray(0)
                    }
                    writeFrame(output, opcode, reqId, FLAG_RESPONSE, replyPayload)
                } catch (t: Throwable) {
                    val err = (t.message ?: "daemon exception").toByteArray(StandardCharsets.UTF_8)
                    writeFrame(output, opcode, reqId, FLAG_RESPONSE or FLAG_ERROR, err)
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

    private fun buildDeviceInfoJson(): ByteArray {
        val sdk = android.os.Build.VERSION.SDK_INT
        val model = android.os.Build.MODEL.replace("\"", "")
        val json = """{"platform":"android","device_id":"$model","os_version":"API $sdk","screen_width":1080,"screen_height":2400,"agent_version":"0.1.0"}"""
        return json.toByteArray(StandardCharsets.UTF_8)
    }

    /**
     * Serializes all interactive windows (`AccessibilityWindowInfo` + `AccessibilityNodeInfo`)
     * directly into Oxium's contiguous 48-byte `FlatUiNode` ("OXUI") binary arena.
     */
    private fun serializeLiveArena(uiAuto: UiAutomation): ByteArray {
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

        val nodes = ArrayList<ByteBuffer>(256)
        val windows = uiAuto.windows
        var activePkgId = NONE_IDX

        fun traverse(node: AccessibilityNodeInfo, parentIdx: Int, layer: Int): Int {
            val myIdx = nodes.size
            val nodeBuf = ByteBuffer.allocate(48).order(ByteOrder.LITTLE_ENDIAN)
            nodes.add(nodeBuf)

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
            val role: Short = when {
                clsName == null -> 0
                clsName.contains("EditText") -> 5
                clsName.contains("Button") -> 3
                clsName.contains("Switch") -> 8
                clsName.contains("CheckBox") -> 9
                clsName.contains("ScrollView") || clsName.contains("RecyclerView") -> 7
                clsName.contains("ImageView") -> 6
                clsName.contains("TextView") -> 4
                else -> 2
            }

            // Captures Android resource-id, React Native testID, and Jetpack Compose testTag
            val testId = node.viewIdResourceName
            val label = node.contentDescription
            val text = node.text
            val hint = if (android.os.Build.VERSION.SDK_INT >= 26) node.hintText else null

            var firstChild = NONE_IDX
            var prevChildBuf: ByteBuffer? = null
            for (c in 0 until node.childCount) {
                val child = node.getChild(c) ?: continue
                val childIdx = traverse(child, myIdx, layer)
                if (firstChild == NONE_IDX) {
                    firstChild = childIdx
                }
                prevChildBuf?.putInt(8, childIdx) // patch next_sibling_idx
                prevChildBuf = nodes[childIdx]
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

        for (win in windows) {
            val root = win.root ?: continue
            if (activePkgId == NONE_IDX && root.packageName != null) {
                activePkgId = intern(root.packageName)
            }
            val layer = when (win.type) {
                AccessibilityWindowInfo.TYPE_INPUT_METHOD -> 3
                AccessibilityWindowInfo.TYPE_SYSTEM -> 2
                else -> 0
            }
            traverse(root, NONE_IDX, layer)
        }

        val totalSize = 32 + (nodes.size * 48) + (endOffsets.size * 4) + strBytes.size()
        val out = ByteBuffer.allocate(totalSize).order(ByteOrder.LITTLE_ENDIAN)
        out.put("OXUI".toByteArray(StandardCharsets.US_ASCII))
        out.putLong(SystemClock.uptimeMillis())
        out.putShort(1080)
        out.putShort(2400)
        out.putInt(activePkgId)
        out.putInt(nodes.size)
        out.putInt(endOffsets.size)
        out.putInt(strBytes.size())
        for (n in nodes) out.put(n.array())
        for (off in endOffsets) out.putInt(off)
        out.put(strBytes.toByteArray())
        return out.array()
    }

    private fun capturePngScreenshot(uiAuto: UiAutomation): ByteArray {
        val bmp = uiAuto.takeScreenshot() ?: return ByteArray(0)
        val out = ByteArrayOutputStream(65536)
        bmp.compress(Bitmap.CompressFormat.PNG, 90, out)
        bmp.recycle()
        return out.toByteArray()
    }

    @Suppress("unused")
    private fun injectTap(uiAuto: UiAutomation, x: Float, y: Float) {
        val downTime = SystemClock.uptimeMillis()
        val down = MotionEvent.obtain(downTime, downTime, MotionEvent.ACTION_DOWN, x, y, 0).apply {
            source = InputDevice.SOURCE_TOUCHSCREEN
        }
        uiAuto.injectInputEvent(down, true)
        down.recycle()

        val upTime = SystemClock.uptimeMillis() + 18L
        val up = MotionEvent.obtain(downTime, upTime, MotionEvent.ACTION_UP, x, y, 0).apply {
            source = InputDevice.SOURCE_TOUCHSCREEN
        }
        uiAuto.injectInputEvent(up, true)
        up.recycle()
    }
}
