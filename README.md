# usac-auth-demo

A Rust GTK + GStreamer application demonstrating USAC Media Authenticity.

## Requirements

- Ubuntu 24.04 LTS with a X11 desktop
- Docker

## Usage

### Running the player

Build and run the player GUI application via Docker:

```
docker compose build
docker compose run player
```

This will spawn a graphical multimedia player with authentication labels and an audio time series.

The player takes media files that are volumed into the container from the [media/](media/) directory, and supports only signed USAC+H265. If no files are available, a fixture will be automatically generated for you.


### Ingesting files

The easiest way to provide the player with files is to drop pre-existing videos in [media/ingest](media/ingest/) and then run the ingest command:

```
cp ~/Videos/foo.mp4 media/ingest/
docker compose run ingest
```

This will transcode and sign your files into [media/](media/), along their C2PA sidecars. Do not move or rename these files.


### Recording / transcoding files

Alternatively, you can directly run the [recorder](recorder/recorder.sh) script manually. This script will auto-instance a container, so the paths you pass to it must be container-compliant: [media/](media/) is volumed at `/usac/media`. Here's a few ways to produce media with it:

```
# record camera + microphone
docker compose run recorder --devices -o "/usac/media/$(date '+%F_%H:%M:%S').mp4"

# synthetic test clip rather than cam/mic
docker compose run recorder --fixture --duration 10 -o /usac/media/fixture.mp4

# transcode and sign an existing video
docker compose run recorder --input /usac/media/raw.mp4

# see full help
docker compose run recorder --help
```

All output files will get their C2PA sidecars flat next to the transcoded output mp4: `<name>.mp4.audio-<uuid>.c2pa` and `<name>.mp4.video-<uuid>.c2pa`. Do not move or rename these files.

## For developers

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
