//! Curated commands: sugar over the same generated client. Nothing here
//! reaches the server by any other path than `call`.

use std::path::PathBuf;

use anyhow::{anyhow, Context};
use clap::{Arg, ArgAction, ArgMatches, Command};
use serde_json::{json, Value as Json};

use crate::descriptor::Schema;
use crate::keys;
use crate::{call, connect, print_json, profiles, CliError, Conn};

pub fn commands() -> Vec<Command> {
    vec![
        Command::new("keys")
            .about("Developer SSH keys that LinkKeys application keys vouch for (enroll, renew, status, revoke, git-config)")
            .subcommand_required(true)
            .arg_required_else_help(true)
            .subcommand(
                Command::new("enroll")
                    .about("Enroll this machine at your home domain, make auth and signing SSH keys, and register them with vcsstar. Run it again to finish an enrollment or replace a revoked SSH key")
                    .arg(Arg::new("api-key-file").long("api-key-file").help("File with a LinkKeys account API key for your home domain (used once, never stored). Necessary for the first enrollment"))
                    .arg(Arg::new("instance-id").long("instance-id").help("Application instance id (default: <hostname>-<random>)"))
                    .arg(Arg::new("key-dir").long("key-dir").help("Directory for the key files (default: ~/.ssh)")),
            )
            .subcommand(
                Command::new("renew")
                    .about("Renew application key attestations below half-life and refresh the SSH keys at vcsstar")
                    .arg(Arg::new("force").long("force").action(ArgAction::SetTrue).help("Renew every key now")),
            )
            .subcommand(Command::new("status").about("Show local keys, attestation windows, and vcsstar-side status"))
            .subcommand(
                Command::new("revoke")
                    .about("Revoke an SSH key at vcsstar, or an application key at the home domain (two sibling signatures)")
                    .arg(Arg::new("key").required(true).help("auth | signing, or an application key id"))
                    .arg(Arg::new("yes").long("yes").action(ArgAction::SetTrue).help("Do not ask")),
            )
            .subcommand(
                Command::new("git-config")
                    .about("Write gpg.format=ssh, user.signingkey, commit.gpgsign, tag.gpgsign")
                    .arg(Arg::new("global").long("global").action(ArgAction::SetTrue).help("Write to the global git config"))
                    .arg(Arg::new("allowed-signers").long("allowed-signers").help("Also set gpg.ssh.allowedSignersFile to this path")),
            ),
        Command::new("git-credential")
            .about("git credential helper: `git config credential.helper 'vcsstar git-credential'`")
            .arg(Arg::new("op").required(true).help("get | store | erase")),
        discussions("pr", "Pull request shortcuts"),
        discussions("issue", "Issue shortcuts"),
        Command::new("repo")
            .about("Repository shortcuts")
            .subcommand_required(true)
            .arg_required_else_help(true)
            .subcommand(
                Command::new("clone")
                    .about("Clone <org>/<name> with the profile's credentials")
                    .arg(Arg::new("repo").required(true).help("org/name"))
                    .arg(Arg::new("dir").help("Target directory"))
                    .arg(Arg::new("ssh").long("ssh").action(ArgAction::SetTrue).help("Clone over SSH instead of HTTPS")),
            )
            .subcommand(
                Command::new("create")
                    .about("Create an empty repository in an organization")
                    .arg(Arg::new("sync-to-github").long("sync-to-github").action(ArgAction::SetTrue).help("Create an empty repository under the linked GitHub owner and sync both ways"))
                    .arg(Arg::new("repo").required(true))
                    .arg(Arg::new("visibility").long("visibility").default_value("org"))
                    .arg(Arg::new("description").long("description")),
            ),
    ]
}

pub fn run(schema: &Schema, m: &ArgMatches, name: &str, sm: &ArgMatches) -> Result<(), CliError> {
    match name {
        "keys" => run_keys(schema, m, sm),
        "git-credential" => git_credential(m, sm),
        "repo" => run_repo(schema, m, sm),
        "pr" => run_discussion(schema, m, sm, "PullRequests"),
        "issue" => run_discussion(schema, m, sm, "Issues"),
        _ => Err(CliError::Usage(format!("unknown command {name}"))),
    }
}

