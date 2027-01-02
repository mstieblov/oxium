package io.oxium;

/**
 * High-level device and UI driver mirroring Oxium's Python ({@code app}) and TypeScript APIs.
 */
public final class AppDriver {
    private final NativeSession session;

    AppDriver(NativeSession session) {
        this.session = session;
    }

    public NativeSession nativeSession() { return session; }

    // Selectors
    public ElementHandle id(String testId) { return new ElementHandle(session, Selector.testId(testId)); }
    public ElementHandle text(String exactText) { return new ElementHandle(session, Selector.text(exactText)); }
    public ElementHandle textContains(String substring) { return new ElementHandle(session, Selector.textContains(substring)); }
    public ElementHandle label(String label) { return new ElementHandle(session, Selector.label(label)); }
    public ElementHandle placeholder(String placeholder) { return new ElementHandle(session, Selector.placeholder(placeholder)); }
    public ElementHandle role(String role) { return new ElementHandle(session, Selector.role(role)); }
    public ElementHandle role(String role, String text) { return new ElementHandle(session, Selector.roleAndText(role, text)); }
    public ElementHandle locator(Selector selector) { return new ElementHandle(session, selector); }

    // Device metadata
    public String deviceId() { return session.deviceId(); }
    public String platform() { return session.platform(); }
    public String osVersion() { return session.osVersion(); }
    public int screenWidth() { return session.screenWidth(); }
    public int screenHeight() { return session.screenHeight(); }
    public String agentVersion() { return session.agentVersion(); }

    // Screenshots
    public byte[] screenshot() { return session.screenshot(null); }
    public byte[] screenshot(String savePath) { return session.screenshot(savePath); }
    public double compareScreenshotBaseline(String baselinePath, double maxDiffRatio) {
        return session.compareScreenshotBaseline(baselinePath, maxDiffRatio);
    }

    // Lifecycle & reporting
    public void beginTest(String testName) { session.beginTest(testName); }
    public String finishTest(boolean passed) { return session.finishTest(passed, null); }
    public String finishTest(boolean passed, String failureMessage) { return session.finishTest(passed, failureMessage); }
    public String[] flushSuiteReports() { return session.flushSuiteReports(); }

    // Device controls
    public void setAppearance(String mode) { session.setAppearance(mode); }
    public void setFontScale(float scale) { session.setFontScale(scale); }
    public void setLocale(String locale) { session.setLocale(locale); }
    public void setTimezone(String tz) { session.setTimezone(tz); }
    public void setLocation(double lat, double lon) { session.setLocation(lat, lon); }
    public void clearLocation() { session.clearLocation(); }
    public void sendPushNotification(String payloadJson, String appId) { session.sendPushNotification(payloadJson, appId); }
    public void openNotifications() { session.openNotifications(); }
    public void lockDevice() { session.lockDevice(); }
    public void unlockDevice() { session.unlockDevice(); }
    public void setBattery(int level, boolean charging) { session.setBattery(level, charging); }
    public void setConnectivity(Boolean wifi, Boolean cellular, Boolean airplane) { session.setConnectivity(wifi, cellular, airplane); }
    public void setBiometricEnrolled(boolean enrolled) { session.setBiometricEnrolled(enrolled); }
    public void biometricMatch(boolean success) { session.biometricMatch(success); }
    public void setClipboard(String text) { session.setClipboard(text); }
    public String getClipboard() { return session.getClipboard(); }
    public boolean isKeyboardVisible() { return session.isKeyboardVisible(); }
    public void hideKeyboard() { session.hideKeyboard(); }
    public String[] listContexts() { return session.listContexts(); }
    public void switchContext(String context) { session.switchContext(context); }

    // App management
    public void installApp(String appPath) { session.installApp(appPath); }
    public void launchApp() { session.launchApp(null); }
    public void launchApp(String appId) { session.launchApp(appId); }
    public void terminateApp() { session.terminateApp(null); }
    public void terminateApp(String appId) { session.terminateApp(appId); }
    public void clearAppState() { session.clearAppState(null); }
    public void clearAppState(String appId) { session.clearAppState(appId); }
    public void openDeepLink(String url) { session.openDeepLink(url); }
    public void grantPermission(String permission, String appId) { session.grantPermission(permission, appId); }
    public void revokePermission(String permission, String appId) { session.revokePermission(permission, appId); }
    public void resetPermissions(String appId, String service) { session.resetPermissions(appId, service); }
    public void setOrientation(String orientation) { session.setOrientation(orientation); }
    public String getOrientation() { return session.getOrientation(); }
    public void pushFile(String localPath, String remotePath, String appId) { session.pushFile(localPath, remotePath, appId); }
    public void pullFile(String remotePath, String localPath, String appId) { session.pullFile(remotePath, localPath, appId); }
    public String addMedia(String localPath, String remoteDir) { return session.addMedia(localPath, remoteDir); }
    public void sendToBackground(long durationMs, String appId) { session.sendToBackground(durationMs, appId); }
    public void activateApp(String appId) { session.activateApp(appId); }
    public void uninstallApp(String appId) { session.uninstallApp(appId); }
    public boolean isAppInstalled(String appId) { return session.isAppInstalled(appId); }
    public String getAppState(String appId) { return session.getAppState(appId); }

    // UiAutomation parity & recording
    public boolean performGlobalAction(String action) { return session.performGlobalAction(action); }
    public boolean clearCache() { return session.clearCache(); }
    public String findFocusJson(String kind) { return session.findFocusJson(kind); }
    public String setServiceConfigJson(String configJson) { return session.setServiceConfigJson(configJson); }
    public boolean waitForIdle(long idleTimeMs, long timeoutMs) { return session.waitForIdle(idleTimeMs, timeoutMs); }
    public boolean setRotation(String rotation) { return session.setRotation(rotation); }
    public String frameStatsJson(String op, int windowId) { return session.frameStatsJson(op, windowId); }
    public String takeAccessibilityEventsJson() { return session.takeAccessibilityEventsJson(); }
    public String executeAndWaitForEventJson(String filterJson, long timeoutMs, String selectorJson, String actionJson) {
        return session.executeAndWaitForEventJson(filterJson, timeoutMs, selectorJson, actionJson);
    }
    public void grantPermissionAsUser(String permission, int userId, String appId) {
        session.grantPermissionAsUser(permission, userId, appId);
    }
    public void revokePermissionAsUser(String permission, int userId, String appId) {
        session.revokePermissionAsUser(permission, userId, appId);
    }
    public String listDisplaysJson() { return session.listDisplaysJson(); }

    // Android Automotive OS (AAOS) multi-display & car_service controls
    public void setActiveDisplay(Integer displayId) {
        session.setActiveDisplay(displayId == null ? -1 : displayId);
    }
    public Integer getActiveDisplay() {
        int id = session.getActiveDisplay();
        return id < 0 ? null : id;
    }
    public void emulateDrivingState(String state) { session.emulateDrivingState(state); }
    public void injectCarRotary(boolean clockwise, int steps) { session.injectCarRotary(clockwise, steps); }
    public String getDistractionOptimizedActivitiesJson(String packageName) {
        return session.getDistractionOptimizedActivitiesJson(packageName);
    }

    public void startRecording() { session.startRecording(); }
    public void simulateVirtualTap(short x, short y) { session.simulateVirtualTap(x, y); }
    public String stopAndGenerateRecording(String testName) { return session.stopAndGenerateRecording(testName); }
}
