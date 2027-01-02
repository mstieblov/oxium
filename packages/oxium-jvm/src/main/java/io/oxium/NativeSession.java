package io.oxium;

import java.util.concurrent.atomic.AtomicLong;

/**
 * Thin {@link AutoCloseable} JNI wrapper over a Rust {@code oxium_core::OxiumSession}.
 * Zero business logic lives in this class.
 */
public final class NativeSession implements AutoCloseable {
    static {
        NativeLoader.ensureLoaded();
    }

    private final AtomicLong handle;

    private NativeSession(long handle) {
        this.handle = new AtomicLong(handle);
    }

    public static NativeSession connect(
            String target,
            String configPath,
            String serialOrAddr,
            String reportDir
    ) {
        long ptr = nativeConnect(target, configPath, serialOrAddr, reportDir);
        return new NativeSession(ptr);
    }

    private long requireHandle() {
        long ptr = handle.get();
        if (ptr == 0L) {
            throw new OxiumException("Oxium session is closed");
        }
        return ptr;
    }

    @Override
    public void close() {
        long ptr = handle.getAndSet(0L);
        if (ptr != 0L) {
            nativeClose(ptr);
        }
    }

    // Metadata
    public String deviceId() { return nativeDeviceId(requireHandle()); }
    public String platform() { return nativePlatform(requireHandle()); }
    public String osVersion() { return nativeOsVersion(requireHandle()); }
    public int screenWidth() { return nativeScreenWidth(requireHandle()); }
    public int screenHeight() { return nativeScreenHeight(requireHandle()); }
    public String agentVersion() { return nativeAgentVersion(requireHandle()); }
    public String proxyUrl() { return nativeProxyUrl(requireHandle()); }

    // Actions & expectations
    public String actJson(String selectorJson, String actionJson, long timeoutMs) {
        return nativeActJson(requireHandle(), selectorJson, actionJson, timeoutMs);
    }

    public void expectNetworkJson(String expectationJson, long timeoutMs) {
        nativeExpectNetworkJson(requireHandle(), expectationJson, timeoutMs);
    }

    public byte[] screenshot(String savePath) {
        return nativeScreenshot(requireHandle(), savePath);
    }

    public String queryElementJson(String selectorJson) {
        return nativeQueryElementJson(requireHandle(), selectorJson);
    }

    // Reporting & lifecycle
    public void beginTest(String testName) {
        nativeBeginTest(requireHandle(), testName);
    }

    public String finishTest(boolean passed, String failureMessage) {
        return nativeFinishTest(requireHandle(), passed, failureMessage);
    }

    public String[] flushSuiteReports() {
        return nativeFlushSuiteReports(requireHandle());
    }

    // NetMock
    public String registerStubJson(String mappingJson) {
        return nativeRegisterStubJson(requireHandle(), mappingJson);
    }

    public int loadWiremockDir(String dirPath) {
        return nativeLoadWiremockDir(requireHandle(), dirPath);
    }

    public long stubCallCount(String stubId) {
        return nativeStubCallCount(requireHandle(), stubId);
    }

    public String capturedExchangesJson() {
        return nativeCapturedExchangesJson(requireHandle());
    }

    public String registerWsChannel(String urlPath, String host) {
        return nativeRegisterWsChannel(requireHandle(), urlPath, host);
    }

    public void wsPushText(String channelId, String text) {
        nativeWsPushText(requireHandle(), channelId, text);
    }

    public void wsAddAutoReply(String channelId, String matchSubstring, String replyPayload) {
        nativeWsAddAutoReply(requireHandle(), channelId, matchSubstring, replyPayload);
    }

    public void wsClose(String channelId) {
        nativeWsClose(requireHandle(), channelId);
    }

    public String capturedWsFramesJson() {
        return nativeCapturedWsFramesJson(requireHandle());
    }

    public void setNetworkMode(String mode) {
        nativeSetNetworkMode(requireHandle(), mode);
    }

    public void setNetworkConditions(
            boolean offline,
            long latencyMs,
            int downloadKbps,
            int uploadKbps,
            int packetLossPercent
    ) {
        nativeSetNetworkConditions(requireHandle(), offline, latencyMs, downloadKbps, uploadKbps, packetLossPercent);
    }

    public void clearNetworkConditions() {
        nativeClearNetworkConditions(requireHandle());
    }

    public void resetTestScope() {
        nativeResetTestScope(requireHandle());
    }