fn profile_name(m: &ArgMatches) -> Result<String, CliError> {
    let store = profiles::load()?;
    Ok(store
        .select(m.get_one::<String>("profile").map(String::as_str))
        .map(|(n, _)| n)
        .unwrap_or_else(|_| "default".into()))
}

fn whoami(schema: &Schema, conn: &Conn) -> Result<(String, String), CliError> {
    let who = call(
        schema,
        conn,
        "Auth",
        "whoami",
        Json::Object(Default::default()),
    )?;
    let i = who
        .get("identity")
        .ok_or_else(|| CliError::Transport("whoami returned no identity".into()))?;
    let user_id = i
        .get("user_id")
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_string();
    let domain = i
        .get("domain")
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_string();
    Ok((user_id, domain))
}

/// Send vcsstar a voucher for each SSH key that needs one. Each result is
/// saved, so a failed run can be repeated.
fn register_ssh_keys(
    schema: &Schema,
    conn: &Conn,
    store: &mut keys::KeyStore,
    profile: &str,
) -> Result<(), CliError> {
    for i in 0..store.enrollments[profile].ssh_keys.len() {
        let e = store.enrollments.get_mut(profile).unwrap();
        if !e.needs_registration(&e.ssh_keys[i]) {
            continue;
        }
        let (vouched_by, request) = e.registration(&e.ssh_keys[i])?;
        let resp = call(schema, conn, "Auth", "register-key", request)?;
        let k = &mut e.ssh_keys[i];
        k.vouched_by = Some(vouched_by);
        k.vcsstar_key_id = resp
            .get("key_id")
            .and_then(Json::as_str)
            .map(str::to_string);
        k.attested_until_ms = resp.get("attested_until").and_then(Json::as_i64);
        keys::save(store)?;
    }
    Ok(())
}

