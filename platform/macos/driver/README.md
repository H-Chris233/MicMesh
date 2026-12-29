# MicMesh virtual input

The plug-in provides two fixed-format endpoints on one sample clock. Applications
read the visible mono 48 kHz input. The MicMesh application opens a separate,
hidden writer by UID. The writer does not count as a reader. The audio callback
never calls the client HAL, allocates, logs, or waits on the control mutex.

The client handshake uses the driver protocol version, the active input count,
the generation of the first reader, and an explicit delivery gate. In protocol 2, the writer must supply the
current request generation to open that gate. A stale generation is rejected. The gate starts
closed and closes on the last reader or writer going away. Missing, stale and
overwritten samples read as zero. System clients may share one HAL request, so
per-application mute and identity cannot be inferred from the reader count.

Run `platform/macos/driver/build.sh --test` on macOS to build and sign a local
bundle and load the real plug-in in an isolated test host. Two subprocesses
validate offset marker reads with 127- and 256-frame requests. The parent calls
the plug-in interface. A separate in-memory check drives the app's output
callback across underruns, mute and route invalidation. These tests never
install the plug-in, open a microphone or create system audio clients. This does not prove that the sandboxed system host can resolve user
identities, authorize the writer or publish the endpoints. Identity lookup
failure denies access.

For a distributable build set `MICMESH_TEAM_ID` and
`MICMESH_SIGN_IDENTITY`. A local ad-hoc build checks the writer identifier
only, which is not sufficient to authenticate a publisher. Do not distribute
or install that development bundle on shared machines. Release builds require
a matching Apple signing team. Keep the release gate closed until the signed
system host passes user isolation, abrupt exit, upgrade and uninstall tests.
