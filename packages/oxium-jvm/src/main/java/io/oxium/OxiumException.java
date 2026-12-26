package io.oxium;

/**
 * Runtime exception raised by the Oxium Rust engine for transport, config, or lifecycle errors.
 */
public class OxiumException extends RuntimeException {
    public OxiumException(String message) {
        super(message);
    }

    public OxiumException(String message, Throwable cause) {
        super(message, cause);
    }
}