fn run_keys(schema: &Schema, m: &ArgMatches, km: &ArgMatches) -> Result<(), CliError> {
    let profile = profile_name(m)?;
    match km.subcommand() {
        Some(("enroll", em)) => {
            let conn = connect(m, true)?;
            let (user_id, domain) = whoami(schema, &conn)?;
            let identity = format!("{user_id}@{domain}");
            let mut store = keys::load()?;
            match store.enrollments.get(&profile) {
                Some(e) if e.identity != identity => {
                    return Err(CliError::Usage(format!(
                        "profile {profile} has an enrollment of {}, not of {identity}; use another profile",
                        e.identity
                    )));
                }
                Some(_) => {}
                None => {
                    let file = em.get_one::<String>("api-key-file").ok_or_else(|| {
                        CliError::Usage("the first enrollment needs --api-key-file".into())
                    })?;
                    let api_key = std::fs::read_to_string(file).context("read api key file")?;
                    eprintln!(
                        "enrolling {identity} at its home domain as application {}...",
                        keys::APPLICATION_ID
                    );
                    let e = keys::enroll(
                        &identity,
                        api_key.trim(),
                        em.get_one::<String>("instance-id").map(String::as_str),
                    )?;
                    store.enrollments.insert(profile.clone(), e);
                    keys::save(&store)?;
                }
            }
            let key_dir = em
                .get_one::<String>("key-dir")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    std::env::var_os("HOME")
                        .map(PathBuf::from)
                        .or_else(std::env::home_dir)
                        .unwrap_or_else(|| PathBuf::from("."))
                        .join(".ssh")
                });
            for role in keys::SSH_ROLES {
                let e = store.enrollments.get_mut(&profile).unwrap();
                if !e.ssh_keys.iter().any(|k| k.role == role) {
                    let key = keys::new_ssh_key(&profile, &identity, role, &key_dir)?;
                    e.ssh_keys.push(key);
                    keys::save(&store)?;
                }
            }
            register_ssh_keys(schema, &conn, &mut store, &profile)?;
            let e = &store.enrollments[&profile];
            print_json(m, &keys::status_json(e))?;
            eprintln!(
                "next: `vcsstar keys git-config --global` to sign commits with the signing key;"
            );
            if let Some(k) = e.ssh_keys.iter().find(|k| k.role == "auth") {
                eprintln!(
                    "      add the auth key to your ssh config or agent: {}",
                    k.path.display()
                );
            }
            eprintln!("      run `vcsstar keys renew` on a timer: attestations are short");
            Ok(())
        }
        Some(("renew", rm)) => {
            let mut store = keys::load()?;
            let e = store.enrollments.get_mut(&profile).ok_or_else(|| {
                CliError::Usage(format!(
                    "no enrollment for profile {profile}; run `vcsstar keys enroll`"
                ))
            })?;
            let renewed = keys::renew(e, rm.get_flag("force"))?;
            let stale = e.ssh_keys.iter().any(|k| e.needs_registration(k));
            keys::save(&store)?;
            if stale {
                register_ssh_keys(schema, &connect(m, true)?, &mut store, &profile)?;
            }
            eprintln!("renewed {renewed} application key(s)");
            print_json(m, &keys::status_json(&store.enrollments[&profile]))?;
            Ok(())
        }
        Some(("status", _)) => {
            let store = keys::load()?;
            let local = store.enrollments.get(&profile).map(keys::status_json);
            let remote = connect(m, true)
                .and_then(|conn| {
                    call(
                        schema,
                        &conn,
                        "Auth",
                        "list-keys",
                        Json::Object(Default::default()),
                    )
                })
                .ok();
            print_json(m, &json!({"local": local, "vcsstar": remote}))?;
            Ok(())
        }
        Some(("revoke", rm)) => {
            let mut store = keys::load()?;
            let e = store
                .enrollments
                .get_mut(&profile)
                .ok_or_else(|| CliError::Usage(format!("no enrollment for profile {profile}")))?;
            let sel = rm.get_one::<String>("key").unwrap();
            let ssh = e.ssh_keys.iter().position(|k| &k.role == sel);
            let application = e.application_keys.iter().position(|k| &k.key_id == sel);
            if ssh.is_none() && application.is_none() {
                return Err(CliError::Usage(format!("no key {sel} in this enrollment")));
            }
            if !rm.get_flag("yes") {
                if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
                    return Err(CliError::Usage(
                        "pass --yes to revoke without a prompt".into(),
                    ));
                }
                eprint!("revoke key {sel}? [y/N] ");
                let mut line = String::new();
                std::io::stdin().read_line(&mut line).ok();
                if !line.trim().eq_ignore_ascii_case("y") {
                    return Err(CliError::Usage("cancelled".into()));
                }
            }
            let path = if let Some(i) = ssh {
                if let Some(id) = &e.ssh_keys[i].vcsstar_key_id {
                    let conn = connect(m, true)?;
                    call(schema, &conn, "Auth", "revoke-key", json!({"key_id": id}))?;
                }
                e.ssh_keys.remove(i).path
            } else {
                let i = application.unwrap();
                keys::revoke(e, &e.application_keys[i])?;
                e.application_keys.remove(i).path
            };
            // An SSH key that lost its application key needs another voucher.
            let stale = e.ssh_keys.iter().any(|k| e.needs_registration(k));
            keys::save(&store)?;
            eprintln!("revoked {sel}; delete the key file {}", path.display());
            if stale {
                register_ssh_keys(schema, &connect(m, true)?, &mut store, &profile)?;
            }
            Ok(())
        }
        Some(("git-config", gm)) => {
            let store = keys::load()?;
            let e = store
                .enrollments
                .get(&profile)
                .ok_or_else(|| CliError::Usage(format!("no enrollment for profile {profile}")))?;
            let applied = keys::git_config(
                e,
                gm.get_flag("global"),
                gm.get_one::<String>("allowed-signers")
                    .map(std::path::Path::new),
            )?;
            for a in applied {
                eprintln!("set {a}");
            }
            Ok(())
        }
        _ => Err(CliError::Usage("keys subcommand required".into())),
    }
}

