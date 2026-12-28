// An organization: its repositories, the GitHub repositories it can enable,
// members, teams, mirror credentials, service accounts, and webhooks.
import { api, ctx, when, who } from "../api";
import { button, comboBox, fill, form, h, link, external, show, spinBox, textArea, textButton, textField, clear } from "../dom";
import { Page } from "../page";
import { act, badge, confirmDanger, csv, empty, Feedback, loading, mergeKindBoxes, meta, mono, pageHead, panel, section, showSecretOnce, sortKey, table, td, timeCell, tr } from "../ui";
import { createRepoPanel } from "./create-repo";
import { hooksSection } from "./hooks";
import type { GithubRepoInfo, GithubRepoPage, Org } from "../generated/types.gen.ts";

export class OrgPage extends Page {
  private org = "";
  private info?: Org;
  private readonly feedback = new Feedback();
  private readonly titleText = document.createTextNode("");
  private readonly facts = h("div", { class: "meta" });
  private readonly repoList = table(["Repository", "Visibility", "Mirror", "Default branch", "Last push"]);
  private readonly repoForm = h("div");
  private readonly repoStatus = h("div");
  private readonly githubSection = h("div");
  private readonly gitlabSection = h("div");
  private readonly webhookBox = h("div");
  private readonly members = table(["Person", "Role", ""]);
  private readonly membersBox = h("div");
  private readonly teamsBox = h("div");
  private readonly credsBox = h("div");
  private readonly accountsBox = h("div");
  private readonly hooksBox = h("div");
  private readonly defaultsBox = h("div");
  private ghLoad = 0;

  protected build() {
    this.org = this.context.path.split("/").filter(Boolean).map(decodeURIComponent)[0] ?? "";
    this.title = this.org;
    const signedIn = Boolean(this.context.session);
    return [
      pageHead([["Repositories", "/"]], this.titleText, this.facts),
      this.feedback.element,
      section("Repositories", null, this.repoList.wrap, this.repoStatus, this.repoForm),
      // Everything below needs a signed-in member; it is not built, and not
      // requested, for an anonymous viewer.
      ...(signedIn ? this.memberSections() : []),
    ];
  }

  private memberSections() {
    return [
      this.defaultsBox,
      this.webhookBox,
      this.githubSection,
      this.gitlabSection,
      this.membersBox,
      this.teamsBox,
      this.credsBox,
      this.accountsBox,
      this.hooksBox,
    ];
  }

  protected async start() {
    this.titleText.data = this.org;
    fill(this.repoStatus, loading());
    await this.loadInfo();
    // What the caller's role allows decides what is requested and shown:
    // members see the members and teams; admins also manage GitHub,
    // credentials, service accounts, and webhooks.
    const role = this.info?.viewerRole;
    const member = role === "member" || this.isAdmin();
    if (member && this.info) fill(this.repoForm, createRepoPanel([this.info], (path) => this.context.navigate(path)));
    const admin = this.isAdmin();
    const loads: Promise<void>[] = [this.loadRepos()];
    // A personal organization has one owner: no members and no teams.
    if (member && !this.info?.personal) loads.push(this.loadMembers(), this.loadTeams());
    if (admin) loads.push(this.loadGithub(), this.loadCreds(), this.loadAccounts(), this.loadWebhookSecret());
    await Promise.all(loads);
    if (admin && this.isActive()) {
      this.showDefaults();
      fill(this.hooksBox, hooksSection(this.org, undefined, !this.info?.personal));
      if (this.info?.personal) this.showPersonalGithub();
      else this.showGitlabImport();
    }
  }

  /** Owner or admin of this organization (an instance admin is owner). */
  private isAdmin() {
    const role = this.info?.viewerRole;
    return role === "admin" || role === "owner";
  }

  private async loadInfo() {
    try {
      this.info = await api.orgs.get({ ctx: ctx(), org: this.org });
      if (!this.isActive()) return;
      this.titleText.data = this.info.displayName ?? this.org;
      fill(this.facts, this.info.personal && badge("personal"), this.info.displayName && h("span", null, mono(this.org)), this.info.githubOwner && h("span", null, "GitHub owner ", external(`https://github.com/${this.info.githubOwner}`, this.info.githubOwner)), h("span", { class: "muted" }, `created ${when(this.info.createdAt)}`));
    } catch (error) {
      if (this.isActive()) this.feedback.error(error);
    }
  }

