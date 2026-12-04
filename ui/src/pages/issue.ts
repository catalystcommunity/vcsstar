// One issue: the description, the comments, labels and assignees, and the
// actions a signed-in person can take.
import { markdown } from "../render";
import { api, ctx, when, who } from "../api";
import { button, fill, form, h, external, textArea, textField, clear } from "../dom";
import { live } from "../live";
import { Page } from "../page";
import { act, badge, confirmDanger, Feedback, firstLine, loading, pageHead, panel } from "../ui";
import { triagePanel } from "./triage";
import type { Comment, Issue } from "../generated/types.gen.ts";

export class IssuePage extends Page {
  private org = "";
  private name = "";
  private number = 0;
  private issue?: Issue;
  private repoRole?: string;
  private readonly feedback = new Feedback();
  private readonly titleText = document.createTextNode("");
  private readonly numberText = h("span", { class: "muted pr-number" });
  private readonly summary = h("div", { class: "pr-summary" });
  private readonly side = h("div");
  private readonly conversation = h("div");

  private get ref() { return { org: this.org, name: this.name }; }

  protected build() {
    const parts = this.context.path.split("/").filter(Boolean).map(decodeURIComponent);
    this.org = parts[0] ?? ""; this.name = parts[1] ?? ""; this.number = Number(parts[3]);
    this.title = `${this.name} #${this.number}`;
    return [
      pageHead([[this.org, `/${this.org}`], [this.name, `/${this.org}/${this.name}`], ["Issues", `/${this.org}/${this.name}/issues`]], [this.titleText, " ", this.numberText], this.summary),
      this.feedback.element,
      this.side,
      this.conversation,
    ];
  }

  protected connected() {
    this.own(live.subscribe([`${this.org}/${this.name}`], (e) => {
      if (e.subject === String(this.number)) void this.load();
    }));
  }

  protected async start() {
    fill(this.conversation, loading());
    await this.load();
  }

  private get writer() { return ["write", "maintain", "admin"].includes(this.repoRole ?? ""); }
  private get mine() {
    const me = this.context.session?.identity;
    return Boolean(me && this.issue && me.userId === this.issue.author.userId && me.domain === this.issue.author.domain);
  }

  private async load() {
    try {
      const [issue, comments, repo] = await Promise.all([
        api.issues.get({ ctx: ctx(), repo: this.ref, number: this.number }),
        api.issues.listComments({ ctx: ctx(), repo: this.ref, number: this.number }),
        this.context.session && this.repoRole === undefined ? api.repos.get({ ctx: ctx(), repo: this.ref }).catch(() => null) : Promise.resolve(null),
      ]);
      if (repo) this.repoRole = repo.viewerRole;
      if (!this.isActive()) return;
      this.issue = issue;
      this.title = `${firstLine(issue.title)} #${issue.number}`;
      document.title = `${this.title} - vcsstar`;
      this.titleText.data = issue.title;
      this.numberText.textContent = `#${issue.number}`;
      fill(this.summary,
        badge(issue.state, issue.state === "open" ? "info" : "bad"),
        h("span", null, h("strong", null, who(issue.author)), ` opened ${when(issue.createdAt)}`),
        issue.closedBy && h("span", { class: "muted" }, `closed by ${who(issue.closedBy)}`),
        issue.githubUrl && external(issue.githubUrl, `GitHub #${issue.githubNumber}`));
      fill(this.side, triagePanel({ repo: this.ref, number: this.number, labels: issue.labels, assignees: issue.assignees, pr: false, canEdit: this.writer, onChange: () => void this.load() }));
      fill(this.conversation,
        this.entry([h("strong", null, who(issue.author)), h("span", { class: "muted" }, when(issue.createdAt))], issue.body || "_No description._"),
        ...comments.comments.map((c) => this.commentEntry(c)),
        this.context.session && this.actions(issue));
    } catch (error) {
      if (this.isActive()) { fill(this.conversation); this.feedback.error(error); }
    }
  }

  private entry(head: unknown[], body?: string | null) {
    return h("article", { class: "entry" }, h("header", { class: "row small" }, ...(head as never[])), body && h("div", { class: "entry-body" }, markdown(body, { ...this.ref, rev: "HEAD", dir: "" })));
  }

  private commentEntry(c: Comment) {
    const entry = this.entry([h("strong", null, who(c.author)), h("span", { class: "muted" }, when(c.createdAt)), c.editedAt && h("span", { class: "muted" }, "edited")], c.body);
    const me = this.context.session?.identity;
    const mayEdit = me && ((me.userId === c.author.userId && me.domain === c.author.domain) || ["maintain", "admin"].includes(this.repoRole ?? ""));
    if (mayEdit) {
      const edit = h("div");
      entry.append(h("div", { class: "row" }, button("Edit", { variant: "default", onClick: () => {
        const body = textArea("Comment", { value: c.body, rows: 4, autogrow: true });
        fill(edit, form({ onSubmit: () => void act(() => api.issues.editComment({ ctx: ctx(), repo: this.ref, number: this.number, commentId: c.id, body: body.value }), { feedback: this.feedback, after: () => void this.load() }) }, body, button("Save", { type: "submit" }), button("Cancel", { onClick: () => fill(edit) })));
      } }), button("Delete", { variant: "default", onClick: async () => {
        if (await confirmDanger("Delete this comment?", "The deletion will be sent to connected repositories. VcsStar keeps a stored record.", "Delete")) {
          void act(() => api.issues.deleteComment({ ctx: ctx(), repo: this.ref, number: this.number, commentId: c.id }), { feedback: this.feedback, after: () => void this.load() });
        }
      } })), edit);
    }
    return entry;
  }

  private actions(issue: Issue) {
    const text = textArea("Comment", { rows: 4, autogrow: true, placeholder: "Say what you see" });
    const comment = button("Comment", { variant: "default", onClick: () => void act(async () => { await api.issues.comment({ ctx: ctx(), repo: this.ref, number: this.number, body: text.value }); clear(text); }, { done: "Comment posted.", after: () => void this.load() }) });
    const parts: unknown[] = [panel(text, h("div", { class: "row" }, comment))];
    if (this.writer || this.mine) {
      const editBox = h("div");
      parts.push(h("div", { class: "row" },
        button("Edit", { variant: "default", onClick: () => {
          const title = textField("Title", { required: true, value: issue.title, class: "w-xl" });
          const body = textArea("Description", { value: issue.body ?? "", rows: 6, class: "w-xl" });
          fill(editBox, panel(form({ class: "form-stack", onSubmit: () => void act(() => api.issues.update({ ctx: ctx(), repo: this.ref, number: this.number, title: title.value, body: body.value }), { done: "Saved.", after: () => void this.load() }) },
            title, body, h("div", { class: "row" }, button("Save", { type: "submit" }), button("Cancel", { variant: "default", onClick: () => fill(editBox) })))));
        } }),
        issue.state === "open"
          ? button("Close issue", { variant: "danger", onClick: async () => {
            if (await confirmDanger("Close this issue?", "You can reopen it later. Connected repositories close it too.", "Close issue")) void act(() => api.issues.close({ ctx: ctx(), repo: this.ref, number: this.number }), { done: "Issue closed.", after: () => void this.load() });
          } })
          : button("Reopen", { variant: "default", onClick: () => void act(() => api.issues.reopen({ ctx: ctx(), repo: this.ref, number: this.number }), { done: "Reopened.", after: () => void this.load() }) })),
      editBox);
    }
    return h("div", { class: "stack" }, ...(parts as never[]));
  }
}
