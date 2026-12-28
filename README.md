# vcsstar

VcsStar is a self-hosted collaboration platform for Git. One repository
can connect to multiple GitHub and GitLab repositories. People can change
code and collaboration records in any connected system. VcsStar sends
those changes to the other destinations under the repository conflict
policy. Protected branches accept updates from one configured authority.
Each destination keeps control of its own access rules.

- Rust services, one binary with roles (`api`, `git-ssh`, `dispatcher`,
  `sweeper`, `hook-worker`, `mirror-worker`, `ingest-worker`,
  `repack-worker`), stateless pods that scale out.
- Refs in Postgres with compare-and-swap, history as immutable packfile
  segments in an S3-compatible object store, node caches that rebuild
  themselves.
- Login through LinkKeys or an administrator-created local account. A
  LinkKeys binding permanently disables local password login for that account.
  API tokens, service accounts, and provider account links remain available.
- Default branch protections cover `main`, `master`, `dev`, `stage`,
  `default`, and the current default branch. Git signatures are not required.
  Overrides name specific accounts; an admin role alone does not bypass a rule.
- GitHub and GitLab imports include closed and merged requests, comments,
  reviews, and statuses. Each connection has separate mappings and sync
  progress. API limits can use attributed summaries.
- A comment, status, request, or ref change syncs as one record task, in
  seconds. Most connection passes read only changed requests; a full pass
  runs about every six hours and reads on parallel threads.
- Conflict policies select a preferred source or an assigned resolver.
  Conflicts stop only the affected item. See [GitLab and sync setup](docs/gitlab.md)
  for setup, API operations, and prototype limits.
- Issues and labels. Issues and pull requests use one number sequence.
  Pull requests and issues have labels and assignees. Pull requests also
  have requested reviewers and a draft state; a draft cannot merge. These
  records sync with GitHub in both directions with few API calls. Every
  change writes an outbox event, which webhooks and the event stream send.
- Forks into any organization on the instance and pull requests back from
  them; side by side or in-line diffs with syntax highlighting; rendered
  markdown and mermaid diagrams.
- Roles on organizations, repositories, and the instance (admin, viewer);
  the UI shows each caller only what their role allows.
- A CSIL contract (`csil/vcsstar.csil`) that every client, the web UI, and
  the `vcsstar` CLI are generated from. Every capability is an operation in
  that file first.

## Install the CLI

From this checkout, run `./tools.sh install-cli` to install the latest GitHub
release. This command needs Bash, curl, jq, tar, and a SHA-256 tool.
To build and install from source, run `./tools.sh build-install-cli`.
Both commands install in `~/.local/bin`. Set `VCSSTAR_BIN_DIR` to use
another directory on your `PATH`.

