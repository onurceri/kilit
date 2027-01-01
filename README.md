<p align="center"><img src="assets/logo.svg" alt="" width="112"></p>

<h1 align="center">Kilit</h1>

<p align="center">Coding agents use your API keys without being shown them.</p>

<p align="center">
  A command, a terminal interface and a native window for macOS, Linux and Windows.<br>
  Written in <a href="https://www.rust-lang.org">Rust</a>, with a window built on <a href="https://github.com/anomalyco/rune">Rune</a>. No Electron, no account, no cloud.
</p>

https://github.com/user-attachments/assets/c23de6e3-91d8-467c-841b-02fdf17d01ee

> [!NOTE]
> **Kilit is a preview.** This is version 0.1.0: things can still change, and no one outside
> the project has reviewed its security. It is used on macOS and Linux. The Windows version is
> a beta: it passes its automatic tests, but nobody has used it on a real computer yet.

Your agent needs a key, so you paste it into the chat. Now it is in the model's
context, in the transcript and often in a file. Kilit keeps it out of all three:

```console
$ kilit request FAL_KEY --host "*.fal.run"   # the agent asks, and a window opens for you
$ kilit run -- npm run dev                   # the app gets a placeholder and just works
```

- **You approve, not the agent.** With Touch ID, your password or Windows Hello, in a
  window or terminal the agent does not control.
- **No code changes.** The app reads `process.env.FAL_KEY` as always. The real key
  replaces the placeholder in authentication headers on the way to the hosts you approved.
- **Limits.** Every project has a daily limit for each key, 100 requests to start with.
  For keys that never ask, all projects share it.
- **Your rules for each key.** Be asked once per project, before every run, or only about
  new hosts, and let access expire.
- **The right address.** Kilit knows 16 services, from Anthropic to Vercel. It links to where
  you create a key, and warns you before a key goes to someone else.
