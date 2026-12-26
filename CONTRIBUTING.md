# Contributing

Thank you for helping. For a security problem, follow [SECURITY.md](SECURITY.md) instead of
opening an issue.

## Run the tests

You need [Rust](https://rustup.rs), Node 24, curl and Python 3. On Debian and Ubuntu also
`apt install build-essential cmake`. The tests use a made-up key, a pretend human and a
pretend server on your computer. They do not touch an installed Kilit, its saved keys or a
real service.

    cargo test -p kilit-protocol      # a first test, done in seconds after it compiled
    cargo test                        # everything but the window
    make test                         # what CI runs: format, lints and all tests, with the window

Plain `cargo test` skips the window, because its toolkit takes long to compile. Run
`make test` before you send a change. On Windows there is no `make`; run the three commands
of `test` in the [Makefile](Makefile). The tests that run the whole command are for macOS and
Linux only.

One test, by a part of its name:

    cargo test -p kilit --test e2e node_fetch

## Try a change without installing it

`cargo run -p kilit-app -- --snap window.png --scene typed` draws the window with sample data
into a picture. To use the commands without installing them, start a pretend Kilit with made-up
keys:

    cargo build -p kilit
    cargo run -p kilit --example demo

It says what to run in the other terminals. There, use `target/debug/kilit`: ask for a key as an
agent would, answer with `approve`, use it with `run`, look at `history` and take the access
away with `revoke`. It never asks for your password, and approved hosts are pretend ones.

For everything else, add a test to `crates/cli/tests/e2e`: it runs the real
command against the real service code. Do not use your own saved keys for trying something.

## Report a bug

Use the issue form. Never paste a real key, a `.env` file or the complete output of a
command: they can contain keys, names of projects and addresses. Repeat the problem with
made-up data instead. For example:

> **Kilit** 0.1.0, **system** Debian 13, **agent** Codex, **client** Python 3.13 with `requests` 2.32
>
> 1. In an empty folder: `kilit request TEST_KEY --host api.example.com`, and I entered
>    `test-key-12345678`.
> 2. `kilit run -- python3 call.py`, which sends `TEST_KEY` in the header `X-Api-Key`.
>
> **Expected:** the host gets the key. **Instead:** `certificate verify failed`.
> **Way around it:** none found.

Only the line with the error is needed, not what comes before and after it.
