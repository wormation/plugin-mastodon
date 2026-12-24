# Mastodon for Wormation

Version 0.1.0 adds two nodes under **Integrations**. **Mastodon Read** looks
up accounts and reads statuses. **Mastodon Publish** creates text statuses
and replies. Both use the instance selected in **Credentials**.

## Install and connect

1. Install `mastodon-0.1.0.wormation-plugin` in the tenant. The packer,
   server and workers must support plugin protocol `0.3.0` and the cluster
   must have it active. Review the package source and digest, approve the
   **Mastodon account** credential type and enable the package. Local builds
   are unsigned. Follow the installation's signature policy.
2. On your Mastodon instance, open **Preferences → Development**, create an
   application and obtain a **user access token**. Give a reader
   `read:accounts` and `read:statuses`. Give a separate publisher
   `write:statuses` and `read:accounts` for connection testing.
3. In the node's first field, create a **Mastodon account** with the HTTPS
   origin (e.g. `https://social.example.org`) and token, without the `Bearer`
   prefix. **Test** uses `GET /api/v1/accounts/verify_credentials`. Success
   confirms the identity; posting permissions are checked when you publish.
   Rotate revoked or expired tokens in Credentials.

The worker supplies authentication only to the selected origin. Private
addresses also require the installation administrator's allowlist for this
tenant. Redirects are refused. No token belongs in a node expression.

## Read statuses

Import [smoke.json](smoke.json) into a tenant with the matching package
digest. Select the reader on both nodes, replace `alice@example.org` with
an account known to your instance and run the draft. It makes no writes.

| Operation | Input | Result per input item |
|---|---|---|
| Look up account | `alice` or `alice@example.org` | Account with `id` and `acct`. Unknown remote accounts can return 404. |
| List account statuses | Account ID, limit 1–40 (default 20), optional Max ID | One item per status, in order, including boosts and replies. An empty page produces no items. |
| Get status | Status ID | One status, including `content` and nested account. |

Use `{{ $json.id }}` for the account ID after lookup. Keep IDs as decimal
strings and use the same instance throughout. For older posts, pass the
last status ID as **Max ID** in a bounded loop with the same account. Stop
on an empty page or repeated cursor. Use Schedule and deduplicate by instance
and ID for polling. API output can contain private posts and HTML. Restrict
access to execution history and sanitize HTML before displaying it.

## Publish and reply

Each incoming item creates one post. Check the input count before testing a
publisher. Set **Text** and explicitly select **Public**, **Unlisted** or
**Followers only**. **Content warning** sets `spoiler_text`. The instance
enforces its own length limits. For a reply, set **Parent status ID** to
`{{ $json.id }}` from a previous status on the same instance. Choose an
appropriate audience and include any mentions yourself.

Set **Idempotency key** to a unique value per logical post, such as a stable
event ID. Use 1–128 printable ASCII characters without spaces. Mastodon can
remember a key for up to one hour. Reusing the same key across different
items can suppress intended posts.

Reads support host retries. Publishing disables automatic retries. If a
timeout, server error or invalid response leaves a post unconfirmed, check
the account before rerunning. Earlier posts remain published. Retry only
missing items. Check permissions on 401/403, check content on 422 and wait
on 429. Stop on failure or enable the node's error output to continue.
Limits: 1,024 inputs, 15 per window, 2 MiB per HTTP body, 16 MiB of output
across windows. Lower host limits apply.

## Build and test

Use Rust 1.99, `wasm32-unknown-unknown`, `wasm-tools` 1.264 and Python 3.11+.
With the standard sibling checkouts, run from this directory:

```sh
rustup target add wasm32-unknown-unknown
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
sh build.sh
python3 check.py
../../wormation/target/debug/wormation-server plugin pack \
  --manifest manifest.toml --component plugin.wasm \
  --output mastodon-0.1.0.wormation-plugin
```

Use a fresh output path for each build. `check.py` runs the Rust tests and
checks the component interfaces and embedded notices. The offline CLI has
no HTTP grant. For an installed test, use Docker, OpenSSL, the Wormation
debug server, the test worker built by `python3 crates/plugin-host/fixtures/mock_worker.py`
from the core root, and the Admin UI dependencies including Chromium:

```sh
python3 -B parity.py --editor
```

Set `WORMATION_SERVER` to override the default debug server path.
The test uses disposable Postgres, a real server and a worker whose transport
routes both HTTPS origins to local fixtures. It needs no Mastodon account.
Use `--bundle PATH` for a different build and `--export-smoke` to regenerate
the example for that digest. After release, `--marketplace --bundle PATH`
checks the downloaded artifact against `wormation/plugin-mastodon` and
imports the example in a fresh tenant. Apply the `wormation-plugin` topic
to the public repository. Keep prior versions enabled for pinned workflows
and queued runs. Upgrade in a draft and verify reads before enabling writes.

## Source and licenses

Plugin code: [MIT](LICENSE). The WASM guest uses a [model-only build](vendor/megalodon)
of [megalodon-rs 1.3.0](https://github.com/h3poteto/megalodon-rs/tree/2c3f942185eb6b07e4e8ffacd6cfbc13ab913922).
It constructs the library's request options and decodes Mastodon wire types
before returning the original objects. The native client pulls in unsupported
network and randomness dependencies, so Wormation handles HTTP via `http-fetch`.

`python3 tools/models.py --check` verifies the generated source and license
against the checksum-pinned crates.io archive. Supply `--archive PATH` to
use a local copy. Omit `--check` to regenerate them. Review changes to the
generator, model manifest and lockfile together before updating this pin.

The vendored code is used under Apache-2.0, as stated in the 1.3.0 release
README and its [license file](vendor/megalodon/LICENSE.txt). Upstream [changed
MIT to Apache-2.0](https://github.com/h3poteto/megalodon-rs/commit/5368d4f46a7a8d2bfb66d50e804a613aa04c3279)
before this release, although Cargo metadata still says MIT. The component
includes that license and a [modification notice](vendor/megalodon/NOTICE).

Upstream code after 1.3.0 is [licensed under AGPL-3.0](https://github.com/h3poteto/megalodon-rs/commit/f40a5999dc52e50e71298c02edfbf245e8229664).
Do not take code from later revisions into this plugin without a license review.
