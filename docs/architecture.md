# vcsstar architecture

VcsStar stores code and collaboration records. One repository can connect
to multiple GitHub and GitLab repositories. Changes from any connected
system can reach every configured destination. Each system keeps control
of its authentication, authorization, visibility, and protection rules.
Other VcsStar instances are future destinations.

The [sync guide](gitlab.md) describes setup, conflicts, history, and API
limits. GitLab.com and self-hosted GitLab use REST API v4 and HTTPS Git.
The repository guide (`CLAUDE.md`) gives the implementation rules.

## The pieces

```mermaid
%%{init: {"theme": "base", "themeVariables": {"fontFamily": "Inter, Helvetica, Arial, sans-serif", "fontSize": "14px", "primaryColor": "#f4f6fb", "primaryBorderColor": "#5b6b8c", "primaryTextColor": "#1f2a44", "lineColor": "#5b6b8c", "clusterBkg": "#fafbfe", "clusterBorder": "#c9d2e3"}, "flowchart": {"curve": "basis", "padding": 14, "nodeSpacing": 40, "rankSpacing": 60}}}%%
flowchart TB
    classDef person fill:#fff4e5,stroke:#c77d12,color:#4a2e00
    classDef pod fill:#e8f1ff,stroke:#2f66b3,color:#0f2a55
    classDef store fill:#eaf7ee,stroke:#2e8b57,color:#0d3b22
    classDef external fill:#f3e8ff,stroke:#7a3fb0,color:#2d1152
    classDef queue fill:#fff0f0,stroke:#b3402f,color:#4a1109

    subgraph People["People and tools"]
        direction LR
        dev["Developer<br/>browser · vcsstar CLI · git"]
        ci["CI and bots<br/>service account tokens"]
    end

    subgraph Instance["vcsstar instance · stateless pods, any number"]
        direction LR
        api["api<br/>CSIL-RPC · web UI<br/>git smart HTTP<br/>webhooks in · metrics"]
        ssh["git-ssh<br/>git over SSH"]
        workers["workers<br/>dispatcher · sweeper · hook<br/>mirror · ingest · repack"]
        cache[("node cache<br/>bare repositories<br/>rebuilt from segments")]
        api --- cache
        ssh --- cache
        workers --- cache
    end

    subgraph Durable["Durable state"]
        direction LR
        pg[("Postgres<br/>refs · pull requests · outbox<br/>identities · mirror state<br/>lane breakers · rate limits")]
        s3[("Object store<br/>history segments<br/>packs · bitmaps")]
        cd[["corndogs<br/>keyed tasks<br/>guarded claims"]]
    end

    subgraph Outside["Outside"]
        direction LR
        gh["GitHub<br/>mirrored repositories<br/>App · webhooks"]
        gl["GitLab<br/>Git and collaboration<br/>access token · webhooks"]
        lk["LinkKeys<br/>sign-in · application keys"]
        prom["Prometheus · OTLP"]
    end

    People -->|"HTTPS · SSH · CSIL-RPC"| Instance
    Instance -->|"rows, refs, outbox"| pg
    Instance -->|"segments"| s3
    Instance <-->|"submit · claim · park"| cd
    Instance <-->|"REST · git push · ls-remote"| gh
    gh -->|"webhooks"| Instance
    Instance <-->|"HTTPS Git · REST · webhooks"| gl
    Instance <-->|"Rp ops over TCP"| lk
    Instance -.->|"scrape · spans"| prom

    class dev,ci person
    class api,ssh,workers pod
    class pg,s3,cache store
    class gh,gl,lk,prom external
    class cd queue
```

The web UI is plain TypeScript on Zest web components; it speaks CSIL-RPC
to the api pods and nothing else. Every pod runs the roles its deployment names. The pods hold no state of
their own: sessions, tokens, refs, pull requests, the outbox, mirror state,
the GitHub lane breakers, the rate table, and the pass clocks live in
Postgres; pending work lives in corndogs; history lives in the object store.
A pod's repository cache is a disposable projection that it rebuilds in the
background after a restart. Any number of pods can therefore run every role.

