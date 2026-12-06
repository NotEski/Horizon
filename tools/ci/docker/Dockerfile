# The images the Docker runners use (docs/ci-runners.md), built on each machine by its setup script, never pulled:
#   docker build --target checks -t horizon-ci/checks:1 tools/ci/docker   # the CI VPS: verify's parts, crate checks
#   docker build --target game -t horizon-ci/game:1 tools/ci/docker       # playhorizon: the vanilla harnesses
# Release builds use none of these: they start from a plain ubuntu:22.04 (.gitlab/ci/templates.yml, .release-linux).
# Bump the tag (and the templates' `image:`) when a job needs something new, so a machine with the old image fails
# loudly instead of running without it.

# Python 3.13 on Debian bookworm (its compilers and headers included), the libraries the game and the launcher link
# against, and Rust: stable with clippy and rustfmt, and the pinned toolchain the Nightly builds with
# (tools/ci/rust-version, passed as RUST_VERSION). The toolchains live in the image; jobs keep their cargo home and
# build folders on the runner's /cache volume.
FROM python:3.13-bookworm AS checks
ARG RUST_VERSION
RUN apt-get update \
 && apt-get install -y --no-install-recommends jq zstd xz-utils file mold pkg-config libasound2-dev libudev-dev \
      libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev libfontconfig-dev libvulkan-dev \
 && rm -rf /var/lib/apt/lists/*
ENV RUSTUP_HOME=/usr/local/rustup PATH=/usr/local/cargo/bin:$PATH
RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
      | CARGO_HOME=/usr/local/cargo sh -s -- -y --no-modify-path --profile minimal --default-toolchain stable \
          -c clippy -c rustfmt \
 && CARGO_HOME=/usr/local/cargo rustup toolchain install "${RUST_VERSION:?build with --build-arg RUST_VERSION=<tools/ci/rust-version>}" \
      --profile minimal -c clippy -c rustfmt -c rust-src -t wasm32-unknown-unknown \
 && rustup set auto-self-update disable \
 && chmod -R a+rwX /usr/local/rustup \
 && git config --system --add safe.directory '*'

# The harnesses: the JDK research-lock.json pins (java_major), Mesa's software Vulkan (lavapipe) and Xvfb for the
# game's windowed runs (tools/ci/gitlab/screen.sh).
FROM checks AS game
COPY --from=eclipse-temurin:25-jdk /opt/java/openjdk /opt/java/openjdk
ENV JAVA_HOME=/opt/java/openjdk
RUN apt-get update \
 && apt-get install -y --no-install-recommends mesa-vulkan-drivers xvfb x11-utils libgl1 \
 && rm -rf /var/lib/apt/lists/*