/// git credential protocol: key=value lines on stdin, answer on stdout.
fn git_credential(m: &ArgMatches, gm: &ArgMatches) -> Result<(), CliError> {
    let op = gm.get_one::<String>("op").unwrap();
    if op != "get" {
        // store/erase: the profile store owns the token; nothing to do.
        return Ok(());
    }
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).context("read stdin")?;
    let mut protocol = None;
    let mut host = None;
    for line in input.lines() {
        if let Some((k, v)) = line.split_once('=') {
            match k {
                "protocol" => protocol = Some(v.to_string()),
                "host" => host = Some(v.to_string()),
                _ => {}
            }
        }
    }
    let (Some(protocol), Some(host)) = (protocol, host) else {
        return Ok(());
    };
    let store = profiles::load()?;
    let wanted = format!("{protocol}://{host}");
    let selected = m.get_one::<String>("profile").map(String::as_str);
    let profile = store
        .profiles
        .iter()
        .filter(|(n, _)| selected.is_none_or(|s| s == n.as_str()))
        .find(|(_, p)| p.url.trim_end_matches('/').eq_ignore_ascii_case(&wanted))
        .map(|(_, p)| p);
    if let Some(p) = profile {
        if let Some(token) = &p.token {
            println!("username=vcsstar");
            println!("password={token}");
        }
    }
    Ok(())
}

fn run_repo(schema: &Schema, m: &ArgMatches, rm: &ArgMatches) -> Result<(), CliError> {
    match rm.subcommand() {
        Some(("clone", cm)) => {
            let spec = cm.get_one::<String>("repo").unwrap();
            let (org, name) = spec
                .split_once('/')
                .ok_or_else(|| CliError::Usage("repo must be org/name".into()))?;
            let conn = connect(m, false)?;
            let repo = call(
                schema,
                &conn,
                "Repos",
                "get",
                json!({"repo": {"org": org, "name": name}}),
            )?;
            let url = if cm.get_flag("ssh") {
                repo.get("ssh_url")
                    .and_then(Json::as_str)
                    .ok_or_else(|| CliError::Usage("the instance advertises no SSH URL".into()))?
                    .to_string()
            } else {
                repo.get("https_url")
                    .and_then(Json::as_str)
                    .ok_or_else(|| CliError::Transport("no https_url in the response".into()))?
                    .to_string()
            };
            let mut c = std::process::Command::new("git");
            c.arg("clone");
            if !cm.get_flag("ssh") {
                // The credential helper reads the profile token; no token in argv.
                let exe = std::env::current_exe()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|_| "vcsstar".into());
                c.arg("-c")
                    .arg(format!("credential.helper={exe} git-credential"));
            }
            c.arg(&url);
            if let Some(d) = cm.get_one::<String>("dir") {
                c.arg(d);
            }
            let st = c.status().context("run git clone")?;
            if !st.success() {
                return Err(CliError::Other(anyhow!("git clone failed")));
            }
            Ok(())
        }
        Some(("create", cm)) => {
            let spec = cm.get_one::<String>("repo").unwrap();
            let (org, name) = spec
                .split_once('/')
                .ok_or_else(|| CliError::Usage("repo must be org/name".into()))?;
            let conn = connect(m, true)?;
            let mut req = json!({"org": org, "name": name, "visibility": cm.get_one::<String>("visibility").unwrap()});
            if let Some(d) = cm.get_one::<String>("description") {
                req["description"] = json!(d);
            }
            if cm.get_flag("sync-to-github") {
                req["sync_to_github"] = json!(true);
            }
            let repo = call(schema, &conn, "Repos", "create", req)?;
            print_json(m, &repo)?;
            Ok(())
        }
        _ => Err(CliError::Usage("repo subcommand required".into())),
    }
}

fn split_repo(spec: &str) -> Result<(String, String), CliError> {
    spec.split_once('/')
        .map(|(o, n)| (o.to_string(), n.to_string()))
        .ok_or_else(|| CliError::Usage("repo must be org/name".into()))
}

