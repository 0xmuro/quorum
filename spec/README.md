# Shared test vectors

[`test-vectors/`](test-vectors) holds the files that every implementation of a rule reads, so that
Rust, Elixir and TypeScript cannot drift apart. A new format that two of them parse gets its vector
before the second implementation is written.
