ARG NODE_IMAGE=node:22-alpine
ARG RUST_IMAGE=rust:1-bookworm
ARG RUNTIME_IMAGE=debian:bookworm-slim

# Browser assets are identical on amd64 and arm64. Run Node on the builder.
FROM --platform=$BUILDPLATFORM ${NODE_IMAGE} AS ui
WORKDIR /src
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
RUN npm install -g pnpm@10.6.5 && pnpm fetch --frozen-lockfile
COPY tsconfig.base.json ./
COPY packages packages
COPY apps/cloudnotes apps/cloudnotes
RUN pnpm install --offline --frozen-lockfile && pnpm build

FROM ${RUST_IMAGE} AS backend
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
COPY apps/server apps/server
# Cargo resolves workspace manifests even when the desktop target isn't built.
COPY apps/cloudnotes/src-tauri/Cargo.toml apps/cloudnotes/src-tauri/Cargo.toml
COPY apps/cloudnotes/src-tauri/src/lib.rs apps/cloudnotes/src-tauri/src/lib.rs
RUN cargo build --release --locked -p cloudnotes-server && strip target/release/cloudnotes-server

FROM ${RUNTIME_IMAGE}
LABEL org.opencontainers.image.title="CloudNotes Server" \
      org.opencontainers.image.description="CloudNotes Web and client API with persistent storage under /data"
WORKDIR /app
RUN mkdir /data && chown 10001:10001 /data && chmod 700 /data
COPY --from=backend /src/target/release/cloudnotes-server /app/cloudnotes-server
COPY --from=ui /src/apps/cloudnotes/dist /app/public
ENV CLOUDNOTES_DATA_DIR=/data CLOUDNOTES_STATIC_DIR=/app/public CLOUDNOTES_BIND=0.0.0.0:8080
USER 10001:10001
VOLUME ["/data"]
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=5s --retries=3 \
  CMD ["bash", "-ec", "exec 3<>/dev/tcp/127.0.0.1/8080; printf 'GET /healthz HTTP/1.0\\r\\nHost: localhost\\r\\n\\r\\n' >&3; grep -q '^HTTP/1.[01] 200' <&3"]
ENTRYPOINT ["/app/cloudnotes-server"]
