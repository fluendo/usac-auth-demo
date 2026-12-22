#!/usr/bin/env -S sh -c 'if [ -e /.dockerenv ]; then exec sh "$0" "$@"; fi; exec docker compose --profile recorder -f "$(dirname "$0")/../docker-compose.yml" run --rm recorder "$@"'
set -eu

# Capture/transcode -> H.265 + USAC -> sign+mux into one authenticated mp4.
#
# Every mode produces the same two intermediates in $WORK:
#   video.mp4  H.265 (capture modes use 1280x720 @ 30 fps)
#   audio.wav  48 kHz stereo S16LE
# The encode and signing stages are shared.

STAMP=$(date +%Y%m%d-%H%M%S)
MEDIA_DIR=${USAC_MEDIA_DIR:-media}
OUT=
VIDEO=/dev/video0
AUDIO=default
MODE=devices
INPUT=
DURATION=
NO_SIGN=0
OVERWRITE=0

CERTS_DIR=${USAC_CERTS_DIR:-/usac/run/certs/demo}
KEY=$CERTS_DIR/provider.key
CRT=$CERTS_DIR/provider.crt
CA=$CERTS_DIR/ca.crt

WORK=
VD=
AD=
MANIFEST_DIR=
UUID=
UUID_HEX=
AUDIO_URI=
AUDIO_MANIFEST=
VIDEO_URI=
VIDEO_MANIFEST=

usage() {
    cat <<'EOF'
usage: recorder.sh [--devices | --fixture | --input FILE | --ingest] [options]

Modes:
  --devices        capture from a V4L2 camera and PulseAudio source (default)
  --fixture        capture from videotestsrc/audiotestsrc
  --input FILE     transcode any input video to H.265 + USAC
  --ingest         transcode everything in <media>/ingest into signed mp4s

Options:
  -o, --output FILE    final mp4 path (default: recording-<stamp>.mp4,
                       or <input-stem>-signed.mp4 / <input-stem>-unsigned.mp4
                       for --input)
  -v, --video DEVICE   V4L2 device for --devices (default: /dev/video0)
  -a, --audio SOURCE   PulseAudio source for --devices (default: default)
      --duration SECS  test-source duration (default 10)
      --no-sign        mux H.265 + USAC without authentication/C2PA
      --overwrite      replace existing output/sidecars without asking
  -h, --help           show this help

EOF
}

parse_args() {
    while [ $# -gt 0 ]; do
        case "$1" in
            --devices) MODE=devices; shift ;;
            --fixture) MODE=fixture; shift ;;
            --ingest) MODE=ingest; shift ;;
            --input)
                [ $# -ge 2 ] || { usage >&2; exit 2; }
                MODE=transcode
                INPUT=$2
                shift 2
                ;;
            -o|--output)
                [ $# -ge 2 ] || { usage >&2; exit 2; }
                OUT=$2
                shift 2
                ;;
            -v|--video)
                [ $# -ge 2 ] || { usage >&2; exit 2; }
                VIDEO=$2
                shift 2
                ;;
            -a|--audio)
                [ $# -ge 2 ] || { usage >&2; exit 2; }
                AUDIO=$2
                shift 2
                ;;
            --duration)
                [ $# -ge 2 ] || { usage >&2; exit 2; }
                DURATION=$2
                shift 2
                ;;
            --no-sign) NO_SIGN=1; shift ;;
            --overwrite) OVERWRITE=1; shift ;;
            -h|--help) usage; exit 0 ;;
            *) usage >&2; exit 2 ;;
        esac
    done
}

validate_args() {
    case "$MODE" in
        devices)
            [ -z "$DURATION" ] || {
                echo "recorder: --duration is only valid with --fixture or --input" >&2
                exit 2
            }
            ;;
        fixture)
            [ -n "$DURATION" ] || DURATION=10
            ;;
        transcode)
            [ -n "$INPUT" ] || {
                echo "recorder: --input requires a file" >&2
                exit 2
            }
            [ -f "$INPUT" ] || {
                echo "recorder: input not found: $INPUT" >&2
                exit 1
            }
            [ -z "$DURATION" ] || {
                echo "recorder: --duration is not supported for transcoding yet" >&2
                exit 2
            }
            ;;
        ingest)
            [ "$NO_SIGN" = 0 ] || {
                echo "recorder: --no-sign is not valid with --ingest" >&2
                exit 2
            }
            [ -z "$DURATION" ] || {
                echo "recorder: --duration is not valid with --ingest" >&2
                exit 2
            }
            ;;
    esac

    if [ -z "$OUT" ]; then
        case "$MODE" in
            transcode)
                input_name=$(basename -- "$INPUT")
                input_stem=${input_name%.*}
                if [ "$NO_SIGN" = 1 ]; then
                    OUT=$MEDIA_DIR/${input_stem}-unsigned.mp4
                else
                    OUT=$MEDIA_DIR/${input_stem}-signed.mp4
                fi
                ;;
            *) OUT=$MEDIA_DIR/recording-$STAMP.mp4 ;;
        esac
    fi
}

