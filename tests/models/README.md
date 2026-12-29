# Model test data

Copies of the dev sets from the projord-ai repo (`training/setup/data/` and
`training/setup/data/sorter/`), which trains the small models Panoram runs. Panoram's tests read them
here so they pass without that repo. When a dev set changes there, copy it here in the same change.

The held-out sets (setup's `eval.jsonl`, the sorter's `gate.jsonl`) stay in projord-ai only: public,
they could end up in training data and stop measuring anything. The tests that score them read
them from a projord-ai checkout beside this one, and skip when it isn't there.
