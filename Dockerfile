# syntax=docker/dockerfile:1

FROM ubuntu:24.04 AS usac-auth-demo

ARG CLEAN_ARTIFACTS=0
ENV DEBIAN_FRONTEND=noninteractive

RUN apt-get update                       \
    && apt-get install -y --fix-missing  \
        build-essential                  \
        pkg-config                       \
        git                              \
        curl                             \
        ca-certificates                  \
        wget                             \
        python3-pip                      \
        gdb                              \
        flex                             \
        bison                            \
        cmake                            \
        nasm                             \
        gettext                          \
        libtool                          \
        autoconf                         \
        automake                         \
        libgstreamer1.0-dev              \
        libgstreamer-plugins-base1.0-dev \
        libgstreamer-plugins-good1.0-dev \
        libgstreamer-plugins-bad1.0-dev  \
        libglib2.0-dev                   \
        libssl-dev                       \
        openssl                          \
        graphviz                         \
        gstreamer1.0-tools               \
        gstreamer1.0-plugins-base        \
        gstreamer1.0-plugins-good        \
        gstreamer1.0-plugins-bad         \
        gstreamer1.0-plugins-ugly        \
        gstreamer1.0-x                   \
        v4l-utils                        \
        libavcodec-dev                   \
        libavformat-dev                  \
        libavutil-dev                    \
        libavfilter-dev                  \
        libswscale-dev                   \
        libx264-dev                      \
        libx265-dev                      \
        libvpx-dev                       \
        libopus-dev                      \
        libsoundtouch-dev                \
        libsrt-openssl-dev               \
        libsrtp2-dev                     \
        libnice-dev                      \
        libgtk-4-dev                     \
        libva-dev                        \
        libpulse-dev                     \
    && rm -rf /var/lib/apt/lists/*       ;

RUN pip3 install --upgrade --break-system-packages meson ninja

RUN curl https://sh.rustup.rs -sSf | sh -s -- -y
ENV PATH="/root/.cargo/bin:${PATH}"

# exhale
WORKDIR /opt/ecodis
RUN git clone https://gitlab.com/ecodis/exhale --branch=v1.2.2 \
    && cd exhale                                               \
    && make release                                            \
    && cp bin/exhale /usr/bin                                  ;

# gstreamer
ADD https://gitlab.freedesktop.org/gstreamer/gstreamer.git#main \
        /opt/fluendo/gstreamer
WORKDIR /opt/fluendo/gstreamer
RUN meson setup build --prefix=/usr/local --buildtype=release    \
        -Dgpl=enabled                                            \
        -Dgst-plugins-bad:videoparsers=enabled                   \
        -Dgst-plugins-bad:x265=enabled                           \
        -Dgst-plugins-bad:va=enabled                             \
        -Dgst-plugins-bad:nvcodec=disabled                       \
        -Dgst-plugins-bad:soundtouch=enabled                     \
        -Dgst-plugins-good:pulse=enabled                         \
        -Dlibav=enabled                                          \
        -Dgstreamer:tools=enabled                                \
    && ninja -C build                                            \
    && ninja -C build install                                    \
    && ldconfig                                                  \
    && if [ ${CLEAN_ARTIFACTS} = 1 ]; then rm -rf build; fi      ;

# gst-plugins-rs with generic gkt
COPY patch /tmp/patch
ADD https://github.com/fluendo/gst-plugins-rs.git#usac-authenticity \
        /opt/fluendo/gst-plugins-rs
WORKDIR /opt/fluendo/gst-plugins-rs
RUN for p in /tmp/patch/gst-plugins-rs/*.patch; do                  \
        echo "applying $p"                                          \
        && patch -p1 -d /opt/fluendo/gst-plugins-rs < "$p";         \
    done                                                            \
    && cargo build --release                                        \
        -p gst-plugin-gtk4                                          \
        -p gst-plugin-audiomediaauth                                \
        -p gst-plugin-dsc                                           \
    && cp                                                           \
        target/release/libgstgtk4.so                                \
        target/release/libgstaudiomediaauth.so                      \
        target/release/libgstdsc.so                                 \
        /usr/local/lib/x86_64-linux-gnu/gstreamer-1.0/              \
    && if [ ${CLEAN_ARTIFACTS} = 1 ]; then rm -rf target; fi        ;


ENV GST_PLUGIN_PATH="/usr/local/lib/x86_64-linux-gnu/gstreamer-1.0"
ENV LD_LIBRARY_PATH="/usr/local/lib/x86_64-linux-gnu:/usr/local/lib:/usr/lib/x86_64-linux-gnu:${LD_LIBRARY_PATH}"
ENV PKG_CONFIG_PATH="/usr/local/lib/x86_64-linux-gnu/pkgconfig:${PKG_CONFIG_PATH}"


WORKDIR /root/usac-demo

ARG DEVELOPER_TOOLS=1
RUN if [ ${DEVELOPER_TOOLS} = 1 ]; then                                                  \
        apt update && apt install -y vim tmux tmuxinator && rm -rf /var/lib/apt/lists/*; \
    fi                                                                                   ;

# Bake dependencies in this layer for faster recompilations on changed files
COPY Cargo.toml Cargo.lock ./
RUN mkdir src                            \
    && echo "fn main() {}" > src/main.rs \
    && cargo build --release             ;

# Copy project and ensure main is newer than stub introduced above
COPY . .
RUN touch src/main.rs && cargo build --release

COPY entrypoint.sh /root/entrypoint.sh
RUN chmod +x /root/entrypoint.sh

ENTRYPOINT ["/root/entrypoint.sh"]