fn number_arg(m: &ArgMatches) -> Result<u64, CliError> {
    m.get_one::<String>("number")
        .unwrap()
        .trim_start_matches('#')
        .parse()
        .map_err(|_| CliError::Usage("number must be an integer".into()))
}

fn discussions(name: &'static str, about: &'static str) -> Command {
    let repo = || Arg::new("repo").required(true).help("org/name");
    let item = |cmd: &'static str, help: &'static str| {
        Command::new(cmd)
            .about(help)
            .arg(repo())
            .arg(Arg::new("number").required(true))
    };
    let body = || Arg::new("body").long("body");
    let title = || Arg::new("title").long("title");
    let comment_id = || {
        Arg::new("comment-id")
            .required(true)
            .help("ID from the comments command")
    };
    let is_pr = name == "pr";
    let mut open = Command::new("open")
        .about(if is_pr {
            "Open a pull request"
        } else {
            "Open an issue"
        })
        .arg(repo())
        .arg(title().required(true))
        .arg(body());
    let mut list = Command::new("list")
        .about(if is_pr {
            "List pull requests"
        } else {
            "List issues"
        })
        .arg(repo())
        .arg(
            Arg::new("state")
                .long("state")
                .default_value("open")
                .help(if is_pr {
                    "open | closed | merged | all"
                } else {
                    "open | closed | all"
                }),
        );
    let mut comment = item("comment", "Add a comment").arg(body().required(true));
    let mut cmd = Command::new(name)
        .about(about)
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(item("get", "Show one item"))
        .subcommand(
            item("edit", "Change the title or description")
                .arg(title())
                .arg(body().help("Use an empty string to clear the description"))
                .group(
                    clap::ArgGroup::new("changes")
                        .args(["title", "body"])
                        .required(true)
                        .multiple(true),
                ),
        )
        .subcommand(item("comments", "List comments and their IDs").visible_alias("list-comments"))
        .subcommand(
            item("edit-comment", "Change a comment")
                .arg(comment_id())
                .arg(body().required(true)),
        )
        .subcommand(item("delete-comment", "Delete a comment").arg(comment_id()))
        .subcommand(item("close", "Close an open item"))
        .subcommand(item("reopen", "Open a closed item again"));
    if is_pr {
        open = open
            .arg(
                Arg::new("head")
                    .long("head")
                    .required(true)
                    .help("Head branch or org/name:branch for a fork"),
            )
            .arg(Arg::new("base").long("base").default_value("main"))
            .arg(Arg::new("draft").long("draft").action(ArgAction::SetTrue));
        comment = comment
            .arg(Arg::new("path").long("path"))
            .arg(
                Arg::new("line")
                    .long("line")
                    .requires("path")
                    .value_parser(clap::value_parser!(u64).range(1..)),
            )
            .arg(Arg::new("commit-sha").long("commit-sha"));
        cmd = cmd
            .subcommand(
                item("retarget", "Change the base branch")
                    .arg(Arg::new("base").long("base").required(true)),
            )
            .subcommand(item("draft", "Convert to a draft"))
            .subcommand(item("ready", "Mark as ready for review"))
            .subcommand(
                item("request-reviewers", "Replace all requested reviewers")
                    .arg(
                        Arg::new("reviewers")
                            .num_args(1..)
                            .help("Identity keys (user_id@domain)")
                            .required_unless_present("clear"),
                    )
                    .arg(
                        Arg::new("clear")
                            .long("clear")
                            .action(ArgAction::SetTrue)
                            .conflicts_with("reviewers"),
                    ),
            )
            .subcommand(item("reviews", "List reviews").visible_alias("list-reviews"))
            .subcommand(
                item("review", "Review the current head")
                    .arg(
                        Arg::new("approve")
                            .long("approve")
                            .action(ArgAction::SetTrue),
                    )
                    .arg(
                        Arg::new("request-changes")
                            .long("request-changes")
                            .action(ArgAction::SetTrue),
                    )
                    .arg(
                        Arg::new("comment")
                            .long("comment")
                            .action(ArgAction::SetTrue),
                    )
                    .group(clap::ArgGroup::new("decision").args([
                        "approve",
                        "request-changes",
                        "comment",
                    ]))
                    .arg(body()),
            )
            .subcommand(
                item("merge", "Merge with a stale-view guard on the head you saw")
                    .arg(
                        Arg::new("kind")
                            .long("kind")
                            .default_value("merge")
                            .help("merge | squash | rebase"),
                    )
                    .arg(
                        Arg::new("expect-head")
                            .long("expect-head")
                            .help("Head SHA you reviewed (default is the current head)"),
                    )
                    .arg(Arg::new("message").long("message")),
            );
    } else {
        list = list.arg(Arg::new("label").long("label"));
    }
    cmd.subcommand(open).subcommand(list).subcommand(comment)
}

