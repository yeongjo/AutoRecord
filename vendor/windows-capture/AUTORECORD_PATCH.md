# AutoRecord patch

Upstream: windows-capture 2.0.1, https://github.com/NiiightmareXD/windows-capture (MIT; see LICENCE).

One change is a `FragmentedMPEG4` container subtype mapped to
Media Foundation's `MFTranscodeContainerType_FMPEG4` GUID
`9ba876f1-419f-4b77-a1e0-35959d9d4004`. The existing GPU-backed encoder, frame
timestamps and all upstream error handling are retained. This is a source-only
patch; it does not add a second capture engine or runtime dependency.

The generated file must be checked with an actual interrupted recording before
claiming recoverability. It may lose the final unfinished fragment; it is not a
guarantee against all storage failures.

Second change (`src/scale.rs`, `encoder.rs`): frames whose size differs from the
encoder size are scaled with the D3D11 video processor (aspect ratio kept, black
bars). Upstream copied the top-left region, which cropped high-resolution screens
recorded at 1080p/720p. Covered by `native/recorder` test `scaling_keeps_the_whole_screen`.
