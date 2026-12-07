# The Node.js pin is single-sourced in `.nvmrc`; keep this ARG in sync with it.
ARG NODE_VERSION=26.14.0
FROM node:${NODE_VERSION}-bookworm

ENV DEBIAN_FRONTEND=noninteractive

RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential \
    curl \
    file \
    pkg-config \
    libssl-dev \
    libwebkit2gtk-4.1-dev \
    libgtk-3-dev \
    libayatana-appindicator3-dev \
    librsvg2-dev \
    patchelf \
    unzip \
  && rm -rf /var/lib/apt/lists/*

ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo
ENV PATH=/usr/local/cargo/bin:$PATH

RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
      | sh -s -- -y --profile minimal --default-toolchain stable \
  && rustup component add clippy rustfmt \
  && chmod -R a+rwX /usr/local/cargo /usr/local/rustup \
  && rustc --version \
  && cargo --version \
  && node --version \
  && npm --version

WORKDIR /work

CMD ["bash"]