  private async loadRepos() {
    try {
      const page = await api.repos.list({ ctx: ctx(), org: this.org, page: { limit: 200 } });
      if (!this.isActive()) return;
      fill(this.repoList.body, ...page.repos.map((r) => tr(
        sortKey(td("", link(`/${r.org}/${r.name}`, h("strong", null, r.name)), r.forkOf && h("div", { class: "hint" }, "fork of ", `${r.forkOf.org}/${r.forkOf.name}`), r.description && h("div", { class: "hint" }, r.description)), r.name),
        td("", badge(r.visibility), r.archived && badge("archived", "warn")),
        td("", r.mirrorEnabled ? badge("mirrored", "info") : badge("local")),
        td("", mono(r.defaultBranch)),
        timeCell(r.pushedAt, "never"),
      )));
      fill(this.repoStatus, page.repos.length === 0 && empty("No repositories in this organization yet."));
    } catch (error) {
      if (this.isActive()) { fill(this.repoStatus); this.feedback.error(error); }
    }
  }

  /** Settings that a new repository copies. Existing ones keep theirs. */
  private showDefaults() {
    const info = this.info;
    if (!info) return;
    const methods = mergeKindBoxes(info.defaultMergeKinds);
    const approvals = spinBox("Required approvals", { value: info.defaultRequiredApprovals ?? (info.personal ? 0 : 1), min: 0, max: 100 });
    const feedback = new Feedback();
    fill(this.defaultsBox, section("Defaults for new repositories",
      "A new repository copies these merge methods, and its default branch rules require this number of approvals. In a personal organization, 0 also permits direct pushes. Existing repositories do not change: set them on each repository's Settings tab.",
      feedback.element,
      form({ class: "form-row", onSubmit: () => void act(async () => {
        this.info = await api.orgs.update({ ctx: ctx(), org: this.org, defaultMergeKinds: methods.value(), defaultRequiredApprovals: approvals.value ?? 1 });
      }, { feedback, done: "Defaults saved." }) },
      ...methods.boxes, approvals, button("Save", { type: "submit", variant: "default" })),
    ));
  }

  /** GitHub sync of a personal organization: the owner's own credential. */
  private showPersonalGithub() {
    const owner = textField("GitHub owner", { value: this.info?.githubOwner ?? "", required: true, class: "w-md", autocapitalize: "none", spellcheck: false, helper: "Your GitHub user name, or a GitHub organization where your App is installed." });
    const feedback = new Feedback();
    fill(this.gitlabSection, section("Sync with GitHub",
      "Your repositories sync in both directions with your own GitHub App or token. This instance's GitHub App is not used here.",
      feedback.element,
      h("ol", { class: "hint" },
        h("li", null, "On GitHub, make a GitHub App with write access to contents, pull requests, issues, and commit statuses, and read access to metadata. Install it on your repositories. A personal access token also works."),
        h("li", null, "Add it under Mirror credentials below, with the purpose ", mono("mirror_api"), "."),
        h("li", null, "Set the GitHub owner here. Your GitHub repositories then show on this page: select Enable to sync one."),
        h("li", null, "For fast updates, set the App webhook to ", mono(`${location.origin}/hooks/github`), " and add its secret on this page. Without it, changes on GitHub arrive in some minutes."),
      ),
      form({ class: "form-row", onSubmit: () => void act(async () => {
        this.info = await api.orgs.update({ ctx: ctx(), org: this.org, githubOwner: owner.value });
      }, { feedback, done: "GitHub owner saved.", after: () => { void this.loadGithub(); void this.loadWebhookSecret(); } }) },
      owner, button("Save", { type: "submit", variant: "default" })),
    ));
  }

