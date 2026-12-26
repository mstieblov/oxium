package io.oxium;

/**
 * Entry point for creating Oxium automation sessions from Java and Kotlin.
 */
public final class Oxium {
    private Oxium() {}

    public static OxiumSession connect() {
        return connect(null, null, null, null);
    }

    public static OxiumSession connect(String target) {
        return connect(target, null, null, null);
    }

    public static OxiumSession connect(String target, String configPath, String serialOrAddr, String reportDir) {
        return new OxiumSession(NativeSession.connect(target, configPath, serialOrAddr, reportDir));
    }

    public static OxiumSession connectVirtualLoopback() {
        return connect("virtual");
    }
}
