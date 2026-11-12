# The server's image: one binary, one volume at /data, listening on 8080.
#
# Build from the directory that holds both checkouts (the core's crates are
# path dependencies until they are published):
#   docker build -f dispatch-server/Dockerfile -t dispatch-server .
FROM rust:1.99.1-slim-bookworm AS build
WORKDIR /src
COPY dispatch-core/ dispatch-core/
COPY dispatch-server/ dispatch-server/
WORKDIR /src/dispatch-server
RUN cargo build --release --locked --bin dispatch-server

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 --home-dir /data dispatch \
    && mkdir /data && chown dispatch /data
COPY --from=build /src/dispatch-server/target/release/dispatch-server /usr/local/bin/dispatch-server
USER dispatch
ENV DATA_DIR=/data BIND=0.0.0.0 PORT=8080
VOLUME /data
EXPOSE 8080
CMD ["dispatch-server", "serve"]
