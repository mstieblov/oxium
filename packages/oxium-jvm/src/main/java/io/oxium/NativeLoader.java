package io.oxium;

import java.io.IOException;
import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardCopyOption;

/**
 * Loads the {@code oxium_jvm} native JNI library with zero external runtime dependencies.
 *
 * <p>Resolution order:
 * <ol>
 *   <li>System property {@code oxium.native.path}</li>
 *   <li>Environment variable {@code OXIUM_NATIVE_PATH}</li>
 *   <li>Bundled classpath resource under {@code /native/<os>-<arch>/<libname>}</li>
 *   <li>Standard {@link System#loadLibrary(String)} lookup</li>
 * </ol>
 */
final class NativeLoader {
    private static volatile boolean loaded = false;

    private NativeLoader() {}

    static void ensureLoaded() {
        if (loaded) {
            return;
        }
        synchronized (NativeLoader.class) {
            if (loaded) {
                return;
            }
            String explicit = System.getProperty("oxium.native.path");
            if (explicit == null || explicit.isBlank()) {
                explicit = System.getenv("OXIUM_NATIVE_PATH");
            }
            if (explicit != null && !explicit.isBlank()) {
                System.load(Path.of(explicit).toAbsolutePath().toString());
                loaded = true;
                return;
            }

            String libName = System.mapLibraryName("oxium_jvm");
            String resourcePath = "/native/" + osArchDir() + "/" + libName;
            try (InputStream in = NativeLoader.class.getResourceAsStream(resourcePath)) {
                if (in != null) {
                    Path temp = Files.createTempFile("oxium_jvm-", "-" + libName);
                    temp.toFile().deleteOnExit();
                    Files.copy(in, temp, StandardCopyOption.REPLACE_EXISTING);
                    System.load(temp.toAbsolutePath().toString());
                    loaded = true;
                    return;
                }
            } catch (IOException ignored) {
                // Fall back to System.loadLibrary below.
            }

            System.loadLibrary("oxium_jvm");
            loaded = true;
        }
    }

    private static String osArchDir() {
        String os = System.getProperty("os.name", "").toLowerCase();
        String arch = System.getProperty("os.arch", "").toLowerCase();
        String osKey = os.contains("win") ? "win32" : (os.contains("mac") || os.contains("darwin") ? "darwin" : "linux");
        String archKey = (arch.contains("aarch64") || arch.contains("arm64")) ? "arm64" : "x64";
        return osKey + "-" + archKey;
    }
}