    public void addPassthroughHost(String hostPattern) {
        nativeAddPassthroughHost(requireHandle(), hostPattern);
    }

    public void addIdleIgnoreUrl(String pattern) {
        nativeAddIdleIgnoreUrl(requireHandle(), pattern);
    }

    // Device controls
    public void setAppearance(String mode) { nativeSetAppearance(requireHandle(), mode); }
    public void setFontScale(float scale) { nativeSetFontScale(requireHandle(), scale); }
    public void setLocale(String locale) { nativeSetLocale(requireHandle(), locale); }
    public void setTimezone(String tz) { nativeSetTimezone(requireHandle(), tz); }
    public void setLocation(double lat, double lon) { nativeSetLocation(requireHandle(), lat, lon); }
    public void clearLocation() { nativeClearLocation(requireHandle()); }
    public void sendPushNotification(String payloadJson, String appId) { nativeSendPushNotification(requireHandle(), payloadJson, appId); }
    public void openNotifications() { nativeOpenNotifications(requireHandle()); }
    public void lockDevice() { nativeLockDevice(requireHandle()); }
    public void unlockDevice() { nativeUnlockDevice(requireHandle()); }
    public void setBattery(int level, boolean charging) { nativeSetBattery(requireHandle(), level, charging); }

    public void setConnectivity(Boolean wifi, Boolean cellular, Boolean airplane) {
        nativeSetConnectivity(
                requireHandle(),
                wifi == null ? -1 : (wifi ? 1 : 0),
                cellular == null ? -1 : (cellular ? 1 : 0),
                airplane == null ? -1 : (airplane ? 1 : 0)
        );
    }

    public void setBiometricEnrolled(boolean enrolled) { nativeSetBiometricEnrolled(requireHandle(), enrolled); }
    public void biometricMatch(boolean success) { nativeBiometricMatch(requireHandle(), success); }
    public void setClipboard(String text) { nativeSetClipboard(requireHandle(), text); }
    public String getClipboard() { return nativeGetClipboard(requireHandle()); }
    public boolean isKeyboardVisible() { return nativeIsKeyboardVisible(requireHandle()); }
    public void hideKeyboard() { nativeHideKeyboard(requireHandle()); }
    public String[] listContexts() { return nativeListContexts(requireHandle()); }
    public void switchContext(String context) { nativeSwitchContext(requireHandle(), context); }

    public double compareScreenshotBaseline(String baselinePath, double maxDiffRatio) {
        return nativeCompareScreenshotBaseline(requireHandle(), baselinePath, maxDiffRatio);
    }

    // App lifecycle, permissions, orientation, files & media
    public void installApp(String appPath) { nativeInstallApp(requireHandle(), appPath); }
    public void launchApp(String appId) { nativeLaunchApp(requireHandle(), appId); }
    public void terminateApp(String appId) { nativeTerminateApp(requireHandle(), appId); }
    public void clearAppState(String appId) { nativeClearAppState(requireHandle(), appId); }
    public void openDeepLink(String url) { nativeOpenDeepLink(requireHandle(), url); }
    public void grantPermission(String permission, String appId) { nativeGrantPermission(requireHandle(), permission, appId); }
    public void revokePermission(String permission, String appId) { nativeRevokePermission(requireHandle(), permission, appId); }
    public void resetPermissions(String appId, String service) { nativeResetPermissions(requireHandle(), appId, service); }
    public void setOrientation(String orientation) { nativeSetOrientation(requireHandle(), orientation); }
    public String getOrientation() { return nativeGetOrientation(requireHandle()); }
    public void pushFile(String localPath, String remotePath, String appId) { nativePushFile(requireHandle(), localPath, remotePath, appId); }
    public void pullFile(String remotePath, String localPath, String appId) { nativePullFile(requireHandle(), remotePath, localPath, appId); }
    public String addMedia(String localPath, String remoteDir) { return nativeAddMedia(requireHandle(), localPath, remoteDir); }
    public void sendToBackground(long durationMs, String appId) { nativeSendToBackground(requireHandle(), durationMs, appId); }
    public void activateApp(String appId) { nativeActivateApp(requireHandle(), appId); }
    public void uninstallApp(String appId) { nativeUninstallApp(requireHandle(), appId); }
    public boolean isAppInstalled(String appId) { return nativeIsAppInstalled(requireHandle(), appId); }
    public String getAppState(String appId) { return nativeGetAppState(requireHandle(), appId); }