check_tools() {
    for bin in gst-launch-1.0 exhale; do
        command -v "$bin" >/dev/null 2>&1 || {
            echo "recorder: required binary not found: $bin" >&2
            exit 1
        }
    done
}

check_certs() {
    for f in "$KEY" "$CRT" "$CA"; do
        [ -f "$f" ] && continue
        cat >&2 <<EOF
recorder: signing certificate missing: $f

Generate the demo certificate material first:
    docker compose run --rm player --prepare-certs
or point USAC_CERTS_DIR at an existing directory containing
provider.key, provider.crt and ca.crt (current: $CERTS_DIR)
EOF
        exit 1
    done
}

prepare_paths() {
    mkdir -p "$(dirname -- "$OUT")"
    OUT_DIR=$(CDPATH= cd -- "$(dirname -- "$OUT")" && pwd)
    OUT_BASE=$(basename -- "$OUT")
    WORK=$(mktemp -d)

    if [ "$NO_SIGN" = 0 ]; then
        MANIFEST_DIR=$OUT_DIR
        UUID=$(cat /proc/sys/kernel/random/uuid)
        UUID_HEX=$(printf '%s' "$UUID" | tr -d '-')
        AUDIO_URI="file://$MANIFEST_DIR/$OUT_BASE.audio-{uuid}.c2pa"
        AUDIO_MANIFEST="$MANIFEST_DIR/$OUT_BASE.audio-{uuid}.c2pa"
        VIDEO_URI="file://$MANIFEST_DIR/$OUT_BASE.video-{uuid}.c2pa"
        VIDEO_MANIFEST="$MANIFEST_DIR/$OUT_BASE.video-{uuid}.c2pa"
    fi
}

output_exists() {
    [ -e "$OUT" ] && return 0
    for f in \
        "$OUT_DIR/$OUT_BASE.audio-"*.c2pa \
        "$OUT_DIR/$OUT_BASE.video-"*.c2pa \
        "$OUT_DIR/${OUT_BASE%.mp4}-audio-"*.c2pa \
        "$OUT_DIR/${OUT_BASE%.mp4}-video-"*.c2pa
    do
        [ -e "$f" ] && return 0
    done
    return 1
}

clear_sidecars() {
    rm -f \
        "$OUT_DIR/$OUT_BASE.audio-"*.c2pa \
        "$OUT_DIR/$OUT_BASE.video-"*.c2pa \
        "$OUT_DIR/${OUT_BASE%.mp4}-audio-"*.c2pa \
        "$OUT_DIR/${OUT_BASE%.mp4}-video-"*.c2pa
}

check_overwrite() {
    if [ "$MODE" = transcode ]; then
        input_dir=$(CDPATH= cd -- "$(dirname -- "$INPUT")" && pwd)
        input_abs="$input_dir/$(basename -- "$INPUT")"
        output_abs="$OUT_DIR/$(basename -- "$OUT")"
        [ "$input_abs" != "$output_abs" ] || {
            echo "recorder: refusing to overwrite the input file: $OUT" >&2
            exit 1
        }
    fi

    output_exists || return 0

    if [ "$OVERWRITE" = 1 ]; then
        clear_sidecars
        return 0
    fi

    if [ ! -t 0 ]; then
        echo "recorder: output exists; rerun with --overwrite or choose another --output" >&2
        exit 1
    fi

    echo "recorder: output already exists: $OUT"
    printf 'Overwrite existing output? [y/N] '
    answer=
    read -r answer || true
    case "$answer" in
        y|Y|yes|YES) clear_sidecars ;;
        *) echo "recorder: aborted" >&2; exit 1 ;;
    esac
}

cleanup() {
    [ -n "$VD" ] && kill "$VD" 2>/dev/null
    [ -n "$AD" ] && kill "$AD" 2>/dev/null
    [ -n "$WORK" ] && rm -rf "$WORK"
    return 0
}

