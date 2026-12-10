# Bastion Appliance Support

[简体中文](zh-Hans/bastion.md)

A bastion appliance fronts other SSH targets. The application does not tunnel
through it; the SSH handshake terminates on the appliance itself, the appliance
asks for the target account on its own terminal, and the target session then
runs inside that appliance session.

This document describes the protocol as measured on the appliance, the data
model, the two session modes, and the single-session constraint that shapes
every bastion code path.

## Find the owner

| Change | Start here |
| --- | --- |
| Appliance profiles, login-string assembly, connection modes | [Connection model](../../crates/oxideterm-connections/src/store/types.rs) (`BastionProfile`, `BastionConnectionMode`, `BastionCharset`, `bastion_login_string`) · [Profile store](../../crates/oxideterm-connections/src/store/bastion.rs) |
| Terminal prompt responder | [Shell login automation](../../crates/oxideterm-ssh/src/transport/shell_login.rs) · [Transport wiring](../../crates/oxideterm-ssh/src/transport/client.rs) |
| File-transfer handshake | [SFTP bastion handshake](../../crates/oxideterm-sftp/src/bastion.rs) · [Session open](../../crates/oxideterm-sftp/src/session/basic.rs) |
| Config assembly for saved and form paths | [Saved connection](../../crates/oxideterm-session-adapter/src/ssh.rs) · [Connection form](../../crates/oxideterm-gpui-connections/src/conversion.rs) |
| Appliance settings page | [Bastion settings page](../../crates/oxideterm-gpui-settings-view/src/bastion_page.rs) |
| Single-session enforcement | [Connection registry](../../crates/oxideterm-ssh/src/connection_registry.rs) · [SFTP backend](../../crates/oxideterm-gpui-app/src/workspace/sftp.rs) |

## The login string names the resource

A connection that selects a bastion stores the **resource id** in its address
field, not a hostname. The application assembles the login string the appliance
expects and sends it as the SSH account:

```
{account}#{charset}#{resource_id}#{SSH|SFTP}#
```

For example, the appliance account `BASTION_ACCOUNT`, charset `UTF-8` and
resource `477` produce `BASTION_ACCOUNT#UTF-8#477#SSH#`. The first segment is
the appliance's own account name, which it also accepts on its own; the
charset and the account live on the appliance profile, so a new appliance
needs no code change.

The appliance profile carries **one** account field. Earlier releases wrote the
same value twice, once as `username` and once as `login_prefix`, and used the
two names for different things; both names still resolve to the single
`BastionProfile::account` field, so an existing store file keeps working
without a rewrite.

`bastion_login_string` in [`store/types.rs`](../../crates/oxideterm-connections/src/store/types.rs)
is the only place that builds the string. It is a pure function, so the
combinations are cheap to test: direct or menu mode, SSH or SFTP, UTF-8 or GBK.

The resource id cannot be concatenated into a path. The appliance's directory
names carry the address and a remark, so the directory has to be located at
runtime by matching its `[<id>]` prefix.

## Two modes

`BastionConnectionMode::Direct` sends the full login string and reaches the
target without further questions. `BastionConnectionMode::Menu` sends only the
appliance account; the appliance then shows its own selection list and the user
picks the target. The menu mode arms no responder — the appliance asks for
nothing, so there is nothing to answer.

```
[1] > Start New Selection.(UTF-8 character)
[2] > Start New Selection.(GBK character)

History sessions:
[3] < <target-host>       root  SSH  UTF-8

[q] < Quit.

Choice:
```

## The terminal exchange has two password phases

The appliance completes the SSH handshake with its own credentials and then
asks for the target account on the terminal, as ordinary output:

```
Login: root                       → target account
Password:                         → appliance password
Prepare to login to the target device, Please wait a second.
Password:                         → target password
```

Some appliances ask whether they may keep the secret between the two phases,
and wait for an answer before they open the target session:

```
Login: root                       → target account
Password:                         → appliance password
Remember password?[Y/n] n         → declined
Prepare to login to the target device, Please wait a second.
Password:                         → target password
```

The responder declines that offer, so no secret stays in the appliance's
cache and the next session repeats the exchange.

The first password validates the account against the appliance's own portal;
the second one reaches the target device. `ShellLoginCredentials` therefore
carries both secrets, and the responder answers the account once and the
password within a bounded budget so a rejected secret is never resent
forever.

So the appliance profile's password field holds the **appliance's** secret,
and the target device keeps its own secret on the target connection. The
target account and the target password are not stored on the profile.

The file-transfer handshake is different: its password placeholder takes the
**target** password, not the appliance's. Renaming that placeholder with the
appliance secret fails, which is why the transfer path reads the target
connection's password while the terminal path reads the profile's.

The responder observes the channel output before the bytes reach the
terminal, so a typed password never enters the local buffer, a session
recording or a log.

The appliance only accepts `keyboard-interactive` authentication; `password`
is rejected. The transport already falls back from `password` to
`keyboard-interactive`, so a password profile works.

## The file-transfer handshake rebinds the session

Opening the SFTP subsystem on the appliance yields the appliance's own virtual
tree, not the target's:

```
/                        → ["NSFLogin"]
/root                    → ["UTF-8", "GBK"]
/root/UTF-8              → ["[477] <target-host> (target-1)", "[628] <other-target> (target-2)", ...]
/root/UTF-8/[477] .../SFTP → ["rename this file for username", "rename this file for password", "login"]
```

