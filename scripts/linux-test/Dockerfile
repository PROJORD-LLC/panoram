# Ubuntu 24.04 with what Panoram's Linux build and tests need: the same system libraries as the
# release and platform-tests workflows (cmake and nasm build SVT-AV1, av1/build.rs, and git fetches
# it), plus ffmpeg and GStreamer for the clip tests, and rsync to copy the source in.
FROM ubuntu:24.04
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl build-essential \
      pkg-config clang libclang-dev libasound2-dev libspeechd-dev libxcb1-dev libxcb-randr0-dev \
      libxcb-shm0-dev libxrandr-dev libxkbcommon-dev libxi-dev libxtst-dev libx11-dev libdbus-1-dev \
      libpipewire-0.3-dev libspa-0.2-dev libwayland-dev libegl-dev libgbm-dev libgl-dev xvfb xauth dbus rsync \
      cmake nasm git \
      ffmpeg gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly gstreamer1.0-libav \
    && rm -rf /var/lib/apt/lists/*
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
ENV PATH=/root/.cargo/bin:$PATH
WORKDIR /src