    // UiAutomation parity & recording
    public boolean performGlobalAction(String action) { return nativePerformGlobalAction(requireHandle(), action); }
    public boolean clearCache() { return nativeClearCache(requireHandle()); }
    public String findFocusJson(String kind) { return nativeFindFocusJson(requireHandle(), kind); }
    public String setServiceConfigJson(String configJson) { return nativeSetServiceConfigJson(requireHandle(), configJson); }
    public boolean waitForIdle(long idleTimeMs, long timeoutMs) { return nativeWaitForIdle(requireHandle(), idleTimeMs, timeoutMs); }
    public boolean setRotation(String rotation) { return nativeSetRotation(requireHandle(), rotation); }
    public String frameStatsJson(String op, int windowId) { return nativeFrameStatsJson(requireHandle(), op, windowId); }

    public String executeAndWaitForEventJson(
            String filterJson,
            long timeoutMs,
            String selectorJson,
            String actionJson
    ) {
        return nativeExecuteAndWaitForEventJson(requireHandle(), filterJson, timeoutMs, selectorJson, actionJson);
    }

    public String takeAccessibilityEventsJson() { return nativeTakeAccessibilityEventsJson(requireHandle()); }
    public String listDisplaysJson() { return nativeListDisplaysJson(requireHandle()); }
    public void setActiveDisplay(int displayId) { nativeSetActiveDisplay(requireHandle(), displayId); }
    public int getActiveDisplay() { return nativeGetActiveDisplay(requireHandle()); }
    public void emulateDrivingState(String state) { nativeEmulateDrivingState(requireHandle(), state); }
    public void injectCarRotary(boolean clockwise, int steps) { nativeInjectCarRotary(requireHandle(), clockwise, steps); }
    public String getDistractionOptimizedActivitiesJson(String packageName) {
        return nativeGetDistractionOptimizedActivitiesJson(requireHandle(), packageName);
    }
    public void grantPermissionAsUser(String permission, int userId, String appId) { nativeGrantPermissionAsUser(requireHandle(), permission, userId, appId); }
    public void revokePermissionAsUser(String permission, int userId, String appId) { nativeRevokePermissionAsUser(requireHandle(), permission, userId, appId); }
    public void startRecording() { nativeStartRecording(requireHandle()); }
    public void simulateVirtualTap(short x, short y) { nativeSimulateVirtualTap(requireHandle(), x, y); }
    public String stopAndGenerateRecording(String testName) { return nativeStopAndGenerateRecording(requireHandle(), testName); }

