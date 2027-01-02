# Multi-stage build (spec 07). Runtime image stays minimal and non-root.
FROM rust:1-slim@sha256:80ef3a39857119e38e07dec5b547e64e0834a0454a94786fd3b4addf82d18f97 AS build
WORKDIR /src
COPY . .
RUN cargo build --release -p myrias && strip target/release/myrias

FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c
RUN useradd --system --home /data myrias && mkdir -p /data && chown myrias /data
COPY --from=build /src/target/release/myrias /usr/local/bin/myrias
USER myrias
VOLUME ["/data"]
ENV MYRIAS_DATA_DIR=/data MYRIAS_BIND=0.0.0.0:8787
EXPOSE 8787
HEALTHCHECK --interval=10s --timeout=3s --retries=5 \
  CMD /usr/local/bin/myrias --healthcheck
ENTRYPOINT ["/usr/local/bin/myrias"]
