# Multi-stage build (spec 07). Runtime image stays minimal and non-root.
FROM rust:1-slim AS build
WORKDIR /src
COPY . .
RUN cargo build --release -p myrias && strip target/release/myrias

FROM debian:bookworm-slim
RUN useradd --system --home /data myrias && mkdir -p /data && chown myrias /data
COPY --from=build /src/target/release/myrias /usr/local/bin/myrias
USER myrias
VOLUME ["/data"]
ENV MYRIAS_DATA_DIR=/data MYRIAS_BIND=0.0.0.0:8787
EXPOSE 8787
HEALTHCHECK --interval=10s --timeout=3s --retries=5 \
  CMD /usr/local/bin/myrias --help >/dev/null 2>&1 || exit 1
ENTRYPOINT ["/usr/local/bin/myrias"]
