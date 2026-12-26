# Minimal multi-arch Alpine image packaging the prebuilt static musl `oxium` CLI.
# Build context expects prebuilt binaries at:
#   linux/amd64/oxium
#   linux/arm64/oxium
# See .github/workflows/release.yml (`publish-docker`) and docs/ci/github-actions.mdx.

FROM alpine:3.21

ARG TARGETOS=linux
ARG TARGETARCH=amd64

LABEL org.opencontainers.image.title="oxium" \
      org.opencontainers.image.description="Deterministic mobile UI & network automation CLI (static musl build on Alpine)" \
      org.opencontainers.image.source="https://github.com/mstieblov/oxium" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0"

COPY ${TARGETOS}/${TARGETARCH}/oxium /usr/local/bin/oxium

RUN apk add --no-cache ca-certificates \
    && chmod 0755 /usr/local/bin/oxium \
    && addgroup -g 10001 -S oxium \
    && adduser -u 10001 -S -G oxium -h /workspace oxium

WORKDIR /workspace
USER oxium

ENTRYPOINT ["/usr/local/bin/oxium"]
CMD ["--help"]