  private showGitlabImport() {
    const host = textField("GitLab host", { value: "gitlab.com", required: true, class: "w-md", helper: "Hostname and optional port, without https://" });
    const project = textField("Project path", { placeholder: "group/subgroup/project", required: true, class: "w-lg" });
    const name = textField("Local repository name", { required: true, class: "w-md" });
    const visibility = comboBox("Local visibility", ["private", "public"], { value: "private" });
    const feedback = new Feedback();
    fill(this.gitlabSection, section("Import from GitLab",
      "Imports branches, tags, and collaboration history. Changes from each connected repository can sync to the other destinations. Set a GitLab token under Mirror credentials first for a private project.",
      feedback.element,
      form({ class: "form-stack", onSubmit: () => void act(() => api.mirror.importRepo({
        ctx: ctx(), org: this.org, name: name.value, provider: "gitlab", host: host.value,
        githubRepo: project.value, mode: "import_drift", visibility: visibility.value,
      }), { feedback, done: "GitLab import queued. Open the repository Sync tab for progress.", after: () => void this.loadRepos() }) },
      h("div", { class: "form-row" }, host, project, name, visibility),
      button("Import project", { type: "submit", variant: "default" })),
    ));
  }

  // --- GitHub repositories -------------------------------------------------

  private async loadGithub() {
    const owner = this.info?.githubOwner;
    if (!owner) { fill(this.githubSection); return; }
    const feedback = new Feedback();
    const t = table(["Repository", "Visibility", "Default branch", "Last push", "Here"]);
    const status = h("div", null, loading());
    const paging = h("div", { class: "row" });
    const lead = h("p", { class: "lead" }, "Repositories under ", mono(owner), " on GitHub. Enable one to import it and keep both sides in step.");
    fill(this.githubSection, h("section", { class: "section" }, h("div", { class: "section-head" }, h("h2", null, "GitHub repositories"), lead), feedback.element, t.wrap, status, paging));
    const load = ++this.ghLoad;
    // Every page, so a sort by a column covers the whole owner.
    const fetchAll = async (): Promise<GithubRepoPage> => {
      const first = await api.mirror.listGithubRepos({ ctx: ctx(), org: this.org, page: { limit: 100 } });
      const repos = [...first.repos];
      let next = first.nextCursor;
      for (let n = 1; next && n < 50; n++) {
        const more = await api.mirror.listGithubRepos({ ctx: ctx(), org: this.org, page: { cursor: next, limit: 100 } });
        repos.push(...more.repos);
        next = more.nextCursor;
      }
      return { ...first, repos, nextCursor: undefined };
    };
    let page: GithubRepoPage;
    try {
      page = await fetchAll();
    } catch (error) {
      if (this.isActive()) { fill(status); feedback.error(error); }
      return;
    }
    if (!this.isActive()) return;
    fill(lead, "Repositories under ", mono(owner), " on GitHub, as seen by ", mono(page.source), page.installationId ? ` (installation ${page.installationId})` : "", ". Enable one to import it and keep both sides in step.");
    // The "Here" cell of each GitHub repository, updated in place while
    // imports are queued (the mirror workers run them).
    const cells = new Map<string, HTMLTableCellElement>();
    const showHere = (r: GithubRepoInfo) => {
      const here = cells.get(r.fullName)!;
      if (r.mirroredAs) {
        const state = r.importState;
        fill(here, link(`/${this.org}/${r.mirroredAs}`, r.mirroredAs), " ",
          state === "queued" && badge("importing", "info"),
          state === "failed" && badge("import failed", "bad"),
          state === "failed" && textButton("Retry", () => void act(() => api.mirror.importRepo(importOf(r)), { feedback, done: `${r.fullName} is queued again.`, after: () => void poll() })));
        return;
      }
      const enable = button("Enable", { variant: "default", onClick: async () => {
        enable.disabled = true;
        const ok = await act(() => api.mirror.importRepo(importOf(r)), { feedback, done: `${r.fullName} is queued for import.` });
        if (ok) { void this.loadRepos(); void poll(); } else enable.disabled = false;
      } });
      fill(here, enable);
    };
    const importOf = (r: GithubRepoInfo) => ({ ctx: ctx(), org: this.org, name: r.fullName.split("/")[1]!, githubRepo: r.fullName, mode: "import_drift", visibility: r.private ? "private" : "public" });
    fill(t.body, ...page.repos.map((r) => {
      const here = h("td");
      cells.set(r.fullName, here);
      return tr(
        sortKey(td("", external(r.htmlUrl, r.fullName), r.description && h("div", { class: "hint" }, r.description)), r.fullName),
        td("", badge(r.private ? "private" : "public"), r.archived && badge("archived", "warn"), r.fork && badge("fork")),
        td("", mono(r.defaultBranch)),
        timeCell(r.pushedAt, "never"),
        here,
      );
    }));
    page.repos.forEach(showHere);
    fill(status, page.repos.length === 0 && empty("GitHub lists no repositories for this owner with the current credential."));
    const progress = h("span", { class: "muted" });
    let polling = false;
    // Ask again every five seconds while an import is queued.
    const poll = async () => {
      if (polling) return;
      polling = true;
      try {
        while (this.isActive() && this.ghLoad === load) {
          let fresh: GithubRepoPage;
          try {
            fresh = await fetchAll();
          } catch { break; }
          if (!this.isActive() || this.ghLoad !== load) break;
          fresh.repos.filter((r) => cells.has(r.fullName)).forEach(showHere);
          const queued = fresh.repos.filter((r) => r.importState === "queued").length;
          const left = fresh.repos.filter((r) => !r.mirroredAs).length;
          enableAll.textContent = `Enable all ${left}`;
          enableAll.disabled = left === 0;
          progress.textContent = queued ? `${queued} importing` : "";
          if (!queued) { void this.loadRepos(); break; }
          await new Promise((done) => setTimeout(done, 5000));
        }
      } finally { polling = false; }
    };
    // Queue every repository under the owner that has no mirror yet. The
    // mirror workers import them; a restart only delays them.
    const todo = page.repos.filter((r) => !r.mirroredAs);
    const enableAll = button(`Enable all ${todo.length}`, { variant: "default", disabled: todo.length === 0, onClick: async () => {
      enableAll.disabled = true;
      const ok = await act(async () => {
        const res = await api.mirror.importAll({ ctx: ctx(), org: this.org, mode: "import_drift", skipArchived: false });
        if (res.skipped.length) feedback.error(`Not queued: ${res.skipped.join("; ")}`);
        return res;
      }, { feedback, done: "The imports are queued. The pull request history of each repository imports after its branches." });
      if (!ok) enableAll.disabled = false;
      void this.loadRepos();
      void poll();
    } });
    if (page.repos.some((r) => r.importState === "queued")) void poll();
    fill(paging, enableAll, progress);
  }

