<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
    <img src="assets/logo.svg" alt="oxitrace" width="480">
  </picture>
</p>

A PCB autorouter in Rust, ported from [Freerouting](https://github.com/freerouting/freerouting). It reads Specctra DSN and KiCad JSON boards, writes Specctra SES sessions, and accepts Freerouting's own command line flags, so it can stand in where Freerouting runs today.

Beyond the one-shot router it runs as a daemon that queues jobs, streams routing events, and serves them to a live viewer, an MCP server for agents, a REST API and a KiCad 9 IPC plugin.

## Installation

```sh
cargo install --git https://github.com/pleahmacaka/oxitrace oxitrace-cli
```

This installs the `oxt` binary.

## Usage

Route a board once, with the same flags as Freerouting:

```sh
oxt -de board.dsn -do board.ses
```

Add `--deterministic` to replace the time limits with work limits, so the same board always routes the same way.

Run the daemon and send it jobs:

```sh
oxt daemon start
oxt submit board.dsn --out board.ses --view
oxt jobs
```

Serve the daemon to other tools:

```sh
oxt mcp
oxt api --addr 127.0.0.1:37864
```

## License

[GPL-3.0](LICENSE), like Freerouting.