The handshake renames the two placeholder files to the target account and the
target password, then lists the `login` directory. **Listing that directory is
the rebind**: afterwards `/root` serves the target's real filesystem.

```
1. rename "rename this file for username" → <target account>
2. rename "rename this file for password" → <target password>
3. list <target_dir>/login                 ← the rebind happens here
4. poll until /root serves the target's home
```

The rebind is asynchronous, so the handshake polls rather than assuming the
switch already happened. A handshake that fails must report the error; serving
the appliance's virtual tree as if it were the target's filesystem would be
silent data corruption.

Writes need `create()`, `write_all()`, `sync_all()` and `close()`. A bare
`write()` without a handle fails with `No such file`.

## One session per authenticated connection

The appliance grants **one session at a time**. A second channel on the same
connection is refused, and the appliance prints its own rejection:

```
Authentication failed
Error Occurs in User's Environment.
Session Closed!
```

These strings appear nowhere in the repository, the locale packs or any
dependency — they are the appliance's output. They also arrive *before* the
`Login:` prompt, which means the session was refused after authentication
rather than by the prompt responder.

Two application paths open extra channels behind the visible terminal, and both
had to be kept away from a bastion connection.

**The environment probe.** The connection registry starts a remote-environment
detection task once a visible terminal is ready, and that probe opens a second
shell channel to run its commands. On a bastion connection the probe takes the
appliance's only session, so the terminal channel is the one that gets refused.
A direct connection never starts the probe, which is why the live tests passed
while the application failed.

`SshConfig::is_bastion` marks the transport, and the registry skips the probe
for it:

```rust
/// True when the transport terminates on a bastion appliance rather than on
/// the target itself.
///
/// Such an appliance grants a single session per authenticated connection,
/// so the connection must not open additional channels behind the visible
/// terminal.
#[serde(skip)]
pub is_bastion: bool,
```

**The file manager.** With the terminal holding the session, the transfer
channel is refused with `SFTP subsystem not available: sender dropped`. The
variable is the session count, not the login string:

| Case | Login string | Sessions | Result |
| --- | --- | --- | --- |
| A | `#SFTP#` | SFTP only | works |
| B | `#SSH#` | terminal + SFTP | refused |
| C | `#SSH#` | SFTP only | works |
| D | `#SFTP#` | terminal + SFTP | refused |

A bastion node therefore browses and transfers over a **dedicated
connection**, which has a session of its own. The application already has that
mechanism for `SshChannelStrategy::DedicatedPerConsumer`;
`SftpRemoteBackend::node_is_bastion` routes a bastion node through it.

The cost is one extra SSH handshake each time the file manager opens.

The appliance also takes a moment to release a finished session, so a
connection that starts right after another one ends can still be refused. The
live tests therefore run one at a time with a pause between them.

## Credentials stay in the keychain

The store file keeps only a keychain reference. The appliance secret is
resolved from the OS keychain at connection time, and the target password
stays the target connection's own secret. `BastionProfile::plaintext_password`
is a runtime-only hand-off channel (`skip_serializing`) for a caller that
already holds the secret, so the credential is not fetched twice.

A bastion connection needs its target password **at connect time**, not only
at launch, because the appliance asks for the target account on the terminal.
The connection form therefore keeps that password in the keychain even when
the user did not ask for it, and the launch does not also carry it, so the
secret has exactly one owner.

A connection that reaches a bastion without a target password has nothing to
answer the appliance's prompt with. It must stop before the appliance is
dialled: the appliance would answer with its own rejection text, which reads
like a broken feature rather than a missing credential.

Both secrets are `Zeroizing`. The renamed password in the SFTP handshake
appears in the protocol frames, so it must not reach a log line, a diagnostic
dump or an audit record.## A missing appliance secret must stop the connection

The handshake terminates on the appliance, so continuing after the appliance
secret is missing would dial the target directly and bypass the appliance.
`bastion_endpoint_from_saved_connection` returns a `Result`; a missing profile
or a missing secret stops materialization instead of falling back. The form
path reports the same condition as a user-facing error.

## Verify

The live tests need a reachable appliance and stay `#[ignore]`d:

```bash
cargo test -p oxideterm-ssh --test bastion_live -- --ignored
cargo test -p oxideterm-ssh --test bastion_sftp_live -- --ignored
cargo test -p oxideterm-session-adapter --test bastion_app_path -- --ignored
```

`bastion_app_path.rs` drives the application's own path — the saved
connection yields the config, the registry owns the transport — and covers the
terminal, the file transfer, and the file transfer while the terminal holds
the session. Disabling the `is_bastion` check makes it reproduce the appliance
rejection, which is what proves it covers the failure.

The remaining checks are the ordinary ones:

```bash
cargo test -p oxideterm-ssh --lib
cargo test -p oxideterm-session-adapter --lib
cargo check --workspace
python scripts/quality/audit_i18n.py
python scripts/quality/audit_tests.py
cargo fmt --all -- --check
```

## Known limits

- The appliance grants no environment details for a bastion connection, so
  interface elements that depend on the remote environment are unavailable.
- The file channel needs its own connection, so opening the file manager costs
  an extra SSH handshake.
- The SFTP handshake runs only on the primary SFTP channel. Directory batch
  transfers reuse the switched session state on their sibling channels.
- The rename target carries the password, so it must stay out of every log
  and diagnostic path.