  // --- GitHub webhook secret ----------------------------------------------

  // GitHub signs every delivery to /hooks/github; the receiver accepts a
  // signature by any member of the organization's `webhook_inbound` set.
  // Without one, every delivery answers 401.
  private async loadWebhookSecret() {
    if (!this.info?.githubOwner) { fill(this.webhookBox); return; }
    const feedback = new Feedback();
    let count = 0;
    try {
      const page = await api.mirror.listCredentials({ ctx: ctx(), target: { org: this.org } });
      count = page.credentials.filter((c) => c.provider === "github" && c.purpose === "webhook_inbound" && !c.repo).length;
    } catch (error) {
      if (!this.isActive()) return;
      fill(this.webhookBox, section("GitHub webhook secret", null, feedback.element));
      feedback.error(error);
      return;
    }
    if (!this.isActive()) return;
    const secret = textField("Webhook secret", { type: "password", autocomplete: "off", required: true, class: "w-lg", helper: "The secret set on the GitHub App (or repository hook). Kept sealed; never shown again." });
    const url = `${location.origin}/hooks/github`;
    fill(this.webhookBox, section("GitHub webhook secret",
      h("span", null, "GitHub signs each delivery to ", mono(url), ". vcsstar accepts a signature made with any secret in this list."),
      feedback.element,
      count
        ? h("p", null, badge(`${count} secret${count === 1 ? "" : "s"} set`, "ok"), " Add another one to rotate; remove old ones under Mirror credentials.")
        : h("p", { class: "problem" }, "No webhook secret yet: GitHub deliveries are refused (401) until you set one."),
      form({ class: "form-row", onSubmit: () => void act(async () => {
        await api.mirror.setCredential({ ctx: ctx(), org: this.org, provider: "github", purpose: "webhook_inbound", authMethod: "pat", host: "github.com", secretRef: "stored", secret: secret.value });
        clear(secret);
      }, { done: "Webhook secret added.", feedback, after: () => { void this.loadWebhookSecret(); void this.loadCreds(); } }) }, secret, button("Add secret", { type: "submit", variant: "default" })),
    ));
  }

