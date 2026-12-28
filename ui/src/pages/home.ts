// Repositories: every repository the viewer can see, the organizations, and
// the two create forms for a signed-in viewer.
import { api, ctx, when } from "../api";
import { button, fill, form, h, link, textField, clear } from "../dom";
import { Page } from "../page";
import { act, badge, empty, Feedback, loading, meta, mono, pageHead, panel, section, sortKey, table, td, timeCell, tr } from "../ui";
import { createRepoPanel } from "./create-repo";
import type { Repo } from "../generated/types.gen.ts";

export class HomePage extends Page {
  title = "Repositories";
  private readonly repoTable = table(["Repository", "Visibility", "Default branch", "Mirror", "Last push", "Created"]);
  private readonly repoStatus = h("div");
  private readonly count = h("p", { class: "lead" });
  private readonly orgList = h("div", { class: "chips" });
  private readonly installBox = h("div");
  private readonly feedback = new Feedback();
  private readonly repoForm = h("div");
  private readonly personalBox = h("div");

  protected build() {
    const signedIn = Boolean(this.context.session);
    return [
      pageHead([], "Repositories", this.count),
      this.feedback.element,
      this.repoTable.wrap,
      this.repoStatus,
      section("Organizations", null, this.orgList),
      this.installBox,
      signedIn && h("div", { class: "panel-grid" }, this.repoForm, this.personalBox, this.newOrgPanel()),
    ];
  }

  protected async start() {
    fill(this.repoStatus, loading());
    this.showPersonal();
    await Promise.all([this.loadRepos(), this.loadOrgs()]);
    if (this.context.session) await this.loadInstallations();
  }

  // Where the instance's GitHub Apps are installed. An owner without an
  // organization here gets a button that makes one with that GitHub owner;
  // its page then lists the repositories to enable.
  private async loadInstallations() {
    let list;
    try {
      list = await api.mirror.listGithubInstallations({ ctx: ctx() });
    } catch {
      fill(this.installBox);
      return;
    }
    if (!this.isActive()) return;
    if (list.installations.length === 0 && list.errors.length === 0) { fill(this.installBox); return; }
    const t = table(["GitHub owner", "App", "Repositories", "Here"]);
    fill(t.body, ...list.installations.map((i) => {
      const here = h("td");
      if (i.vcsstarOrgs.length) fill(here, ...i.vcsstarOrgs.map((o) => link(`/${o}`, o)));
      else {
        const name = i.owner.toLowerCase().replace(/[^a-z0-9-]/g, "-");
        const make = button(`Create ${name}`, { variant: "default", onClick: async () => {
          make.disabled = true;
          const ok = await act(() => api.orgs.create({ ctx: ctx(), name, githubOwner: i.owner }), { done: `Organization ${name} created for ${i.owner}.`, after: () => { void this.loadOrgs(); void this.loadInstallations(); } });
          if (!ok) make.disabled = false;
        } });
        fill(here, make);
      }
      return tr(
        td("", mono(i.owner), " ", badge(i.ownerType === "Organization" ? "org" : "user")),
        td("", i.appSlug ? mono(i.appSlug) : mono(i.appId), h("div", { class: "hint" }, `installation ${i.installationId}`)),
        i.repositorySelection === "all" ? "all" : "selected",
        here,
      );
    }));
    fill(this.installBox, section("GitHub App installations", "Owners where this instance's GitHub Apps are installed. Open the organization to enable its repositories.", t.wrap, ...list.errors.map((e) => h("p", { class: "problem" }, e))));
  }

  private async loadRepos() {
    try {
      const page = await api.repos.list({ ctx: ctx(), page: { limit: 200 } });
      if (!this.isActive()) return;
      this.showRepos(page.repos);
    } catch (error) {
      if (this.isActive()) { fill(this.repoStatus); this.feedback.error(error); }
    }
  }

  private showRepos(repos: Repo[]) {
    this.count.textContent = repos.length === 1 ? "One repository" : `${repos.length} repositories`;
    fill(this.repoTable.body, ...repos.map((r) =>
      tr(
        sortKey(td("", link(`/${r.org}/${r.name}`, h("span", { class: "repo-org" }, `${r.org} / `), h("strong", null, r.name)), r.description && h("div", { class: "hint" }, r.description)), `${r.org}/${r.name}`),
        r.visibility,
        td("", mono(r.defaultBranch)),
        td("", r.mirrorEnabled ? badge("mirrored", "info") : badge("local")),
        timeCell(r.pushedAt, "never"),
        timeCell(r.createdAt),
      ),
    ));
    fill(this.repoStatus, repos.length === 0 && empty(this.context.session ? "No repositories you can see yet. Create one below, or enable a GitHub repository from an organization page." : "No public repositories yet. Sign in to see the ones you have access to."));
  }

  private async loadOrgs() {
    try {
      const page = await api.orgs.list({ ctx: ctx(), page: { limit: 200 } });
      if (!this.isActive()) return;
      fill(this.orgList, ...page.orgs.map((o) => link(`/${o.name}`, o.displayName ?? o.name)));
      if (page.orgs.length === 0) fill(this.orgList, h("p", { class: "hint" }, "No organizations yet."));
      const session = this.context.session;
      if (!session) return;
      // The caller's own organization comes first, also when the page of
      // organizations is too short to have it.
      const own = session.personalOrg ? [await api.orgs.get({ ctx: ctx(), org: session.personalOrg })] : [];
      if (!this.isActive()) return;
      fill(this.repoForm, createRepoPanel([...own, ...page.orgs.filter((o) => o.name !== session.personalOrg)], (path) => this.context.navigate(path)));
    } catch (error) {
      if (this.isActive()) this.feedback.error(error);
    }
  }

  /** One step for a person without a personal organization. */
  private showPersonal() {
    const session = this.context.session;
    if (!session || session.personalOrg) return;
    const name = textField("Name", { required: true, value: session.identity.handle ?? "", autocapitalize: "none", spellcheck: false, helper: "Your repositories are at /name/repository. You cannot change the name later." });
    const feedback = new Feedback();
    fill(this.personalBox, panel(
      h("h3", null, "Your own repositories"),
      h("p", { class: "hint" }, "Make your personal organization to create public and private repositories of your own."),
      feedback.element,
      form({ class: "form-stack", onSubmit: () => void act(async () => {
        const org = await api.orgs.createPersonal({ ctx: ctx(), name: name.value });
        session.personalOrg = org.name;
        this.context.navigate(`/${org.name}`);
      }, { feedback }) }, name, button("Create personal organization", { type: "submit" })),
    ));
  }

  private newOrgPanel() {
    const name = textField("Name", { required: true, autocapitalize: "none", spellcheck: false, helper: "Needs instance admin rights unless open creation is on." });
    return panel(
      h("h3", null, "New organization"),
      form({ class: "form-row", onSubmit: () => void act(async () => {
        await api.orgs.create({ ctx: ctx(), name: name.value });
        clear(name);
      }, { done: "Organization created.", after: () => void this.loadOrgs() }) }, name, button("Create organization", { type: "submit" })),
      meta(),
    );
  }
}
