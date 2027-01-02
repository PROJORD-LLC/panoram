# Projord's trained models

Panoram carries four models Projord trained: `setup.bin`, `understand.bin`, `turn-end.bin` and
`speaking.bin`. A fifth, `local-router.bin`, is read only by the tests: Panoram downloads it as a
signed model update. They aren't in this repository. Official builds from Projord copy them in
here before building, and they're under Projord's own model licence, not the MIT licence that
covers this code.

A build from this repository without them works: build.rs warns which are missing, and Panoram
goes on as it does when one of these models has no answer (setup, for one, uses its set phrases).
A fork brings its own models
or runs without them. The tests that read one of these models stop with a line saying it isn't
built in.

Copies of these files that were in this repository before January 2027 keep the MIT licence they
came with.

With access to Projord's private repo: `sh scripts/own-models.sh` copies them in.
