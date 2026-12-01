FROM rust:1.88.0-bookworm@sha256:af306cfa71d987911a781c37b59d7d67d934f49684058f96cf72079c3626bfe0

# Network access is confined to acquisition/build, never the verification run.
RUN apt-get update && apt-get install -y --no-install-recommends python3 \
    && rm -rf /var/lib/apt/lists/* \
    && rustup component add --toolchain 1.88.0 rustfmt clippy \
    && useradd --uid 10001 --create-home verifier
ENV CARGO_HOME=/opt/dutkit-cargo CARGO_TARGET_DIR=/work/target
WORKDIR /work
COPY snapshot/ /work/
# The gate enumerates files using Git. This is a new, metadata-free index, not
# the host repository, its history, remotes, hooks, credentials or configuration.
RUN git init -q && git add . \
    && cargo fetch --locked \
    && chown -R verifier:verifier /work /opt/dutkit-cargo
USER 10001:10001
ENV CARGO_NET_OFFLINE=true
CMD ["python3", ".agents/scripts/check.py"]
