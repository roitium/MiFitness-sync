# Runtime-only image. Compile the linux/amd64 binary locally; deploy with
# .agents/skills/deploy-relay/scripts/deploy.py. Never compile Go on the server.
FROM gcr.io/distroless/static-debian12:nonroot
WORKDIR /data
COPY --chown=65532:65532 data /data
COPY --chown=65532:65532 kairo-relay /usr/local/bin/kairo-relay
ENV RELAY_ADDR=:8787 \
    RELAY_DB=/data/relay.db
EXPOSE 8787
VOLUME ["/data"]
ENTRYPOINT ["/usr/local/bin/kairo-relay"]