For a manual installation, open the [GitHub releases](https://github.com/catalystcommunity/vcsstar/releases).
Select a `vcsstar/vX.Y.Z` release. Download the archive for your system.
Each archive has the name `vcsstar-X.Y.Z-<target>.tar.gz`.

| System | x86-64 | ARM64 |
| --- | --- | --- |
| Linux with glibc 2.28 or later | `x86_64-unknown-linux-gnu` | `aarch64-unknown-linux-gnu` |
| macOS | `x86_64-apple-darwin` | `aarch64-apple-darwin` |
| Windows | `x86_64-pc-windows-gnu` | `aarch64-pc-windows-gnullvm` |

Extract the archive with `tar -xf <archive>`. Put the executable in a
directory on your `PATH`. Its name is `vcsstar.exe` on Windows and
`vcsstar` on Linux and macOS.

```sh
vcsstar --version
vcsstar login https://vcsstar.catalystsquad.com
vcsstar whoami
```

For another instance, use its URL in the login command. The CLI opens the approval page in your browser. Confirm the code shown
in the terminal. Use `--no-browser` to open the printed URL yourself. The CLI saves the instance and token
in a profile for subsequent commands. By default, the CLI token uses all
permissions of the signed-in account. To limit the token, add
`--scopes repo:read,pr:read` to the login command.

## Edit a pull request or a comment

Use the repository name and the pull request number. Specify the title,
the description, or both. The command changes only the fields that you
specify. To clear the description, use `--body ""`.

```sh
vcsstar pr edit org/repo 42 --title "Update the setup instructions"
vcsstar pr edit org/repo 42 --body "Add the steps for Linux."
```

To change a comment, list the comments first. Replace `COMMENT_ID` with
the value of `id` for the applicable comment.

```sh
vcsstar pr comments org/repo 42
vcsstar pr edit-comment org/repo 42 COMMENT_ID --body "The tests passed."
```

For an issue, use `vcsstar issue` in place of `vcsstar pr`. Use
`vcsstar pr --help` or `vcsstar issue --help` to see all commands.

## Run a server with Docker Compose

Use Docker Compose v2 on a host that can run Linux x86-64 containers.
Download `compose.yaml` from the same GitHub release to use its server
version. The [Compose file in this checkout](compose.yaml) uses the
`stable` image tag. Set `VCSSTAR_TAG` to select a specific release.

1. In the directory with `compose.yaml`, run this command once with
   Python 3. Keep the resulting `.env` file for subsequent starts and backups.

   ```sh
   python3 - <<'PYTHON'
   import base64, os, secrets, uuid
   os.umask(0o077)
   with open(".env", "x") as config:
       print("POSTGRES_PASSWORD=" + secrets.token_hex(24), file=config)
       print("VCSSTAR_CREDENTIAL_KEY=" + base64.b64encode(secrets.token_bytes(32)).decode(), file=config)
       print("VCSSTAR_ADMIN_ID=" + str(uuid.uuid4()), file=config)
   PYTHON
   ```

2. On a new installation, provision the SSH host key in the persistent
   repository volume. Keep the existing key during an upgrade.

   ```sh
   docker compose run --rm --no-deps --entrypoint sh vcsstar -ec '
     key=/var/lib/vcsstar/repos/ssh_host_ed25519_key
     mkdir -p /var/lib/vcsstar/repos
     if [ ! -e "$key" ]; then ssh-keygen -q -t ed25519 -N "" -f "$key"; fi'
   ```

   Start the services. The readiness check returns `ready` when the server
   can use PostgreSQL.

   ```sh
   docker compose up -d
   curl --retry 30 --retry-delay 1 --retry-all-errors -fsS http://127.0.0.1:8080/readyz
   ```

3. Create the first administrator token and send it directly to the CLI.
   Use the `local` profile to check the account.

   ```sh
   docker compose exec -T vcsstar sh -c \
     'exec vcsstard bootstrap-token --identity "$VCSSTAR__INSTANCE_ADMINS" --handle admin' |
     vcsstar login http://127.0.0.1:8080 --name local --token-stdin
   vcsstar --profile local whoami
   ```

For browser access, create a local account. Enter a password of at least
15 characters at the prompt.

```sh
python3 -c 'import getpass, json; print(json.dumps({"username": "owner", "password": getpass.getpass("Password: ")}))' |
  vcsstar --profile local api Instance create-local-account --input -
```

Open `http://127.0.0.1:8080/auth/login` and use the local account form to
sign in as `owner`. The `local` CLI profile keeps the administrator token.

Compose binds HTTP and Git SSH to localhost. PostgreSQL stores metadata,
Corndogs stores queued work, and the server stores Git history and the SSH
host key in named volumes. Keep all three volumes and the credential key.
Use `docker compose down` to stop the instance and keep its data.

## Read first

| Document | What it covers |
| --- | --- |
| [`docs/architecture.md`](docs/architecture.md) | The pieces and how they fit, with diagrams: a push, the GitHub mirror both ways, outage behaviour, identity |
| [`docs/gitlab.md`](docs/gitlab.md) | GitLab and GitHub connection setup, conflict policy, and limits |
| [`CLAUDE.md`](CLAUDE.md) | The rules each piece follows, roles, configuration, local development, deployment |
| [`csil/vcsstar.csil`](csil/vcsstar.csil) | The contract |
| [`deploy/values-example.yaml`](deploy/values-example.yaml) | Template for an instance overlay (real overlays never live in the repository) |

## Local development

```sh
docker compose -f dev/docker-compose.yml up -d   # Postgres, corndogs, SeaweedFS
. dev/env.sh
diesel migration run
cargo build --workspace
cargo test --workspace
```

Run the server with git serving:

```sh
VCSSTAR__REPO_CACHE_DIR=/tmp/vcsstar-dev VCSSTAR__HOOK_SOCKET=/tmp/vcsstar-dev-hook.sock \
VCSSTAR__SSH_HOST_KEY_GENERATE=true VCSSTAR__SSH_PUBLIC_HOST=127.0.0.1:2222 target/debug/vcsstard serve --roles api,git-ssh
```

The web UI lives in `ui/` (`npm ci && npm run build`); `vcsstard` serves
`ui/dist` when `VCSSTAR__UI_DIR` points at it.

## Code generation

Use the Rust version in `rust-toolchain.toml` and install its `rustfmt` component.
The commands below use the csilgen release set in `tools/csilgen.sh`.

```sh
tools/csilgen.sh ensure     # pinned csilgen and generators under .deps/
tools/csilgen.sh generate   # crates/vcsstar-types and ui/src/generated
tools/csilgen.sh check      # drift check, also run in CI
```

## Releases

After the checks on `main` pass, `semver-tags` uses the conventional
commits to select the Vcsstar version. The tag job compares the tested
commit with `main` on VcsStar, not on the GitHub mirror, because the
mirror can be behind. If VcsStar `main` is at a newer commit, that commit
gets its own release check. The job pushes `vcsstar/vX.Y.Z` and
`clients/go/vX.Y.Z` to the same commit on VcsStar in one Git operation.
The VcsStar tag event starts the release workflow, and the mirror exports
the tags to GitHub. The prepare job waits up to 30 minutes for the GitHub
tag at the same commit, then makes the draft GitHub release. The Vcsstar
tag starts six CLI builds and one server image build. The publish job
checks the archives and attaches a Compose file that uses the release
version. The public server image is
`containers.catalystsquad.com/public/catalystcommunity/vcsstar:X.Y.Z`.

Before the first release, enable the `push` and `tag_created` events for
the Reactorcide project. Apply the [release job grants](.reactorcide/secret-grants.yaml).
The tag job uses the token of the `vcsstar-release` service account
(`catalystcommunity/vcsstar/release:git`, write on this repository). The
GitHub release jobs use the CI GitHub credential. The server job uses the
container registry credential.

## Deployment

`Containerfile` builds the server and CLI images; `helm/vcsstar` is the chart.
Postgres comes from CloudNativePG, work capture from corndogs, history from any
S3-compatible store. Secrets reach the cluster from the reactorcide secret
store through the deploy job; instance overlays describe a network and are
never committed. See the deployment section of `CLAUDE.md`.

## Layout

```
csil/vcsstar.csil        contract (wire-ids on every service and op)
crates/vcsstar-types     generated Rust types, client, server (committed)
crates/vcsstar-transport carriers: Rocket mount, TCP, WS, events driver
crates/vcsstar-db        Diesel schema, models, migrations runner
crates/vcsstar-core      domain: authz, outbox, orgs, repos, PRs, connection sync
crates/vcsstar-vcs       VcsBackend trait and the git backend
crates/vcsstar-store     refs (Postgres) and history segments (object store)
crates/vcsstar-workers   corndogs loops: dispatcher, sweeper, mirror, hooks, ingest, repack
crates/vcsstard          server binary with role flags
crates/vcsstar-cli       the vcsstar CLI
migrations/              Diesel migrations (raw SQL)
ui/                      web UI: TypeScript on Zest web components
helm/                    chart; .reactorcide/ CI and deploy jobs
```

Documentation follows ASD-STE100 Simplified Technical English.

## License

vcsstar is licensed under the Apache License, Version 2.0. Refer to
[`LICENSE`](LICENSE) for the full text.

## Cold-storage audits

The sweeper verifies every repository each Sunday at 06:00 UTC. For each repository, it reads the live pack files and indexes from object storage into a temporary Git repository. It checks pack integrity and the objects reachable from all stored refs. See the sweeper logs for failed repository IDs and totals.

An instance admin with the `admin` scope can read and change the settings. The schedule has five UTC cron fields. The default is `0 6 * * 0`. The worker limit is the number of configured GitHub Apps times the multiplier (default 3). With zero Apps, the sweeper logs an error if there are repositories to audit. If a previous audit is still active, the sweeper logs an error and skips that occurrence across the instance.

```sh
vcsstar api Instance get-audit-settings
vcsstar api Instance set-audit-settings --set 'schedule=*/5 * * * *' --set parallelism_multiplier=2
```

## Create an empty repository

Open the organization and select **New repository**. Organization members can create repositories and push their first commit. Organization admins manage repository permissions. If the organization has a GitHub owner, select the GitHub option to create an empty repository there and sync changes in both directions.

The CLI supports the same operation. Omit the flag to create only the local repository.

```sh
vcsstar repo create my-org/my-project --sync-to-github
```

Give each GitHub App installation for the linked organization the **Repository creation** permission with write access. Approve the permission change in the GitHub organization. An organization credential can also create the repository if it has the required permission. Vcsstar creates a private GitHub repository for local `org` and `private` visibility. For an existing GitHub repository, use the import action on the organization page. The **Sync** tab shows the connection status and any error. [GitHub repository creation permissions](https://docs.github.com/en/rest/repos/repos#create-an-organization-repository)

## Create your own repositories

Each person who signs in can make one personal organization. No instance role is necessary. Select **Create personal organization** on the home page, or use the CLI:

```sh
vcsstar api Orgs create-personal --set name=my-name
vcsstar repo create my-name/my-project --visibility private
vcsstar repo create my-name/my-page --visibility public
```

You are the only member. To give another person access, add a grant on the repository. An operator sets the maximum number of repositories with `VCSSTAR__PERSONAL_REPO_LIMIT` (chart: `server.personalRepoLimit`, default 100). The value `0` stops new personal organizations and new repositories in them.

To sync with GitHub in both directions, use your own GitHub App or a personal access token:

1. On GitHub, make a GitHub App. Give it write access to contents, pull requests, issues, and commit statuses, and read access to metadata. Install it on your repositories.
2. On the page of your organization, add the App or the token under **Mirror credentials**, with the purpose `mirror_api`.
3. Set the **GitHub owner** to your GitHub user name.
4. Select **Enable** on each GitHub repository that you want to sync.

GitHub does not let an App create a repository in a personal account. Create an empty repository on GitHub first, or use a personal access token. For fast updates, set the App webhook URL to `<instance URL>/hooks/github` and add the webhook secret on the page of your organization.

## Go and Python clients

Install the Go module with `go get github.com/catalystcommunity/vcsstar/clients/go@vX.Y.Z`. Replace `vX.Y.Z` with the Vcsstar release version. For Python, run `pip install ./clients/python` and import `vcsstar_client.client` or `vcsstar_client.client_async`. Supply a transport that sends CSIL-RPC requests and returns the response variant and payload. Run `tools/csilgen.sh generate` to update all four languages after a contract change.
