package io.oxium;

/**
 * Runtime exception raised by the Oxium Rust engine for transport, config, or lifecycle errors.
 */
public class OxiumException extends RuntimeException {
    private static final long serialVersionUID = 1L;

    public OxiumException(String message) {
        super(message);
    }

    public OxiumException(String message, Throwable cause) {
        super(message, cause);
    }
}
