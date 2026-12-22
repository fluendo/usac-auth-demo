# Local patches for gst-plugins-rs

The Dockerfile applies every `*.patch` here on top of the
`fluendo/gst-plugins-rs#usac-authenticity` checkout, in filename order, with
`patch -p1`. If the branch moves and a hunk stops applying, the image build
fails at that step instead of shipping unpatched code.

- `10-verifier-strip-auth.patch` — adds an opt-in `strip-auth` property to
  `audiomediaauthverifier`. When set, the verifier removes the USAC
  authentication extension from the outgoing `codec_data` and from every access
  unit, so a plain decoder (`fdkaacdec`) can decode a signed stream. Verification
  itself is unchanged; this only affects what is pushed downstream.
  Fragmented (ipf) streams are not stripped.
- `20-verifier-full-span.patch` — a failed sequence keeps its `start-pts` to
  `end-pts` span. A malformed or missing authentication extension used to end
  the sequence on the spot, so `end-pts` was the PTS where parsing gave up and a
  tampered sequence looked shorter than its neighbours. The sequence now stays
  open until the next sequence starts or EOS, and the first failure reason is
  kept instead of being overwritten by "new authentication sequence started
  before its signature". Fragmented (ipf) streams still report their span at the
  point of failure.
- `30-verifier-no-auth-span.patch` — the "no authentication sequence open"
  result (the fragment a keyframe seek leaves behind) now carries the PTS of the
  access unit as `start-pts`, and reports `mediaauth-status=unverifiable`
  instead of `invalid` for that fragment. A stream whose codec configuration
  declares no extension at all still reports `invalid`, because that is a file
  without authentication, not a fragment. The app can then draw the fragment
  with the verifier's own span instead of deriving it from the seek landing.
