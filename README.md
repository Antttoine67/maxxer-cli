# maxxer CLI

Source code of the command-line client for [maxxer](https://usemaxxer.com), the world leaderboard for developers who code with AI. It reads the local usage data of Claude Code, Codex, Cursor, Hermes Agent and Antigravity, and sends daily totals once you log in.

The website and server are not in this repository.

## Check what it sends

```sh
maxxer inspect
```

This prints the usage report without using the network. The exact format is in [`contracts/releve.v1.schema.json`](contracts/releve.v1.schema.json).

**Sent:** token counts per day, tool and model; message counts, hourly activity and gaps between messages; tool versions, your OS and CPU type; file and line counts from parsing; your plan name and Codex rate limits when the tool stores them; hashed response identifiers, used to avoid counting the same activity twice.

**Sent once by `maxxer login`:** a random installation ID, a hash of your system's machine ID, and the client version, OS and CPU type. `maxxer inspect` does not show these.

**Never sent:** your prompts, the AI's answers, your code, file names or project names.

Your profile is public once you start syncing.

**Cursor is off by default.** `maxxer cursor on` reads your Cursor session token and sends it to cursor.com only, to download your usage. It never goes to maxxer.

## Where to look

| Path | What it does |
|---|---|
| `cli/crates/sources/` | Reads each tool's local data |
| `cli/crates/releve/` | Builds the report |
| `cli/crates/maxxer/src/reseau.rs` | Network requests |
| `cli/crates/maxxer/src/maj.rs` | Signed updates |
| `contracts/` | JSON schemas |
| `install.sh`, `install.ps1` | Install scripts |

Code comments are in French.

## Install

Linux and macOS:

```sh
curl -fsSL https://usemaxxer.com/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://usemaxxer.com/install.ps1 | iex
```

Signed binaries are in [maxxer-releases](https://github.com/Antttoine67/maxxer-releases/releases/latest). maxxer updates itself after a sync; `maxxer update off` turns that off.

## Build from source

You need [Rust](https://rustup.rs). `cli/rust-toolchain.toml` pins the version.

```sh
git clone https://github.com/Antttoine67/maxxer-cli.git
cd maxxer-cli/cli
cargo build --release --locked -p maxxer
```

The binary is `target/release/maxxer`.

## Verify the Linux binary

The Linux build of version 0.5.0 is reproducible. From the root of this repository, with Podman or Docker:

```sh
podman run --rm -v "$PWD:/maxxer:Z" -w /maxxer/cli \
  docker.io/library/rust:1.100.1-bookworm@sha256:e8e9a26557403bec5a37ba8b0c3f57ec0992f984ade7dee820071ab418a86b85 \
  sh -c 'RUSTFLAGS="--remap-path-prefix=/maxxer=/maxxer --remap-path-prefix=/usr/local/cargo=/cargo" \
    cargo build --release --locked -p maxxer --target x86_64-unknown-linux-gnu \
    && sha256sum target/x86_64-unknown-linux-gnu/release/maxxer'
```

The hash must match `maxxer-x86_64-unknown-linux-gnu` in the release's [`SHA256SUMS`](https://github.com/Antttoine67/maxxer-releases/releases/download/v0.5.0/SHA256SUMS). The Windows and macOS builds can't be reproduced this way.

## License

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), at your option. The maxxer name and logo are not covered.
