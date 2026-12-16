# usac-auth-demo

A Rust GTK + GStreamer application demonstrating USAC Media Authenticity.

## Requirements

- Ubuntu 24.04 LTS with a X11 desktop
- Docker

## Usage

Build and run the docker images with:

```
docker compose build
docker compose up
```

This spawns the application window, where you'll see a media player you can load files onto, along authenticity indicators and a time series of recent audio segments.

Drop your custom videos in `media/` to make them visible to the application, or record a signed video straight into place:

```
# Camera + microphone
./recorder/recorder.sh --devices --output media/take.mp4 --video /dev/video0 --audio default

# Synthetic test source
./recorder/recorder.sh --fixture --duration 10 --output media/fixture.mp4

# Transcode any existing video to H.265 + USAC and sign it
# (default output: media/<stem>-signed.mp4)
./recorder/recorder.sh --input media/input.mp4

# Mux without authentication/C2PA, for debugging the player
./recorder/recorder.sh --fixture --duration 5 --no-sign --output media/unsigned.mp4
```

Signed recordings write their C2PA sidecars flat next to the mp4:
`<name>.mp4.audio-<uuid>.c2pa` and `<name>.mp4.video-<uuid>.c2pa`.
Re-recording an existing output asks before overwriting; use `--overwrite` for automation.

## Developers

### Docker conveniences

The docker entrypoint captures the following command line arguments:

```
# Runs the application from the current state of codebase, instead of the image's baked in version
docker compose run --rm player -d

# Easy acces to interactive mode: leaves you in a terminal in the runtime environment
docker compose run --rm player -i
```

### Automation

Each separate application instance creates a FIFO that can be used to interact with the application programmatically or agentically:

```
echo "tamper toggle" > .run/control/<instance-id>.fifo
echo "seek 42"       > .run/control/<instance-id>.fifo
echo "status"        > .run/control/<instance-id>.fifo
```

See self-documenting code at [src/control.rs](./src/control.rs).