- **Any agent that runs commands.** One skill covers Claude Code, Codex, OpenCode, pi,
  Gemini CLI, VS Code and Grok Build, formerly Cursor. [Some need your permission](#agents-with-a-sandbox).

<p align="center">
  <img src="assets/request.png" alt="An agent asks for a key" width="32%">
  <img src="assets/keys.png" alt="All saved keys" width="32%">
  <img src="assets/key.png" alt="The rules and projects of one key" width="32%">
</p>

## Install

**macOS**, with [Homebrew](https://brew.sh). The first command builds Kilit on your Mac, the second
starts its service, and has to be repeated after every `brew upgrade`:

    brew install onurceri/tap/kilit
    kilit-install

For Linux and Windows on x86 there are [ready-made packages](https://github.com/onurceri/kilit/releases/latest),
with an `INSTALL.md` in each. For everything else, build Kilit yourself. You need [Rust](https://rustup.rs):

    git clone https://github.com/onurceri/kilit
    cd kilit

**macOS** (Xcode or its command line tools)

    make install

**Linux** (systemd and polkit; Debian and Ubuntu: `apt install polkitd build-essential cmake`)

    make install

**Windows** (beta, see [how to test it](packaging/windows/TESTING.md)), in a terminal opened as
administrator:

    cargo build --release --workspace
    target\release\kilit service install

| | Builds and passes the tests | Installed and used |
|---|---|---|
| macOS 13 or later, Apple silicon | yes | yes, by its author |
| Linux with systemd and polkit, ARM | yes | yes, on Debian 13 without a desktop |
| Linux with systemd and polkit, x86 | yes | not tried |
| macOS on Intel | not tried | not tried |
| Windows 11 on x86 (beta) | yes | no |

Then teach the agents on your computer, once:

    kilit setup

That writes a skill, `api-keys-and-secrets`, to `~/.agents/skills` and `~/.claude/skills`. To put the
instructions into a repository's `AGENTS.md` and `CLAUDE.md` instead, use `kilit init`.

Claude Code users can add the plugin, which also catches common kinds of keys in your
messages and in files that the agent writes or edits. It does not check shell commands:

    claude plugin marketplace add onurceri/kilit
    claude plugin install kilit@kilit

### Uninstall

    kilit uninstall

One command removes the service, the programs, the skill, the Claude Code plugin and the
window's settings. It asks before it deletes your saved keys. On Linux, run it without
`sudo`; on Windows, in a terminal opened as administrator. It leaves your projects alone
and lists those whose `.env` files still have `secret://` lines. If you installed Kilit
with Homebrew, run `brew uninstall kilit` afterwards.

### Why macOS asks for an administrator's password

Installing, updating and removing Kilit need it. Without it, an agent on your Mac could
change Kilit's files too, and swap the programs for a fake. macOS asks for the password;
Kilit does not see it. Approving a key needs only Touch ID or your login password.

| What | Where |
|---|---|
| Programs and saved keys | `/Library/Application Support/dev.kilit` |
| Start of the service | `/Library/LaunchDaemons/dev.kilit.secretd.plist` |
| Start of the window and of the Touch ID prompt | `/Library/LaunchAgents/dev.kilit.{app,approver}.plist` |
| Links to the command and the app | `/usr/local/bin/kilit`, `/Applications/Kilit.app` |
| Account of the service, which nobody can log in to | `_secretd` |

`kilit uninstall` removes all of it. If you keep your keys, their folder and the account stay.

Your saved keys are encrypted with a key that only this Mac's Secure Enclave can open. So
Kilit asks for Touch ID once after each start of the Mac or an update, when something first
needs a key. There is no recovery password: on a new Mac, or after a repair that replaces the
chip, you enter your keys again. Time Machine skips them for the same reason.

## Use

The agent does the work. These are for you:

| Command | |
|---|---|
| `kilit add fal` | Save a key before an agent asks. For other services: `kilit add NAME --host HOST` |
| `kilit approve` | Answer requests in a terminal, also over SSH on Linux |
| `kilit keys` | Every saved key, who may use it, and how often it was used today |
| `kilit history` | When keys were asked for, used and blocked, by project and agent. [More](#history) |
| `kilit limit NAME NUMBER` | Change this project's daily limit |
| `kilit ask NAME once\|every-run\|never` | When to ask you about a key. Even `never` asks about a new host |
| `kilit expire NAME 8h\|7d\|never` | How long your approval of a key lasts |
| `kilit revoke NAME` | Take this project's access away |
| `kilit request NAME --replace` | Enter a new key in place of one that fails. Everything else stays. Agents ask with it too |
| `kilit remove NAME` | Delete a key |

You choose both rules when you save a key and can change them later. Agents can only make
them stricter: asking less or lasting longer needs your approval.

The tray icon opens the same things in a window; **+** adds a key there. Try it with
[`examples/image-page`](examples/image-page/server.js).

### Another key per environment or project

A variable and the key that it gets can have different names, so `FAL_KEY` can be one key
while you develop and another for staging:

    kilit request FAL_STAGING --as FAL_KEY --env-file .env.staging --host fal.run
    kilit run --env-file .env.staging -- npm run dev

The first command writes `FAL_KEY=secret://FAL_STAGING` to `.env.staging`. With `--env-file`,
`run` and `list` read only the files that you name, not `.env` and `.env.local`. Name several to
combine them: a later one wins, and a plain value in it takes the reference away. Kilit takes
only the `secret://` lines from these files. Other settings are for the app to load. To use one
key everywhere, keep its name and nothing changes.

`--env-file` chooses keys, it is no security boundary: an agent can name any file. What protects
a key is its own approval, and `kilit ask FAL_PRODUCTION every-run` to be asked before each run.
Before you commit a `.env.production` with a reference, know that tools such as Next.js also
read it in a real deployment, where there is no Kilit to replace it.

### Clients

A program works if it uses the proxy and the certificate in its environment. `kilit run` sets
both. These were run on macOS and Linux against a test server with HTTPS:

| Client | Result |
|---|---|
| Node 24 and 26, `fetch` | works |
| curl 8.7 and 8.14 | works |
| Python `urllib`, `requests` 2.32, `httpx` 0.28 | works |
| Python `openai` 2.8 | works |
| Python `aiohttp` 3.13 | only with `ClientSession(trust_env=True)` |
| Node 20, `fetch` | does not work, because it ignores the proxy |
| Any client with the key in the address or in Basic auth | does not work: the key is not filled in |

After you take the access away, the next request gets the answer 403, which says so. That a
service is known to Kilit does not mean that its SDK was tried. [Try another
one](crates/cli/tests/clients/run.sh).

An MCP server that needs a key is started the same way. For
[`examples/mcp-server`](examples/mcp-server/server.mjs), in the project's folder:

    kilit request DEMO_API_KEY --host api.example.com
    kilit run -- node server.mjs

In the settings of an agent, `kilit` is then the command, and `run -- node server.mjs` are its
arguments. It has to start in the project's folder, because the access belongs to that.

### Agents with a sandbox

Some agents run commands in a sandbox that keeps them away from Kilit's service. `kilit` then
says so, and the agent has to run the same command outside the sandbox, which you allow.

**Grok Build**, formerly Cursor, asks with a card: choose *Run*. To be asked less, add
`kilit list` and `kilit request` to the terminal allowlist in its settings, under *Agents*.
Do not add `kilit` or `kilit run`: commands on [that
list](https://docs.grok.com/build/agents-window/agent/security/run-modes) run outside the sandbox
without asking, and `kilit run` starts any command. Tried with version 3.36 up to its question,
not yet what follows after *Run*.

### History

    kilit history --key FAL_KEY --project . --tool codex --day yesterday

In the window, *Activity* shows the same with the same filters, for all keys or from the page
of one.

Kilit writes down when a key was asked for, allowed, declined, taken away, used or blocked:
the time, the name of the key, the project's folder name with a short id, the agent and the
host. It does not keep keys, placeholders, whole paths, addresses of pages, headers or
contents. All of it stays on your computer. An event is deleted from the file 30 days later, at
most ten minutes late, or earlier when there are more than 10,000: then about 500 of the oldest
go. While Kilit does not run, the file stays as it is until Kilit starts and is used again.
`--project .` means the project that the folder belongs to.

*Used* means that a request with the key went to an approved host, also a `GET`, which the
daily limit does not count. It does not mean that the host did what was asked. A WebSocket
counts once. The agent is a guess from the names of programs, and a program reports its own
project, so neither proves who it was. If a `kilit run` is blocked again and again for the same
reason, only the first time of a day is written down.

`kilit history off` stops it; what is there still ends after 30 days. `kilit history clear`
deletes it now. Both need your approval, and neither changes keys, access or today's counts.
Uninstalling deletes the history together with the keys, or keeps both. The history helps you
remember; it is not proof. It lies beside the saved keys, where only the service's account and
administrators can read or change it. It is not encrypted, so you can see it without unlocking
your keys.

## How it works

```
 app ── placeholder ──▶ secretd ── real key ──▶ api.example.com   approved
                           │
                           └───── placeholder ─▶ anywhere else
```

`kilit run` starts your command with random placeholders and a local HTTPS proxy that
lives as long as the command. The background service, `secretd`, only opens connections
to hosts you approved for that project; everything else passes through encrypted. It is
the only program that holds keys, and no command or message returns one. An app that reads
`.env.local` itself sends `secret://FAL_KEY` instead of the placeholder; that works too, if
the run selected that key. Otherwise the request is refused.

When access expires or you take it away, open requests and WebSockets with that key end, too.
A command that still runs is told so with its next request, and has to start again after you
allow it again.
After three declined requests, Kilit asks nothing new for up to ten minutes, whichever
project or key it is about. That includes your own changes if you cancelled the system's
prompt three times. Between two prompts of the system there is a short pause, so that a
touch for one does not answer the next. Still read what each says: an agent can ask for
something of its own while you answer another request.

Only headers for authentication get the real key, such as `Authorization` and `X-Api-Key`.
For the services that `kilit add` knows, only the headers that the service itself uses do.
If the host repeats the key in its response, `secretd` replaces it with `*`.

| | Keys are stored in | You approve with |
|---|---|---|
| macOS | encrypted files of a separate `_secretd` user | Touch ID or login password |
| Linux | files of a separate `secretd` user | polkit: password or fingerprint |
| Windows | encrypted files of a separate service account | Windows Hello |

### Built with

| Part | |
|---|---|
| Everything | [Rust](https://www.rust-lang.org), in one workspace |
| Window and tray icon | [Rune](https://github.com/anomalyco/rune), which draws the same window on all three systems |
| Terminal interface | [Ratatui](https://ratatui.rs) |
| Proxy | [Tokio](https://tokio.rs) and [rustls](https://github.com/rustls/rustls) with AWS-LC |
| Key storage and approval | What the system offers, see the table above |

Rune is young and has no stable release yet, so Kilit uses a fixed version of it, and only
the window depends on it. The command and the terminal interface work without it.

## What it does not protect against

- **An agent can do everything the key allows** at the hosts you approved, also delete or
  buy something. Kilit does not look at what a request does. Prefer keys that the provider
  lets you restrict.
- **The daily limit counts requests, not money**, and only those that are not `GET`. One
  request can be expensive, and a WebSocket counts once. Set a spending limit at the
  provider too.
- **An approved host that sends the key back in a form of its own**: in separate parts,
  reversed or encrypted, or inside a compressed file. Copies as they are, and in Base64,
  hex, URL, JSON or HTML encoding, are hidden in responses and WebSocket messages.
- **While you enter a key.** Kilit clears a pasted key from the clipboard once it is saved,
  or tells you to. Until then other programs may read it, a clipboard history may keep it, and
  a program that records your keyboard or imitates Kilit's window can still get it.
- **A copy of the disk, on Linux and on Macs without a Secure Enclave.** Kilit does not encrypt
  saved keys there. Use a disk encryption, such as LUKS or FileVault.
- **Administrators.** Passwordless `sudo`, the `docker` group and WSL's root let an agent
  read the keys. The installers for macOS and Linux warn about them.
- **Programs with your rights that want to get in the way.** They can decline requests in your
  name or keep the service busy, so that you have to wait. That gets them no key.
- **Projects pretending to be another project.** Access per project prevents mistakes,
  not attacks: a program reports its own folder.
- **Keys that are not sent in an HTTPS authentication header**, such as those in URLs,
  bodies, cookies, Basic auth, SSH or databases. Kilit does not fill them in, so they stay
  as unprotected as before. [More that does not work](#what-does-not-work-yet)

Production needs its own secret store. This is for development on your computer.

## What does not work yet

- Keys outside HTTPS authentication headers: in URLs, bodies, cookies, Basic auth, SSH or
  databases. A header counts if its name ends in a word like `key`, `token` or `authorization`.
- Permission for all hosts of a domain that strangers share, such as `*.vercel.app`. Name
  your own host.
- Downloading only a part of a file with a key: the host is asked for the whole file.
- Certificates that only you trust on macOS, not an administrator, and responses that are
  compressed with anything but gzip or deflate although `secretd` asks for neither.
- Programs that ignore `HTTPS_PROXY`. Node needs version 22.21 or 24.5 and later.
- Go programs on macOS and Windows, and `curl.exe` and .NET on Windows, which only
  trust the system's certificates.
- Two values under one key name: all projects share the one `FAL_KEY`. Save another value
  under another name and [refer to it](#another-key-per-environment-or-project).
- A company proxy: `kilit run` replaces an existing `HTTPS_PROXY`.
- Approving over SSH on macOS. Someone has to be logged in on the Mac's screen.

## Roadmap

- [ ] A recovery password on macOS, for saved keys on a new Mac or after a repair
- [ ] Ready-made downloads for macOS that Apple has checked (notarized)
- [ ] A trial on real Windows computers

## Develop

    make test                                                      # format, lints and all tests
    cargo run -p kilit-app -- --snap window.png --scene typed      # a picture of the window

| Crate | |
|---|---|
| `protocol` | Messages between the service and its clients |
| `providers` | The known services. To add one, extend the table and follow [the rules for logos](crates/providers/icons/README.md) |
| `core` | Grants, approvals and the proxy, the same on every system |
| `platform` | Storage, authentication and connections for each system |
| `secretd` | The background service |
| `client` | The connection to it, shared by the two below |
| `cli` | `kilit`, with the terminal interface and the installers |
| `app` | The window and tray icon. The only crate that uses Rune |

The tests run the real command with Node, curl and Python against a fake server. [How to
run them and report a bug](CONTRIBUTING.md). The product's name is set in [`brand.env`](brand.env).

Please report security problems [privately](SECURITY.md), not in a public issue.

## License

[MIT](LICENSE), with two exceptions. The [logos of services](crates/providers/icons/README.md)
belong to their owners, who have nothing to do with Kilit. The [list of shared
domains](crates/providers/src/shared_domains.txt) comes from the [Public Suffix
List](https://publicsuffix.org) and stays under the [Mozilla Public License
2.0](https://mozilla.org/MPL/2.0/).