  // --- Members and teams ---------------------------------------------------

  private async loadMembers() {
    let page;
    try {
      page = await api.orgs.listMembers({ ctx: ctx(), org: this.org, page: { limit: 200 } });
    } catch {
      fill(this.membersBox);
      return;
    }
    if (!this.isActive()) return;
    fill(this.members.body, ...page.members.map((m) => tr(
      td("", who(m.identity), h("div", { class: "hint mono" }, `${m.identity.userId}@${m.identity.domain}`)),
      m.role,
      td("actions", this.isAdmin() && textButton("Remove", async () => {
        if (await confirmDanger(`Remove ${who(m.identity)}?`, "They keep nothing in this organization except repository grants made to them directly.", "Remove member")) {
          void act(() => api.orgs.removeMember({ ctx: ctx(), org: this.org, identity: `${m.identity.userId}@${m.identity.domain}` }), { done: "Member removed.", after: () => void this.loadMembers() });
        }
      }, { danger: true })),
    )));
    if (this.membersBox.childElementCount) return;
    const identity = textField("Identity", { required: true, placeholder: "user_id@domain", class: "w-lg", autocapitalize: "none", spellcheck: false, helper: "A person appears after one sign-in. The key is user_id@domain, never the handle." });
    const role = comboBox("Role", ["member", "admin", "owner"], { value: "member" });
    fill(this.membersBox, section("Members", null, this.members.wrap,
      this.isAdmin() && form({ class: "form-row", onSubmit: () => void act(async () => { await api.orgs.setMember({ ctx: ctx(), org: this.org, identity: identity.value, role: role.value }); clear(identity); }, { done: "Member set.", after: () => void this.loadMembers() }) }, identity, role, button("Add member", { type: "submit", variant: "default" })),
    ));
  }

  private async loadTeams() {
    let page;
    try {
      page = await api.orgs.listTeams({ ctx: ctx(), org: this.org });
    } catch {
      fill(this.teamsBox);
      return;
    }
    if (!this.isActive()) return;
    const list = h("div", { class: "stack" }, ...page.teams.map((t) => h("div", { class: "row team" },
      h("strong", null, t.name),
      h("span", { class: "muted" }, t.members.map(who).join(", ") || "no members"),
      h("span", { class: "grow" }),
      this.isAdmin() && textButton("Delete", async () => {
        if (await confirmDanger(`Delete the team ${t.name}?`, "Grants made to the team end.", "Delete team")) {
          void act(() => api.orgs.deleteTeam({ ctx: ctx(), org: this.org, team: t.name }), { done: "Team deleted.", after: () => void this.loadTeams() });
        }
      }, { danger: true }),
    )), page.teams.length === 0 && empty("No teams yet."));
    const name = textField("Team name", { required: true, class: "w-md" });
    fill(this.teamsBox, section("Teams", null, list,
      this.isAdmin() && form({ class: "form-row", onSubmit: () => void act(async () => { await api.orgs.createTeam({ ctx: ctx(), org: this.org, name: name.value }); clear(name); }, { done: "Team created.", after: () => void this.loadTeams() }) }, name, button("Create team", { type: "submit", variant: "default" })),
    ));
  }

  // --- Mirror credentials --------------------------------------------------