stop_capture() {
    # gst-launch -e turns SIGINT into EOS, so mp4mux writes the moov atom and
    # wavenc fixes the RIFF sizes. A plain SIGKILL (what docker escalates to
    # when the container ignores the signal) leaves both intermediates
    # unfinalised and the final mp4 unplayable.
    [ -n "${VD:-}" ] && kill -INT "$VD" 2>/dev/null
    [ -n "${AD:-}" ] && kill -INT "$AD" 2>/dev/null
    return 0
}

wait_streams() {
    status=0
    # A trap handler interrupts `wait`; loop until each capture process is
    # really gone so the EOS is written before encoding starts.
    for pid in "$VD" "$AD"; do
        while kill -0 "$pid" 2>/dev/null; do
            wait "$pid" 2>/dev/null || status=$?
        done
    done
    VD=
    AD=
    if [ "$status" -ne 0 ]; then
        # Live capture is stopped with Ctrl+C; keep whatever was recorded.
        if [ "$MODE" = devices ] && [ -s "$WORK/video.mp4" ] && [ -s "$WORK/audio.wav" ]; then
            echo "recorder: live capture interrupted, using recorded data"
            return 0
        fi
        echo "recorder: capture failed" >&2
        exit 1
    fi
}

capture_streams() {
    vsrc=$1
    asrc=$2

    echo "recorder: capturing -> $WORK (Ctrl+C to stop)"
    # shellcheck disable=SC2086
    gst-launch-1.0 -e $vsrc                                              \
        ! videoconvert                                                   \
        ! x265enc tune=zerolatency speed-preset=ultrafast key-int-max=30 \
        ! h265parse                                                      \
        ! mp4mux                                                         \
        ! filesink location="$WORK/video.mp4"                            &
    VD=$!

    # shellcheck disable=SC2086
    gst-launch-1.0 -e $asrc                              \
        ! audioconvert ! audioresample                   \
        ! audiocheblimit mode=high-pass cutoff=30        \
        ! audioconvert ! audioresample                   \
        ! audio/x-raw,rate=48000,channels=2,format=S16LE \
        ! wavenc                                         \
        ! filesink location="$WORK/audio.wav"            &
    AD=$!

    # Ctrl+C during live capture should end the recordings, not skip the
    # encode/mux stages. In the container the signal reaches the script alone,
    # so forward it to both gst-launch processes and keep the script alive.
    trap 'stop_capture' INT TERM
    wait_streams
    trap 'exit 130' INT TERM
}

capture_devices() {
    vsrc="v4l2src device=$VIDEO ! video/x-raw,width=[1,1280],height=[1,720],pixel-aspect-ratio=1/1"
    asrc="pulsesrc device=$AUDIO"
    capture_streams "$vsrc" "$asrc"
}

capture_fixture() {
    vsrc="videotestsrc is-live=true pattern=ball num-buffers=$((DURATION * 30))"
    asrc="audiotestsrc wave=sine freq=440 num-buffers=$((DURATION * 100)) samplesperbuffer=480"
    capture_streams "$vsrc" "$asrc"
}

transcode_input() {
    input_dir=$(CDPATH= cd -- "$(dirname -- "$INPUT")" && pwd)
    input_uri="file://$input_dir/$(basename -- "$INPUT")"
    echo "recorder: transcoding $INPUT -> $WORK"

    gst-launch-1.0 -e                                                        \
        uridecodebin uri="$input_uri" caps="video/x-raw"                     \
            ! videoconvert                                                   \
            ! video/x-raw,format=I420                                        \
            ! x265enc tune=zerolatency speed-preset=ultrafast key-int-max=30 \
            ! h265parse                                                      \
            ! mp4mux                                                         \
            ! filesink location="$WORK/video.mp4"                            &
    VD=$!

    gst-launch-1.0 -e                                        \
        uridecodebin uri="$input_uri" caps="audio/x-raw"     \
            ! audioconvert                                   \
            ! audioresample                                  \
            ! audio/x-raw,rate=48000,channels=2,format=S16LE \
            ! wavenc                                         \
            ! filesink location="$WORK/audio.wav"            &
    AD=$!

    wait_streams
}

encode_audio() {
    # Preset 4: the validated fixture preset (FD-only USAC, no SBR/ACELP)
    # at 48 kHz stereo.
    echo "recorder: encoding USAC (exhale preset 4)"
    exhale 4 "$WORK/audio.wav" "$WORK/audio.m4a"
}