## A push

Each Git operation first hydrates the node cache. The node reads the refs
and the segment manifest from Postgres and releases its database connection.
Then it downloads the missing segments and writes the refs under a lock for
each repository. It writes only the refs that differ from the cache. If a
concurrent Git process holds a ref lock, the node reads the refs again and
retries. Thus, many clones of one repository at the same time do not fail.

A clone over HTTP streams the output of `git upload-pack` to the client as
Git writes it. The node does not keep the pack in memory. Git progress and
keepalive packets get to the client while Git counts and compresses
objects, so a proxy with a timeout for a silent origin does not stop the
clone. If Git fails before it sends data, the client gets a 500 with the Git
message. If the client disconnects, the node stops Git.

The idle keep-alive time of HTTP connections (`VCSSTAR__HTTP_KEEP_ALIVE_S`,
300 s; chart `server.httpKeepAliveS`) must be longer than the idle time of
each proxy that pools connections in front of the node. If it is shorter,
the proxy can send a request on a connection that the node closed, and the
client gets a 502.

The chart writes `gateway.httpRoute.requestTimeout` into the HTTPRoute
`timeouts` (900 s). The value is a number of seconds or a duration. Gateway
API accepts at most five digits for each unit, so the chart writes seconds as
hours, minutes, and seconds (100000 becomes `27h46m40s`). `0s` removes the
limit. The chart uses only Gateway API objects; Contour is the default
parent Gateway, not a requirement.

The pre-receive hook records the branch changes and pending pull request
updates in one transaction. After Git moves the objects out of quarantine,
the post-receive hook updates each affected pull request and records its
event. If the hook fails, the sweeper retries the pending update.

The base SHA of an open pull request is the base branch tip at the last
change of its head branch, as on GitHub. A change to the base branch sets
mergeability to unknown. The next read does a trial merge with the current
base tip. A merge also uses the current base tip. If branch protection
requires the current base, a status for the previous base cannot authorize
the merge. Push to the head branch to update the request.

The read that does the trial merge hydrates the cache before its
transaction. Then it locks the repository row and the pull request row, in
that order. Each transaction that writes a ref locks the repository row, so
all writers of pull request rows use this order. Thus a read and a push
cannot deadlock. If the head or the base changed after the first read, or
if the node does not have the base tip yet, the read does not record a
result. The next read does the trial merge.