  private async loadCreds() {
    let page;
    const feedback = new Feedback();
    try {
      page = await api.mirror.listCredentials({ ctx: ctx(), target: { org: this.org } });
    } catch (error) {
      if (!this.isActive()) return;
      fill(this.credsBox, section("Mirror credentials", null, feedback.element));
      feedback.error(error);
      return;
    }
    if (!this.isActive()) return;
    const t = table(["Scope", "Provider", "Host", "Purpose", "Method", "Secret", ""]);
    fill(t.body, ...page.credentials.map((c) => tr(
      c.repo ? `${c.org}/${c.repo}` : c.org,
      c.provider, c.host,
      td("", mono(c.purpose)),
      c.authMethod === "github_app" ? "GitHub App" : "personal access token",
      td("", mono(c.secretRef)),
      td("actions", textButton("Remove", async () => {
        if (await confirmDanger("Remove this credential?", "Mirror actions that need it block until another member of the set works.", "Remove credential")) {
          void act(() => api.mirror.removeCredential({ ctx: ctx(), credentialId: c.id }), { done: "Credential removed.", after: () => void this.loadCreds() });
        }
      }, { danger: true })),
    )));
    const personal = Boolean(this.info?.personal);
    const provider = comboBox("Provider", personal ? ["github"] : ["github", "gitlab"], { value: "github" });
    const host = textField("Host", { value: "github.com", required: true, class: "w-md" });
    const purpose = comboBox("Purpose", ["mirror_git_push", "mirror_api", "import_fetch", "webhook_inbound"], { value: personal ? "mirror_api" : "mirror_git_push" });
    const method = comboBox("Method", [{ value: "pat", label: "Personal access token" }, { value: "github_app", label: "GitHub App" }], { value: "pat" });
    const secretRef = textField("Secret reference", { value: "stored", helper: "stored, or env:VAR for a secret the server has in its environment", class: "w-md" });
    const token = textField("Token", { type: "password", autocomplete: "off", class: "w-lg" });
    const appJson = textArea("App credential", { rows: 4, placeholder: '{"app_id": "…", "installation_id": "…", "private_key": "-----BEGIN RSA PRIVATE KEY-----…"}', class: "w-xl" });
    const sync = () => { const stored = secretRef.value === "stored"; show(token, stored && method.value === "pat"); show(appJson, stored && method.value === "github_app"); };
    method.addEventListener("change", sync); secretRef.addEventListener("input", sync);
    provider.addEventListener("change", () => {
      host.value = provider.value === "gitlab" ? "gitlab.com" : "github.com";
      if (provider.value === "gitlab") {
        method.value = "pat";
        if (purpose.value === "webhook_inbound") purpose.value = "mirror_git_push";
      }
      method.disabled = provider.value === "gitlab";
      sync();
    });
    appJson.hidden = true;
    fill(this.credsBox, section("Mirror credentials", "Credentials with the same purpose form a set; each action picks one. A stored secret is sealed with the instance key and never shown again.",
      t.wrap, page.credentials.length === 0 && empty(personal ? "No credentials yet. GitHub sync needs one." : "No credentials yet. The instance GitHub App and linked accounts still work without one."),
      panel(h("h3", null, "Set a credential"), form({ class: "form-stack", onSubmit: () => void act(async () => {
        const stored = secretRef.value === "stored";
        await api.mirror.setCredential({ ctx: ctx(), org: this.org, provider: provider.value, purpose: purpose.value, authMethod: method.value, host: host.value, secretRef: secretRef.value, secret: stored ? (method.value === "pat" ? token.value : appJson.value) : undefined });
        clear(token); clear(appJson);
      }, { done: "Credential set.", after: () => void this.loadCreds() }) },
        h("div", { class: "form-row" }, !personal && provider, !personal && host, purpose, method, !personal && secretRef),
        h("div", { class: "form-row" }, token, appJson),
        button("Set credential", { type: "submit", variant: "default" }),
      )),
    ));
  }

  // --- Service accounts ----------------------------------------------------

  private tokenFor: string | null = null;