    // JNI declarations
    private static native long nativeConnect(String target, String configPath, String serialOrAddr, String reportDir);
    private static native void nativeClose(long handle);
    private static native String nativeDeviceId(long handle);
    private static native String nativePlatform(long handle);
    private static native String nativeOsVersion(long handle);
    private static native int nativeScreenWidth(long handle);
    private static native int nativeScreenHeight(long handle);
    private static native String nativeAgentVersion(long handle);
    private static native String nativeProxyUrl(long handle);
    private static native String nativeActJson(long handle, String selectorJson, String actionJson, long timeoutMs);
    private static native void nativeExpectNetworkJson(long handle, String expectationJson, long timeoutMs);
    private static native byte[] nativeScreenshot(long handle, String savePath);
    private static native String nativeQueryElementJson(long handle, String selectorJson);
    private static native void nativeBeginTest(long handle, String testName);
    private static native String nativeFinishTest(long handle, boolean passed, String failureMessage);
    private static native String[] nativeFlushSuiteReports(long handle);
    private static native String nativeRegisterStubJson(long handle, String mappingJson);
    private static native int nativeLoadWiremockDir(long handle, String dirPath);
    private static native long nativeStubCallCount(long handle, String stubId);
    private static native String nativeCapturedExchangesJson(long handle);
    private static native String nativeRegisterWsChannel(long handle, String urlPath, String host);
    private static native void nativeWsPushText(long handle, String channelId, String text);
    private static native void nativeWsAddAutoReply(long handle, String channelId, String matchSubstring, String replyPayload);
    private static native void nativeWsClose(long handle, String channelId);
    private static native String nativeCapturedWsFramesJson(long handle);
    private static native void nativeSetNetworkMode(long handle, String mode);
    private static native void nativeSetNetworkConditions(long handle, boolean offline, long latencyMs, int downloadKbps, int uploadKbps, int packetLossPercent);
    private static native void nativeClearNetworkConditions(long handle);
    private static native void nativeResetTestScope(long handle);
    private static native void nativeAddPassthroughHost(long handle, String hostPattern);
    private static native void nativeAddIdleIgnoreUrl(long handle, String pattern);
    private static native void nativeSetAppearance(long handle, String mode);
    private static native void nativeSetFontScale(long handle, float scale);
    private static native void nativeSetLocale(long handle, String locale);
    private static native void nativeSetTimezone(long handle, String tz);
    private static native void nativeSetLocation(long handle, double lat, double lon);
    private static native void nativeClearLocation(long handle);
    private static native void nativeSendPushNotification(long handle, String payloadJson, String appId);
    private static native void nativeOpenNotifications(long handle);
    private static native void nativeLockDevice(long handle);
    private static native void nativeUnlockDevice(long handle);
    private static native void nativeSetBattery(long handle, int level, boolean charging);
    private static native void nativeSetConnectivity(long handle, int wifi, int cellular, int airplane);
    private static native void nativeSetBiometricEnrolled(long handle, boolean enrolled);
    private static native void nativeBiometricMatch(long handle, boolean success);
    private static native void nativeSetClipboard(long handle, String text);
    private static native String nativeGetClipboard(long handle);
    private static native boolean nativeIsKeyboardVisible(long handle);
    private static native void nativeHideKeyboard(long handle);
    private static native String[] nativeListContexts(long handle);
    private static native void nativeSwitchContext(long handle, String context);
    private static native double nativeCompareScreenshotBaseline(long handle, String baselinePath, double maxDiffRatio);
    private static native void nativeInstallApp(long handle, String appPath);
    private static native void nativeLaunchApp(long handle, String appId);
    private static native void nativeTerminateApp(long handle, String appId);
    private static native void nativeClearAppState(long handle, String appId);
    private static native void nativeOpenDeepLink(long handle, String url);
    private static native void nativeGrantPermission(long handle, String permission, String appId);
    private static native void nativeRevokePermission(long handle, String permission, String appId);
    private static native void nativeResetPermissions(long handle, String appId, String service);
    private static native void nativeSetOrientation(long handle, String orientation);
    private static native String nativeGetOrientation(long handle);
    private static native void nativePushFile(long handle, String localPath, String remotePath, String appId);
    private static native void nativePullFile(long handle, String remotePath, String localPath, String appId);
    private static native String nativeAddMedia(long handle, String localPath, String remoteDir);
    private static native void nativeSendToBackground(long handle, long durationMs, String appId);
    private static native void nativeActivateApp(long handle, String appId);
    private static native void nativeUninstallApp(long handle, String appId);
    private static native boolean nativeIsAppInstalled(long handle, String appId);
    private static native String nativeGetAppState(long handle, String appId);
    private static native boolean nativePerformGlobalAction(long handle, String action);
    private static native boolean nativeClearCache(long handle);
    private static native String nativeFindFocusJson(long handle, String kind);
    private static native String nativeSetServiceConfigJson(long handle, String configJson);
    private static native boolean nativeWaitForIdle(long handle, long idleTimeMs, long timeoutMs);
    private static native boolean nativeSetRotation(long handle, String rotation);
    private static native String nativeFrameStatsJson(long handle, String op, int windowId);
    private static native String nativeExecuteAndWaitForEventJson(long handle, String filterJson, long timeoutMs, String selectorJson, String actionJson);
    private static native String nativeTakeAccessibilityEventsJson(long handle);
    private static native String nativeListDisplaysJson(long handle);
    private static native void nativeSetActiveDisplay(long handle, int displayId);
    private static native int nativeGetActiveDisplay(long handle);
    private static native void nativeEmulateDrivingState(long handle, String state);
    private static native void nativeInjectCarRotary(long handle, boolean clockwise, int steps);
    private static native String nativeGetDistractionOptimizedActivitiesJson(long handle, String packageName);
    private static native void nativeGrantPermissionAsUser(long handle, String permission, int userId, String appId);
    private static native void nativeRevokePermissionAsUser(long handle, String permission, int userId, String appId);
    private static native void nativeStartRecording(long handle);
    private static native void nativeSimulateVirtualTap(long handle, short x, short y);
    private static native String nativeStopAndGenerateRecording(long handle, String testName);
}
