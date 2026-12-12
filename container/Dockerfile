# The Node.js pin is single-sourced in `.nvmrc`; the Go, gomobile, and
# Android pins are single-sourced in `.toolchain.json`. Keep these ARGs
# and that file in sync (tests/release/toolchain.test.mjs enforces it).
# Build from the app root so `.toolchain.json` is in the context:
#   docker build -f container/Dockerfile -t hermes-ygg-builder .
ARG NODE_VERSION=26.14.0
ARG GO_VERSION=1.27.4
ARG GOMOBILE_VERSION=v0.0.0-20261210021432-8278c22f72ca
FROM golang:${GO_VERSION}-trixie AS go-toolchain
FROM node:${NODE_VERSION}-bookworm
ARG GOMOBILE_VERSION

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
  && rustup target add aarch64-linux-android \
  && chmod -R a+rwX /usr/local/cargo /usr/local/rustup \
  && rustc --version \
  && cargo --version \
  && node --version \
  && npm --version

# Go (for the Android node wrapper in android/yggstackmobile) and gomobile.
COPY --from=go-toolchain /usr/local/go /usr/local/go
ENV PATH=/usr/local/go/bin:$PATH

RUN GOBIN=/usr/local/bin go install golang.org/x/mobile/cmd/gomobile@${GOMOBILE_VERSION} \
  && gomobile version \
  && go version

ENV JAVA_HOME=/opt/java
ENV PATH=$JAVA_HOME/bin:$PATH

RUN mkdir -p "$JAVA_HOME" \
  && curl -fsSL "https://api.adoptium.net/v3/binary/latest/21/ga/linux/x64/jdk/hotspot/normal/eclipse" \
      -o /tmp/jdk.tgz \
  && tar -xzf /tmp/jdk.tgz -C "$JAVA_HOME" --strip-components=1 \
  && rm /tmp/jdk.tgz \
  && java -version

# Android pins come from `.toolchain.json`, the same single source CI reads.
COPY .toolchain.json /tmp/.toolchain.json

ENV ANDROID_HOME=/opt/android-sdk \
    ANDROID_SDK_ROOT=/opt/android-sdk \
    ANDROID_SDK_TOOLS_VERSION=15859902

# Quote the space-separated lists: unquoted, `ANDROID_PLATFORMS=24 37.0`
# sources as an assignment plus a `37.0` command and the install loop
# silently installs nothing.
RUN node -e "const t=require('/tmp/.toolchain.json');const lines=['ANDROID_NDK_VERSION='+t.androidNdk,'ANDROID_PLATFORMS=\"'+t.androidPlatforms.join(' ')+'\"','ANDROID_BUILD_TOOLS=\"'+t.androidBuildTools.join(' ')+'\"','NDK_HOME=/opt/android-sdk/ndk/'+t.androidNdk];require('fs').writeFileSync('/tmp/android.env',lines.join('\n')+'\n')"
ENV PATH=$ANDROID_HOME/cmdline-tools/latest/bin:$ANDROID_HOME/platform-tools:$PATH

RUN curl -fsSL "https://dl.google.com/android/repository/commandlinetools-linux-${ANDROID_SDK_TOOLS_VERSION}_latest.zip" \
      -o /tmp/commandlinetools.zip \
  && mkdir -p "$ANDROID_HOME/cmdline-tools" \
  && unzip -q /tmp/commandlinetools.zip -d "$ANDROID_HOME/cmdline-tools" \
  && mv "$ANDROID_HOME/cmdline-tools/cmdline-tools" "$ANDROID_HOME/cmdline-tools/latest" \
  && rm /tmp/commandlinetools.zip \
  && yes | "$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager" --licenses > /dev/null \
  && . /tmp/android.env \
  && for platform in $ANDROID_PLATFORMS; do \
       "$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager" "platforms;android-$platform" || exit 1; \
     done \
  && for build_tools in $ANDROID_BUILD_TOOLS; do \
       "$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager" "build-tools;$build_tools" || exit 1; \
     done \
  && "$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager" \
      "platform-tools" \
      "ndk;${ANDROID_NDK_VERSION}" \
  && chmod -R a+rwX "$ANDROID_HOME" \
  && /opt/android-sdk/cmdline-tools/latest/bin/sdkmanager --list_installed \
  && ls "$ANDROID_HOME/platforms"

ENV PATH=/opt/java/bin:/opt/android-sdk/cmdline-tools/latest/bin:/opt/android-sdk/platform-tools:/usr/local/go/bin:$PATH

# Fail the image build here rather than at the first gomobile bind.
RUN gomobile init

WORKDIR /work

CMD ["bash"]
