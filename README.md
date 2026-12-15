# MFN native memory components

Build five independent Linux x86-64 workers from source under the [Business Source License](LICENSE).
This package provides native storage, protocols, tests and benchmarks. Applications supply
their own coordination, admission control and lifecycle management. There is no HTTP server
or bundled orchestration layer.

Use branch `v1` for 1.1.0 and `v2` or `main` for 2.0.0. Both use operation protocol v2.
Choose separate installation prefixes, builds and data directories for the two releases.

| ID | Binary | Component | Native implementation |
|---:|---|---|---|
| 1 | `ifr` | Canonical records, embeddings, indexing and retrieval | [Zig](layer1-zig-ifr/) |
| 2 | `dsr` | Learned vector relationships | [Rust](layer2-rust-dsr/) |
| 3 | `alm` | Associations between memory IDs | [Go](layer3-go-alm/) |
| 4 | `cpe` | Sequences, context and timing | [Rust](layer4-rust-cpe/) |
| 5 | `psr` | Structural inference and completion | [Rust](layer5-rust-psr/) |

## Build and check

Use GNU Make, GCC, binutils, LMDB development headers, Zig 0.16.0, Go 1.27.2 with cgo,
and [Rust 1.98.1](rust-toolchain.toml) with Clippy. The tests use `strace` for local fault injection.
The first build needs the pinned Cargo and Go dependencies. No Python runtime is required.

```sh
# Choose a short, private, disk-backed scratch path and keep it separate from live data.
export TMPDIR="$HOME/mfn-scratch"
install -d -m700 "$TMPDIR"
make doctor
make build
make check
```

Binaries go in `build/bin/`. Set `BUILD_DIR` to change the output directory or `JOBS` to
change parallelism (default 4). The Rust workspace also includes [shared types](mfn-core/),
[framing](mfn-binary-protocol/) and [journal primitives](mfn-persistence/).
Component measurements include the [IFR nearest benchmark](layer1-zig-ifr/src/nearest_benchmark.zig)
and [CPE activation benchmark](layer4-rust-cpe/benches/activation_benchmark.rs).

## Use a worker

Set `MFN_DATA_DIR`, `MFN_RUNTIME_DIR` and `MFN_AUTH_TOKEN_FILE` to absolute paths.
Use fresh owner-only data and runtime directories (0700) and a private regular token file
(0600, 32–4096 printable non-space ASCII bytes) in a private directory. Use distinct
roots for distinct installations. Start the binary in the foreground with no arguments.
Keep paths short enough for Unix sockets. Never expose the socket directory over a network.

A worker listens on `$MFN_RUNTIME_DIR/layer<ID>.sock` for local same-user clients.
Send the [v2 frame](mfn-binary-protocol/README.md) for `health.get` and verify the correlated
response and readiness before sending work. The [operation registry](docs/contracts/v2-operations.json)
lists native owner IDs. A composite request without a native owner is not a worker operation.
Orderly shutdown uses SIGTERM; wait for exit before restarting against the same data.

## Package or install

`make dist` writes a versioned `.tar.gz` and its `.sha256` file under `build/dist/`.
The version follows the crate release, independent of operation protocol v2. Verify with
`(cd build/dist && sha256sum -c mfn-v*.tar.gz.sha256)`. Each archive contains only the
five workers and their license. To stage the same files under a chosen prefix, run
`make install DESTDIR="$PWD/build/stage" PREFIX=/usr`. The default prefix is `/usr/local`.