mux_unsigned() {
    echo "recorder: muxing unsigned H.265 + USAC -> $OUT"
    gst-launch-1.0 -e \
        filesrc location="$WORK/audio.m4a" \
        ! qtdemux \
        ! queue \
        ! mux. \
        filesrc location="$WORK/video.mp4" \
        ! qtdemux \
        ! h265parse \
        ! queue \
        ! mux. \
        mp4mux name=mux \
        ! filesink location="$OUT"
}

mux_signed() {
    echo "recorder: signing + muxing -> $OUT"
    gst-launch-1.0 -e                                         \
        filesrc location="$WORK/audio.m4a"                    \
            ! qtdemux                                         \
            ! audiomediaauthsigner                            \
                sequence-mode=fixed-length                    \
                auth-sequence-length=90                       \
                enable-c2pa=true                              \
                content-uuid="$UUID"                          \
                private-key-path="$KEY" public-key-uri="$CRT" \
                c2pa-manifest-uri-template="$AUDIO_URI"       \
                c2pa-manifest-path="$AUDIO_MANIFEST"          \
                c2pa-manifest-json="{\"claim_generator\":\"usac-auth-demo\",\"title\":\"USAC\\u0020authenticity\\u0020demo\",\"assertions\":[]}" \
            ! queue                                           \
            ! mux.                                            \
        filesrc location="$WORK/video.mp4"                    \
            ! qtdemux                                         \
            ! h265parse                                       \
            ! dscsigner                                       \
                substream-length=30                           \
                enable-c2pa=true                              \
                content-uuid="$UUID_HEX"                      \
                private-key-path="$KEY"                       \
                public-key-uri="$CRT"                         \
                c2pa-manifest-uri-template="$VIDEO_URI"       \
                c2pa-manifest-path="$VIDEO_MANIFEST"          \
                c2pa-manifest-json="{\"claim_generator\":\"usac-auth-demo\",\"title\":\"USAC\\u0020authenticity\\u0020demo\",\"assertions\":[]}" \
            ! h265seiinserter                                 \
            ! queue                                           \
            ! mux.                                            \
        mp4mux name=mux                                       \
            ! filesink location="$OUT"
}

run_ingest() {
    ingest_dir=$MEDIA_DIR/ingest
    [ -d "$ingest_dir" ] || {
        echo "recorder: ingest directory not found: $ingest_dir" >&2
        exit 1
    }

    # Output uses the full input filename so a.mov and a.mp4 never collide and
    # stripping "-signed.mp4" recovers the source name.
    ok=0
    skipped=0
    failed=0
    for f in "$ingest_dir"/*; do
        [ -f "$f" ] || continue
        name=$(basename -- "$f")
        case "$name" in
            .*|*.part|*.tmp) continue ;;
        esac
        target=$MEDIA_DIR/${name}-signed.mp4
        if [ -e "$target" ]; then
            skipped=$((skipped + 1))
            echo "recorder: skip (exists): $name"
            continue
        fi
        if sh "$0" --input "$f" -o "$target"; then
            ok=$((ok + 1))
        else
            failed=$((failed + 1))
            echo "recorder: ingest failed: $name" >&2
        fi
    done

    echo "recorder: ingest done: $ok converted, $skipped skipped, $failed failed"
    [ "$failed" -eq 0 ]
}

main() {
    parse_args "$@"
    validate_args
    check_tools
    [ "$NO_SIGN" = 1 ] || check_certs
    if [ "$MODE" = ingest ]; then
        run_ingest
        exit 0
    fi
    prepare_paths

    trap cleanup EXIT
    trap 'exit 130' INT TERM
    check_overwrite
    trap 'exit 130' INT TERM

    case "$MODE" in
        devices) capture_devices ;;
        fixture) capture_fixture ;;
        transcode) transcode_input ;;
    esac

    encode_audio
    if [ "$NO_SIGN" = 1 ]; then
        mux_unsigned
    else
        mux_signed
    fi

    echo     "recorder: done"
    echo     "  media:    $OUT"
    if [ "$NO_SIGN" = 1 ]; then
        echo "  signed:   no"
    else
        echo "  audio:    $MANIFEST_DIR/$OUT_BASE.audio-$UUID.c2pa"
        echo "  video:    $MANIFEST_DIR/$OUT_BASE.video-$UUID.c2pa"
        echo "  uuid:     $UUID"
    fi
}

main "$@"