  private async loadAccounts() {
    let page;
    try {
      page = await api.serviceAccounts.list({ ctx: ctx(), org: this.org });
    } catch {
      fill(this.accountsBox);
      return;
    }
    if (!this.isActive()) return;
    const t = table(["Account", "Identity", "Tokens", "State", ""]);
    fill(t.body, ...page.accounts.map((a) => tr(
      td("", h("strong", null, a.name), a.description && h("div", { class: "hint" }, a.description)),
      td("", mono(`${a.identity.userId}@${a.identity.domain}`, "small")),
      td("", String(a.activeTokens), " ", textButton(this.tokenFor === a.name ? "Hide tokens" : "Tokens", () => { this.tokenFor = this.tokenFor === a.name ? null : a.name; void this.loadAccounts(); })),
      td("", badge(a.disabledAt ? "disabled" : "active", a.disabledAt ? "bad" : "ok")),
      td("actions", a.disabledAt
        ? textButton("Enable", () => void act(() => api.serviceAccounts.enable({ ctx: ctx(), org: this.org, name: a.name }), { done: "Account enabled.", after: () => void this.loadAccounts() }))
        : textButton("Disable", async () => {
          if (await confirmDanger(`Disable ${a.name}?`, "Its tokens are refused until you enable it again.", "Disable account")) {
            void act(() => api.serviceAccounts.disable({ ctx: ctx(), org: this.org, name: a.name }), { done: "Account disabled.", after: () => void this.loadAccounts() });
          }
        }, { danger: true })),
    )));
    const tokensBox = h("div");
    if (this.tokenFor) void this.loadAccountTokens(this.tokenFor, tokensBox);
    const name = textField("Account name", { required: true, class: "w-md", autocapitalize: "none", spellcheck: false });
    const description = textField("Description", { class: "w-lg" });
    fill(this.accountsBox, section("Service accounts", "A service account never signs in. It holds API tokens for integrations that do not come through LinkKeys. Grant it roles like any identity, by its identity key.",
      t.wrap, page.accounts.length === 0 && empty("No service accounts yet."), tokensBox,
      form({ class: "form-row", onSubmit: () => void act(async () => { await api.serviceAccounts.create({ ctx: ctx(), org: this.org, name: name.value, description: description.value || undefined }); clear(name); clear(description); }, { done: "Service account created.", after: () => void this.loadAccounts() }) }, name, description, button("Create service account", { type: "submit", variant: "default" })),
    ));
  }

  private async loadAccountTokens(name: string, box: HTMLElement) {
    let page;
    try {
      page = await api.serviceAccounts.listTokens({ ctx: ctx(), org: this.org, name });
    } catch (error) {
      this.feedback.error(error);
      return;
    }
    if (!this.isActive() || this.tokenFor !== name) return;
    const t = table(["Name", "Scopes", "Created", "Expires", ""]);
    fill(t.body, ...page.tokens.map((k) => tr(
      k.name, td("small", k.scopes.join(", ")), timeCell(k.createdAt), timeCell(k.expiresAt, "never"),
      td("actions", textButton("Revoke", async () => {
        if (await confirmDanger(`Revoke the token "${k.name}"?`, "Anything that uses it stops at once.", "Revoke token")) {
          void act(() => api.serviceAccounts.revokeToken({ ctx: ctx(), org: this.org, name, tokenId: k.id }), { done: "Token revoked.", after: () => void this.loadAccounts() });
        }
      }, { danger: true })),
    )));
    const tokenName = textField("Token name", { required: true, class: "w-md" });
    const scopes = textField("Scopes", { value: "repo:read,pr:read", class: "w-lg", helper: "Comma separated, at most your own scopes." });
    fill(box, panel(h("h3", null, `Tokens of ${name}`), t.wrap, page.tokens.length === 0 && empty("No tokens yet."),
      form({ class: "form-row", onSubmit: () => void act(async () => {
        const created = await api.serviceAccounts.createToken({ ctx: ctx(), org: this.org, name, tokenName: tokenName.value, scopes: csv(scopes.value) });
        clear(tokenName);
        await showSecretOnce(`Token "${created.name}" of ${name}`, created.secret ?? "", h("span", null, "Send it as ", mono("Authorization: Bearer"), " on ", mono("/csil/v1/rpc"), ", or ", mono(`vcsstar login ${location.origin} --token-stdin`), "."));
      }, { after: () => void this.loadAccounts() }) }, tokenName, scopes, button("Create token", { type: "submit" })),
    ));
  }
}

// Keep `meta` imported for pages that extend this one later.
void meta;
