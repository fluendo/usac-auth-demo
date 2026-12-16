#!/usr/bin/env -S sh -c 'if [ -e /.dockerenv ]; then exec sh "$0" "$@"; fi; exec docker compose --profile recorder -f "$(dirname "$0")/../docker-compose.yml" run --rm recorder "$@"'
set -eu

# Capture -> H.265 + USAC (xHE-AAC) -> sign+mux into one authenticated mp4.
# Runs inside the compose recorder service when started from the host.
#
# Stages:
#   1. capture   video.mp4 (H.265) + audio.wav
#   2. encode    exhale audio.wav -> audio.m4a (USAC)
#   3. sign+mux  audiomediaauthsigner + dscsigner -> final .mp4

STAMP=$(date +%Y%m%d-%H%M%S)
MEDIA_DIR=${USAC_MEDIA_DIR:-media}
OUT=$MEDIA_DIR/recording-$STAMP.mp4
VIDEO=/dev/video0
AUDIO=default
FIXTURE=0
DURATION=

CERTS_DIR=${USAC_CERTS_DIR:-/usac/run/certs/demo}
KEY=$CERTS_DIR/provider.key
CRT=$CERTS_DIR/provider.crt
CA=$CERTS_DIR/ca.crt

usage() {
    cat <<'EOF'
usage: recorder.sh [-o output.mp4] [-v /dev/videoN] [-a pulse-source]
                   [--fixture] [--duration seconds]

  -o, --output    final mp4 path
  -v, --video     v4l2 device (default /dev/video0)
  -a, --audio     pulse source (default "default")
      --fixture   use videotestsrc/audiotestsrc instead of devices (headless)
      --duration  seconds to capture (default 10 for --fixture, else unlimited)
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        -o|--output) OUT=$2; shift 2 ;;
        -v|--video) VIDEO=$2; shift 2 ;;
        -a|--audio) AUDIO=$2; shift 2 ;;
        --fixture) FIXTURE=1; shift ;;
        --duration) DURATION=$2; shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) usage; exit 1 ;;
    esac
done

if [ "$FIXTURE" = 1 ] && [ -z "$DURATION" ]; then
    DURATION=10
fi

for bin in gst-launch-1.0 exhale; do
    command -v "$bin" >/dev/null 2>&1 || {
        echo "recorder: required binary not found: $bin" >&2
        exit 1
    }
done

for f in "$KEY" "$CRT" "$CA"; do
    if [ ! -f "$f" ]; then
        cat >&2 <<EOF
recorder: signing certificate missing: $f

Generate the demo certificate material first:
    docker compose run --rm player --prepare-certs
or point USAC_CERTS_DIR at an existing directory containing
provider.key, provider.crt and ca.crt (current: $CERTS_DIR)
EOF
        exit 1
    fi
done

mkdir -p "$(dirname "$OUT")"
OUT_DIR=$(CDPATH= cd -- "$(dirname -- "$OUT")" && pwd)

# Sidecars must be reachable from the path baked into the stream, so stage
# them next to the recording.
MANIFEST_DIR=$OUT_DIR/c2pa
mkdir -p "$MANIFEST_DIR"
BASE=$(basename "$OUT" .mp4)

UUID=$(cat /proc/sys/kernel/random/uuid)
UUID_HEX=$(printf '%s' "$UUID" | tr -d '-')  # dscsigner wants 32 hex chars

AUDIO_URI="file://$MANIFEST_DIR/$BASE-audio-{uuid}.c2pa"
AUDIO_MANIFEST="$MANIFEST_DIR/$BASE-audio-{uuid}.c2pa"
VIDEO_URI="file://$MANIFEST_DIR/$BASE-video-{uuid}.c2pa"
VIDEO_MANIFEST="$MANIFEST_DIR/$BASE-video-{uuid}.c2pa"