The repository setting `pr_base_follows_branch` (Settings, "Open pull
requests follow their base branch") changes this. Each change to a base
branch then also updates the base SHA of each open pull request that
targets it, in the same transaction. A CI reporter can read the new base as
soon as it receives the push event. The setting is off by default.

A merge made in VcsStar adds the trailers `Vcsstar-Original-Commit` (rebase
only), `Vcsstar-Acting-Identity`, `Vcsstar-Acting-Handle`, and
`Vcsstar-Pull-Request` to each new commit. `git interpret-trailers` adds
them at the end of the message with fixed options (`--where end
--if-exists add --if-missing add --no-divider`). If the last paragraph is
a trailer block, for example `Co-authored-by` lines, the new trailers
join that block. Otherwise one blank line comes before them. Git and
GitHub read trailers only from the last paragraph, so the original
trailers stay readable.

`Repo.allowed_merge_kinds` limits the merge methods for every target
branch, before the branch rules. See `docs/gitlab.md`, "Repository merge
methods".

```mermaid
%%{init: {"theme": "base", "themeVariables": {"fontFamily": "Inter, Helvetica, Arial, sans-serif", "fontSize": "14px", "primaryColor": "#f4f6fb", "primaryBorderColor": "#5b6b8c", "primaryTextColor": "#1f2a44", "lineColor": "#5b6b8c", "actorBkg": "#e8f1ff", "actorBorder": "#2f66b3", "signalColor": "#1f2a44", "noteBkgColor": "#fff4e5", "noteBorderColor": "#c77d12"}}}%%
sequenceDiagram
    autonumber
    participant G as git client
    participant S as api / git-ssh pod
    participant H as receive hooks
    participant P as Postgres
    participant O as Object store
    participant Q as corndogs

    G->>S: git push (HTTPS token or SSH key)
    S->>P: load refs, hydrate cache (segments the node lacks)
    S->>S: git receive-pack with the pack in quarantine
    S->>H: ref updates over the hook socket
    H->>P: begin: protections, signatures, CAS on each ref
    H->>O: upload the quarantined pack as a segment
    H->>P: manifest row, push events, pending pull request updates, commit
    H-->>S: accept (or remote: rejection lines)
    S->>S: promote objects and update Git refs
    S->>H: post-receive for successful refs
    H->>P: update snapshots, record events, clear pending updates
    S-->>G: push result
    Note over P,Q: dispatcher reads the outbox
    P->>Q: one keyed task per hook delivery and per mirror object key
```

## Connection sync

```mermaid
flowchart LR
    GH[GitHub] <--> W[Connection workers]
    GL[GitLab] <--> W
    W <--> P[(VcsStar records and Git history)]
    U[Local API and Git changes] --> P
    P --> O[Transactional outbox]
    O --> Q[corndogs tasks]
    Q --> W
```

Each connection stores its provider, host, project, setup options, inbound
and outbound switches, and progress. New connections start with both
directions disabled. Admins can configure branch authority and override
accounts after deployment, then enable each direction. Disabling a
direction retains its accepted copies. The worker checks the current
switches before each item. An item already in progress can finish. Each object has a local record and a mapping at each destination.
The worker compares both sides with their own accepted copies. This permits
a full native record and a remote summary to differ without an echo loop.

Synced records: settings, branches, tags, pull requests, comments,
reviews, statuses, and (GitHub only) issues, issue comments, labels,
assignees, requested reviewers, and draft state. The worker reads labels
and assignees from the request and issue lists that it reads already, so
they cost no extra read calls.

A conflict uses a preferred source or waits for an assigned identity or
team. Only that item stops. The worker applies each native change with its
outbox event in one transaction. It retains original provider responses
and records of deleted items. Permission failures remain visible errors.

The `mirror-worker` role has two types of sync threads in each pod:

- Pass workers (`VCSSTAR__SYNC_PASS_WORKERS`, default 2) read due
  connections from PostgreSQL. A PostgreSQL advisory lock permits one
  connection pass per repository. Even-numbered workers take the oldest
  due connection. Odd-numbered workers take requested connections first.
- Object workers (`VCSSTAR__SYNC_ITEM_WORKERS`, default 2) sync one record
  at a time. They claim the corndogs queues `sync:item` (local changes,
  priority 100) and `sync:webhook` (remote changes, priority 50). A retry
  goes back at priority 10. `0` disables them; passes then do all work.

A local change that an object task can export does not request a pass.
The dispatcher submits one task for each record and each connection, with
a key per outbox event. A change that a connection imported does not go
back to that connection. Other local changes request a pass as before.

An authenticated webhook that names its records is stored, and one
`sync:webhook` task names the stored body. Other webhooks request a pass.
If the submission fails, the receiver requests a pass.

An object task locks its record (a two-key advisory lock) and reads only
that record at the destination. It applies the same decision as a pass.
Before it creates a remote record, it writes a placeholder mapping. If the
answer is lost, the task does not write the record again; the next pass
finds the marker. A task defers to a pass when the record is new at the
remote or the webhook names no single record. It defers to a full pass when
the record belongs to a legacy mirror or has an unclear state. A task for a
record with an open conflict stops and requests no pass; the resolution
requests a full pass. A pass skips a record that a task changed after the
pass started.

Each system records the base SHA of a pull request for itself, and no
provider API can set it. Sync does not compare it. An import keeps the
local base SHA of an open request unless the import also moves its head.
The comparison also ignores white space at the end of a body, white
space around a title, the mirror's attribution on a status description,
and the two names of a deleted fork. At first contact, a side that only
fills empty fields wins. A finished status wins over the pending status
of the same run (the same target URL). A side wins when each field that
the other side changed already has the same value on it. An open
conflict stays open only while the decision is still a conflict. A full
pass reads the remote records of open conflicts, so it can apply a
resolution or close a conflict on a status of an old commit.

Most passes are partial. A partial pass reads all refs and the requests
that changed after the last pass (`pulls_watermark`, with a five-minute
margin). It also reads the statuses of changed tips and open requests, and
the remote records of local changes that are not synced and have no
conflict. It does not decide deletions of records that it did not read.

A full pass reads all requests, reviews, comments, and summaries. On GitHub
it reads the comments of the whole repository in two paged lists. It reads
the statuses of branch tips, open request heads, and revisions with local
statuses that are not synced. It decides only the statuses that it read,
because older statuses do not change. The first pass of a connection (no
replicas) is deep: it also reads the statuses of each revision in the
history of each branch and request. A full pass runs every
`VCSSTAR__SYNC_FULL_INTERVAL_S` (default 6 hours, plus a random 0 to 25 %),
after a policy change, a resolution, or an object task that needs one. An
idle connection gets a pass every `VCSSTAR__SYNC_POLL_INTERVAL_S` (default
120 s). GitHub reads send `If-None-Match`; a `304` answer does not use
the rate limit.

A pass reads requests and statuses on parallel threads. At most
`VCSSTAR__SYNC_HTTP_PER_APP` (default 8) provider calls are in flight for
one GitHub App or other credential on a node, and at most
`VCSSTAR__SYNC_HTTP_TOTAL` (default 16) for all sync on a node. A value
that is too high only reaches the provider rate limits sooner.

Incoming webhooks authenticate and enter corndogs or PostgreSQL before the
HTTP receiver acknowledges them. A failed page cannot appear as a set of
deleted records.

Enabled legacy mirrors become connections after import. The old GitHub
executors no longer process those repositories. Legacy tables remain for
import status and old object IDs. The new policy replaces the old mirror
mode. The generated CSIL operations expose connection setup, policy,
resolution, account links, and stored records to both the UI and CLI.

## When GitHub is down

```mermaid
%%{init: {"theme": "base", "themeVariables": {"fontFamily": "Inter, Helvetica, Arial, sans-serif", "fontSize": "14px", "primaryColor": "#f4f6fb", "primaryBorderColor": "#5b6b8c", "primaryTextColor": "#1f2a44", "lineColor": "#5b6b8c"}}}%%
stateDiagram-v2
    direction LR
    [*] --> Closed
    Closed --> Open: 3 transient failures in a row<br/>(5xx, network, rate limit)
    Open --> HalfOpen: hold ends<br/>(30 s, doubling to 10 min)
    HalfOpen --> Closed: the one probe succeeds<br/>recovered_at set, every repository re-checked
    HalfOpen --> Open: the probe fails<br/>hold doubles
    Closed --> Closed: 4xx answers<br/>GitHub is up, it said no

    note right of Open
        Actions are held, not attempted.
        Parked tasks wait in corndogs.
        Work on vcsstar continues.
    end note
```

Work made on vcsstar during an outage is a bounded set of pending actions,
not a log: a day of pushes to one branch is one action carrying the newest
target. Work made on GitHub during an outage is found by the pull pass when
the lane recovers. Rate limits are respected per token: below a reserve the
token waits for its window, and a `Retry-After` is honoured. GitHub limits
the rate per App installation, so an instance may have several GitHub Apps:
each call goes through the installed App with the most calls left. The
rate state of every token is a Prometheus gauge with the App id as a label.

A commit status from GitHub records the time of its report, the GitHub id,
and the source of the id (`status` or `check_run`). A report that is older
than the applied report is ignored, because GitHub does not deliver
webhooks in order. A report without a time is ordered by the id of the same
source. A check run that is not complete does not replace a completed
report of the same run. A report that changes nothing still moves the
time. A local `Statuses/set` clears the three values.

A new mirror also imports its history: every pull request GitHub has, from
the first one, with its reviews and comments, at GitHub's own numbers and
times. The import keeps its position after each pull request and keeps a
larger rate reserve than live work, so pushes and comments go through while
it runs.

Enabling a repository is durable work too. The request makes the
repository row and puts one import task into corndogs, then answers. A
mirror worker fetches the branches and tags and enables the mirror; a pod
restart only delays the task, and a failed attempt waits and tries again.
"Enable all" queues every repository of the GitHub owner at once. Each
repository has its own cadence for the pull-based passes (15 minutes by
default).

## Access

What a caller can do decides what is shown and what is requested. An
anonymous caller reads public repositories. Organization roles (owner,
admin, member) and repository roles (admin, maintain, write, read) come
back on the records the caller reads (`viewer_role`), and the web UI builds
only the sections that role can use. Instance roles sit above them: an
instance admin manages everything, an instance viewer reads every
repository. Admins set instance roles; a policy from LinkKeys claims is
planned.

Each identity can make one personal organization. Any person who can sign
in can own one, and LinkKeys lets a person from any domain sign in. Thus a
personal organization does not get the trust that an administrator gives to
a shared organization:

- It uses only its own GitHub credentials. It does not use the GitHub Apps
  of the instance, and the receiver drops their webhook deliveries for it.
- A linked GitHub account acts there only when it is the account of the
  owner. The owner selects the remote, so the token of a visitor must not
  go to it.
- A repository connects to a GitHub repository only after the credential
  proves write access. GitHub repository names map to one repository here,
  and a false claim would block or receive the work of another person.
- A credential cannot name an environment variable of the server. A webhook
  endpoint cannot be a queue or a private address.

## Branch authority

Each protected branch has one update authority: this instance or one
configured provider connection. The conflict resolver cannot bypass that
choice. The common ref gate checks authority, account overrides, and
branch policy before the database ref changes. PR merge checks run again
inside the final transaction. A merge made at a connected system can move a
branch with local authority only after the same merge checks pass. The branch
and the pull request then change in one transaction. Git signatures are optional and are not
required by the default protections. See `gitlab.md` for the policy fields.

## Identity

```mermaid
%%{init: {"theme": "base", "themeVariables": {"fontFamily": "Inter, Helvetica, Arial, sans-serif", "fontSize": "14px", "primaryColor": "#f4f6fb", "primaryBorderColor": "#5b6b8c", "primaryTextColor": "#1f2a44", "lineColor": "#5b6b8c", "clusterBkg": "#fafbfe", "clusterBorder": "#c9d2e3"}, "flowchart": {"curve": "basis"}}}%%
flowchart LR
    classDef person fill:#fff4e5,stroke:#c77d12,color:#4a2e00
    classDef pod fill:#e8f1ff,stroke:#2f66b3,color:#0f2a55
    classDef external fill:#f3e8ff,stroke:#7a3fb0,color:#2d1152
    classDef store fill:#eaf7ee,stroke:#2e8b57,color:#0d3b22

    person["Person<br/>user_id@domain"]:::person
    svc["Service account<br/>user_id@svc.instance"]:::person
    lk["LinkKeys home domain<br/>sign-in · signed claims<br/>application keys"]:::external
    api["vcsstar api"]:::pod
    gh["GitHub account<br/>linked through the App<br/>or a personal token"]:::external
    db[("identities · sessions · tokens<br/>github_links · ssh_keys")]:::store

    person -->|"browser or device login"| lk --> api
    person -->|"API token · SSH key<br/>attested by the home domain"| api
    svc -->|"API token only<br/>never signs in"| api
    api --> db
    person -.->|"Connect GitHub"| gh
    gh -.->|"acts as the person on GitHub<br/>GitHub activity attributed back"| api
```

Identity keys use `user_id@domain`. The home domain records consent for each
application. Set the application ID on the LinkKeys account that owns the
RP API key to `vcsstar`. Login, instance keys, and act-as grants use this
ID. A linked GitHub
account makes vcsstar act on GitHub as that person; an unlinked actor's
work goes through one of the instance's GitHub Apps, then the
organization's credential. GitHub accounts without a link appear as shadow identities.

LinkKeys uses post-quantum cryptography from release 0.17.0. The LinkKeys
server proves its domain key on each TCP connection before vcsstar sends a
request. `linkkeys.rpFingerprints` holds the `fp=` values of the domain. The
browser carries the signed request and the sealed token in form posts,
because they are too large for a URL. The login cookie uses
`SameSite=None; Secure`, so browser sign-in needs HTTPS.

Each instance has three ML-DSA-65 application keys for act-as scope sets.
OpenSSH cannot sign with ML-DSA, so an Ed25519 key signs merge commits. An
older instance adds its ML-DSA keys at startup, and then revokes its Ed25519
application keys at the home domain. It keeps those keys for commit
signatures.

`vcsstar keys enroll` makes three ML-DSA-65 application keys and enrolls the
machine at the developer's home domain. It also makes two Ed25519 SSH keys,
one for access and one for commit signatures. An application key vouches for
each SSH key: it signs a statement with the identity, the SSH public key, and
its use. The SSH key signs the same statement, which proves that the
developer has the private key. The server refuses a statement that is older
than ten minutes.

The SSH key is attested until the attestation of its application key ends.
`vcsstar keys renew` renews the attestations and sends new vouchers. Run it
on a timer. SSH keys that are registered without a voucher continue to work,
but their status is "unattested".

Local accounts are created by instance admins. They use salted Argon2id
password hashes and the same session and device-token flow as LinkKeys.
A local account can bind to a verified LinkKeys identity. That operation
preserves its internal identity ID, removes password access, and revokes
old credentials. A database trigger prevents local-login restoration.
Local identity coordinates are not proof of a LinkKeys identity.

VcsStar-to-VcsStar transport remains unimplemented. Its trust contract
must authenticate metadata about objects and events through LinkKeys.
It must not infer identity from Git author fields or require attested Git
commit signatures. GitHub and GitLab use their own provider credentials.

## LinkKeys trust-guard integration

VcsStar stores review head and base SHAs, an optional approval scope, and
review invalidation state. These fields do not complete the Reactorcide
approval integration. That integration remains unimplemented.

The Reactorcide provider adapter must convert an approved VcsStar review
into a coordinator approval. It must verify the reviewer's LinkKeys
identity and resolve membership in the provider-neutral group
`reactorcide_group:linkkeys-trust-maintainers`. The approval must name the
PR, current head SHA, current base SHA, and content scope
`linkkeys-trust-anchors`. A content approval must remain separate from
permission to run CI. A head or base change must invalidate the approval.
Reactorcide must evaluate the trust guard again after approval.

The original request for mandatory attested Git commit signatures was
superseded by the agreed branch authority and metadata trust rules.
Required checks must use configured trusted reporter accounts. Each
protected branch has one update authority. A conflict decision must not
permit an update from another source.

### Next Actions

Agree on the Reactorcide provider and approval contract. Implement the
adapter, group resolution, content approval handling, and evaluation after
approval. Verify that a maintainer's scoped approval reaches the LinkKeys
trust guard with the current head and base SHAs. Verify that stale or
unauthorized approvals are refused before using VcsStar as the job source.
Implement and verify LinkKeys-authenticated metadata before enabling
VcsStar-to-VcsStar exchange.

## Where to read more

| Topic | Where |
| --- | --- |
| Rules every piece follows, local development, roles, configuration | `CLAUDE.md` |
| The contract every client and the CLI are generated from | `csil/vcsstar.csil` |
| Chart and instance overlays | `helm/vcsstar`, `deploy/values-example.yaml` |
| Future thinking on CI scale (bundle-URI, memory cache workers) | `plan/15-future-ci-scale.md` (local plans, not in the repository) |
