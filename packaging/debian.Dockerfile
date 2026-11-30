FROM rust:1.100-bookworm@sha256:75d26c23c24cc6ea1cdabf0714a6bff8fd7bf3248716043fd7ae86dac7f41b94

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        bubblewrap fonts-dejavu-core libsdl2-dev libsdl2-ttf-dev pkg-config util-linux \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /apollo-src
