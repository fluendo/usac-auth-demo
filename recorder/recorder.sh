#!/usr/bin/env -S sh -c 'if [ -e /.dockerenv ]; then exec sh "$0" "$@"; fi; exec docker compose --profile recorder -f "$(dirname "$0")/../docker-compose.yml" run --rm recorder "$@"'
set -eu

# Minimal capture helper: webcam + mic -> mp4 in media/.
# Runs inside the compose recorder service when started from the host.

OUT=/devel/media/recording-$(date +%Y%m%d-%H%M%S).mp4
VIDEO=/dev/video0
AUDIO=default

usage() {
    echo "usage: recorder.sh [-o output.mp4] [-v /dev/videoN] [-a pulse-source]"
}

while [ $# -gt 0 ]; do
    case "$1" in
        -o|--output) OUT=$2; shift 2 ;;
        -v|--video) VIDEO=$2; shift 2 ;;
        -a|--audio) AUDIO=$2; shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) usage; exit 1 ;;
    esac
done

mkdir -p "$(dirname "$OUT")"

echo "Recording $VIDEO + $AUDIO -> $OUT (Ctrl+C to stop)"
exec gst-launch-1.0 -e \
    v4l2src device="$VIDEO" \
    ! video/x-raw,width=1280,height=720,framerate=30/1 \
    ! videoconvert \
    ! x264enc tune=zerolatency speed-preset=ultrafast \
    ! queue \
    ! mux. \
    pulsesrc device="$AUDIO" \
    ! audio/x-raw,rate=48000,channels=2 \
    ! audioconvert \
    ! audioresample \
    ! avenc_aac \
    ! queue \
    ! mux. \
    mp4mux name=mux \
    ! filesink location="$OUT"