fn run_discussion(
    schema: &Schema,
    m: &ArgMatches,
    pm: &ArgMatches,
    service: &str,
) -> Result<(), CliError> {
    let (cmd, args) = pm.subcommand().expect("required subcommand");
    let conn = connect(m, true)?;
    let (op, req) = discussion_request(service, cmd, args, |reference| {
        let pr = call(schema, &conn, service, "get", reference)?;
        Ok(pr["head_sha"]
            .as_str()
            .context("missing head SHA")?
            .to_owned())
    })?;
    let result = call(schema, &conn, service, op, req)?;
    let field = match op {
        "list" if service == "Issues" => "issues",
        "list" => "pull_requests",
        "list-comments" => "comments",
        "list-reviews" => "reviews",
        _ => return Ok(print_json(m, &result)?),
    };
    Ok(print_json(m, &result[field])?)
}

fn discussion_request<'a>(
    service: &str,
    cmd: &'a str,
    args: &ArgMatches,
    current_head: impl FnOnce(Json) -> Result<String, CliError>,
) -> Result<(&'a str, Json), CliError> {
    let value = |key: &str| args.get_one::<String>(key).unwrap();
    let (org, name) = split_repo(value("repo"))?;
    let mut req = json!({"repo": {"org": org, "name": name}});
    if !matches!(cmd, "open" | "list") {
        req["number"] = json!(number_arg(args)?);
    }
    let op = match cmd {
        "open" if service == "PullRequests" => {
            let head = value("head");
            let (repo, branch) = match head.split_once(':') {
                Some((r, b)) => {
                    let (org, name) = split_repo(r)?;
                    (json!({"org": org, "name": name}), b)
                }
                None => (req["repo"].clone(), head.as_str()),
            };
            req["head"] = json!({"repo": repo, "ref": branch});
            req["base_ref"] = json!(value("base"));
            if args.get_flag("draft") {
                req["draft"] = json!(true);
            }
            cmd
        }
        "edit" => "update",
        "comments" => "list-comments",
        "reviews" => "list-reviews",
        "comment" if service == "PullRequests" => {
            if let Some(line) = args.get_one::<u64>("line") {
                req["line"] = json!(line);
            }
            cmd
        }
        "draft" | "ready" => {
            req["draft"] = json!(cmd == "draft");
            "set-draft"
        }
        "retarget" => {
            req["base_ref"] = json!(value("base"));
            cmd
        }
        "request-reviewers" => {
            req["reviewers"] = json!(args
                .get_many::<String>("reviewers")
                .into_iter()
                .flatten()
                .collect::<Vec<_>>());
            cmd
        }
        "review" => {
            req["head_sha"] = json!(current_head(req.clone())?);
            req["state"] = json!(if args.get_flag("approve") {
                "approved"
            } else if args.get_flag("request-changes") {
                "changes_requested"
            } else {
                "comment"
            });
            cmd
        }
        "merge" => {
            req["expected_head_sha"] = match args.get_one::<String>("expect-head") {
                Some(sha) => json!(sha),
                None => json!(current_head(req.clone())?),
            };
            req["merge_kind"] = json!(value("kind"));
            cmd
        }
        _ => cmd,
    };
    // Copy only supplied fields. An empty description clears the old value.
    for key in [
        "title",
        "body",
        "comment-id",
        "path",
        "commit-sha",
        "state",
        "label",
        "message",
    ] {
        if let Ok(Some(text)) = args.try_get_one::<String>(key) {
            req[key.replace('-', "_")] = json!(text);
        }
    }
    Ok((op, req))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(line: &str) -> Json {
        let schema = crate::descriptor::load().unwrap();
        let (name, service) = if line.starts_with("pr ") {
            ("pr", "PullRequests")
        } else {
            ("issue", "Issues")
        };
        let matches = discussions(name, "")
            .try_get_matches_from(line.split(' '))
            .unwrap();
        let (cmd, args) = matches.subcommand().unwrap();
        let (op, req) = discussion_request(service, cmd, args, |reference| {
            assert_eq!(reference, json!({"repo":{"org":"o","name":"r"},"number":7}));
            Ok("current".into())
        })
        .unwrap();
        let input = &schema.operation(service, op).unwrap().input;
        let mut wire = req.clone();
        crate::inject_ctx(&schema, input, &mut wire);
        crate::convert::json_to_cbor(&schema, input, &wire, "$").unwrap();
        req
    }

    #[test]
    fn edits_preserve_omitted_fields_and_allow_empty_descriptions() {
        for name in ["pr", "issue"] {
            let title = request(&format!("{name} edit o/r #7 --title new"));
            assert_eq!(
                title,
                json!({"repo":{"org":"o","name":"r"},"number":7,"title":"new"})
            );
            let body = request(&format!("{name} edit o/r 7 --body "));
            assert_eq!(body["body"], "");
            assert!(body.get("title").is_none());
            let both = request(&format!("{name} edit o/r 7 --title new --body text"));
            assert_eq!(both["body"], "text");
            assert_eq!(both["title"], "new");
            let comment = request(&format!("{name} edit-comment o/r 7 abc --body revised"));
            assert_eq!(
                comment,
                json!({"repo":{"org":"o","name":"r"},"number":7,"comment_id":"abc","body":"revised"})
            );
            for cmd in ["get", "close", "reopen", "list-comments"] {
                request(&format!("{name} {cmd} o/r 7"));
            }
            request(&format!("{name} comment o/r 7 --body text"));
            request(&format!("{name} delete-comment o/r 7 abc"));
        }
    }

    #[test]
    fn reject_incomplete_edits_and_ambiguous_reviewer_requests() {
        for line in [
            "edit o/r 7",
            "edit-comment o/r 7 abc",
            "edit-comment o/r 7 --body text",
            "request-reviewers o/r 7",
            "request-reviewers o/r 7 a@example.org --clear",
        ] {
            assert!(discussions("pr", "")
                .no_binary_name(true)
                .try_get_matches_from(line.split_whitespace())
                .is_err());
        }
    }

    #[test]
    fn shortcuts_match_the_contract() {
        let open = request("pr open o/r --head a/b:topic --draft --title new");
        assert_eq!(
            open["head"],
            json!({"repo":{"org":"a","name":"b"},"ref":"topic"})
        );
        assert_eq!(open["draft"], true);
        request("issue open o/r --title new");
        request("issue list o/r --label bug");
        request("pr list o/r");
        request("pr reviews o/r 7");
        assert_eq!(
            request("pr comment o/r 7 --body text --path file --line 2 --commit-sha abc")["line"],
            2
        );
        assert_eq!(request("pr retarget o/r 7 --base next")["base_ref"], "next");
        assert_eq!(request("pr draft o/r 7")["draft"], true);
        assert_eq!(request("pr ready o/r 7")["draft"], false);
        assert_eq!(
            request("pr request-reviewers o/r 7 --clear")["reviewers"],
            json!([])
        );
        assert_eq!(
            request("pr request-reviewers o/r 7 a@b c@d")["reviewers"],
            json!(["a@b", "c@d"])
        );
        assert_eq!(request("pr review o/r 7 --comment")["head_sha"], "current");
        assert_eq!(request("pr merge o/r 7")["expected_head_sha"], "current");
        assert_eq!(
            request("pr merge o/r 7 --expect-head seen")["expected_head_sha"],
            "seen"
        );
    }
}