WORK=$(mktemp -d)
VD=
AD=
cleanup() {
    [ -n "$VD" ] && kill "$VD" 2>/dev/null
    [ -n "$AD" ] && kill "$AD" 2>/dev/null
    rm -rf "$WORK"
    return 0
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# ---------------------------------------------------------------- 1. capture
vsrc="videotestsrc is-live=true pattern=ball"
if [ "$FIXTURE" = 1 ]; then
    if [ -n "$DURATION" ]; then
        vsrc="$vsrc num-buffers=$((DURATION * 30))"
    fi
    asrc="audiotestsrc wave=sine freq=440"
    if [ -n "$DURATION" ]; then
        asrc="$asrc num-buffers=$((DURATION * 100)) samplesperbuffer=480"
    fi
else
    vsrc="v4l2src device=$VIDEO"
    asrc="pulsesrc device=$AUDIO"
    if [ -n "$DURATION" ]; then
        echo "recorder: --duration requires --fixture (live capture stops on Ctrl+C)" >&2
        exit 1
    fi
fi

echo "recorder: capturing -> $WORK (Ctrl+C to stop)"

# shellcheck disable=SC2086
gst-launch-1.0 -e $vsrc \
    ! video/x-raw,width=1280,height=720,framerate=30/1 \
    ! videoconvert \
    ! x265enc tune=zerolatency speed-preset=ultrafast key-int-max=30 \
    ! h265parse \
    ! mp4mux \
    ! filesink location="$WORK/video.mp4" &
VD=$!

# shellcheck disable=SC2086
gst-launch-1.0 -e $asrc \
    ! audioconvert ! audioresample \
    ! audio/x-raw,rate=48000,channels=2,format=S16LE \
    ! wavenc \
    ! filesink location="$WORK/audio.wav" &
AD=$!

# Ctrl+C during live capture should end the recordings, not the script.
trap '' INT TERM
wait "$VD"
wait "$AD"
VD=
AD=
trap 'exit 130' INT TERM

# ----------------------------------------------------------------- 2. encode
# Preset 4: the validated fixture preset (FD-only USAC, no SBR/ACELP) at
# 48 kHz stereo.
echo "recorder: encoding USAC (exhale preset 4)"
exhale 4 "$WORK/audio.wav" "$WORK/audio.m4a"

# --------------------------------------------------------------- 3. sign+mux
echo "recorder: signing + muxing -> $OUT"
gst-launch-1.0 -e \
    filesrc location="$WORK/audio.m4a" \
    ! qtdemux \
    ! audiomediaauthsigner sequence-mode=fixed-length auth-sequence-length=30 \
        enable-c2pa=true content-uuid="$UUID" \
        private-key-path="$KEY" public-key-uri="$CRT" \
        c2pa-manifest-uri-template="$AUDIO_URI" \
        c2pa-manifest-path="$AUDIO_MANIFEST" \
        c2pa-manifest-json="{\"claim_generator\":\"usac-auth-demo\",\"title\":\"USAC\\u0020authenticity\\u0020demo\",\"assertions\":[]}" \
    ! queue \
    ! mux. \
    filesrc location="$WORK/video.mp4" \
    ! qtdemux \
    ! h265parse \
    ! dscsigner substream-length=30 \
        enable-c2pa=true content-uuid="$UUID_HEX" \
        private-key-path="$KEY" public-key-uri="$CRT" \
        c2pa-manifest-uri-template="$VIDEO_URI" \
        c2pa-manifest-path="$VIDEO_MANIFEST" \
        c2pa-manifest-json="{\"claim_generator\":\"usac-auth-demo\",\"title\":\"USAC\\u0020authenticity\\u0020demo\",\"assertions\":[]}" \
    ! h265seiinserter \
    ! queue \
    ! mux. \
    mp4mux name=mux \
    ! filesink location="$OUT"

echo "recorder: done"
echo "  video:    $OUT"
echo "  uuid:     $UUID"
echo "  sidecars: $MANIFEST_DIR/$BASE-*.c2pa"
