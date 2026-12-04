// Labels, assignees, and requested reviewers of a pull request or an
// issue (one number sequence), and the label list of a repository.
import { api, ctx, who } from "../api";
import { button, fill, form, h, textField, textButton, clear } from "../dom";
import { act, confirmDanger, csv, empty, Feedback, panel, table, td, tr } from "../ui";
import type { Identity, Label } from "../generated/types.gen.ts";

type RepoRef = { org: string; name: string };

/** A label with its color. The text color follows the background. */
export function labelChip(l: Label): HTMLSpanElement {
  const hex = /^[0-9a-f]{6}$/i.test(l.color) ? l.color : "ededed";
  const [r, g, b] = [0, 2, 4].map((i) => parseInt(hex.slice(i, i + 2), 16));
  const dark = (r! * 299 + g! * 587 + b! * 114) / 1000 < 140;
  return h("span", { class: "label-chip", style: `background:#${hex};color:${dark ? "#fff" : "#111"}`, title: l.description ?? "" }, l.name);
}

export function labelChips(labels?: Label[]): HTMLSpanElement | false {
  return Boolean(labels && labels.length) && h("span", { class: "label-chips" }, ...labels!.map(labelChip));
}

const key = (i: Identity) => `${i.userId}@${i.domain}`;

function people(list?: Identity[]): string {
  return list && list.length ? list.map((i) => who(i)).join(", ") : "nobody";
}

/** The side panel of a request or an issue. `canEdit` shows the fields. */
export function triagePanel(o: {
  repo: RepoRef;
  number: number;
  labels?: Label[];
  assignees?: Identity[];
  reviewers?: Identity[];
  pr: boolean;
  canEdit: boolean;
  onChange: () => void;
}): HTMLElement {
  const feedback = new Feedback();
  const view = h("div", { class: "stack" },
    h("div", null, h("strong", null, "Labels "), labelChips(o.labels) || h("span", { class: "muted" }, "none")),
    h("div", null, h("strong", null, "Assignees "), h("span", null, people(o.assignees))),
    o.pr && h("div", null, h("strong", null, "Requested reviewers "), h("span", null, people(o.reviewers))),
  );
  if (!o.canEdit) return panel(view);
  const editBox = h("div");
  const edit = () => {
    const labels = textField("Labels", { value: (o.labels ?? []).map((l) => l.name).join(", "), class: "w-xl", placeholder: "bug, docs" });
    const assignees = textField("Assignees", { value: (o.assignees ?? []).map(key).join(", "), class: "w-xl", placeholder: "user_id@domain, ..." });
    const reviewers = o.pr ? textField("Requested reviewers", { value: (o.reviewers ?? []).map(key).join(", "), class: "w-xl", placeholder: "user_id@domain, ..." }) : null;
    fill(editBox, form({ class: "form-stack", onSubmit: () => void act(async () => {
      await api.labels.setLabels({ ctx: ctx(), repo: o.repo, number: o.number, labels: csv(labels.value) });
      await api.labels.setAssignees({ ctx: ctx(), repo: o.repo, number: o.number, assignees: csv(assignees.value) });
      if (reviewers) await api.pullRequests.requestReviewers({ ctx: ctx(), repo: o.repo, number: o.number, reviewers: csv(reviewers.value) });
      fill(editBox);
    }, { feedback, done: "Saved.", after: o.onChange }) },
      labels, assignees, reviewers,
      h("p", { class: "hint" }, "A label that does not exist is created. People are identity keys (user_id@domain). On GitHub, only people with a GitHub account are set; teams do not sync."),
      h("div", { class: "row" }, button("Save", { type: "submit" }), textButton("Cancel", () => fill(editBox)))));
  };
  return panel(view, feedback.element, h("div", { class: "row" }, button("Edit", { variant: "default", onClick: edit })), editBox);
}

/** The labels of a repository: list, and for writers create, edit, delete. */
export function labelsSection(repo: RepoRef, canEdit: boolean): HTMLElement {
  const feedback = new Feedback();
  const list = table(["Label", "Description", ""]);
  const status = h("div");
  const editBox = h("div");
  async function load() {
    try {
      const all = await api.labels.list({ ctx: ctx(), repo });
      fill(list.body, ...all.labels.map((l) => tr(td("", labelChip(l)), td("muted", l.description ?? ""), td("actions", canEdit && [
        textButton("Edit", () => open(l)),
        textButton("Delete", async () => {
          if (await confirmDanger(`Delete label ${l.name}?`, "It is removed from every pull request and issue here, and from connected repositories.", "Delete label")) {
            void act(() => api.labels.delete({ ctx: ctx(), repo, id: l.id }), { feedback, done: "Label deleted.", after: () => void load() });
          }
        }, { danger: true }),
      ]))));
      fill(status, all.labels.length === 0 && empty("No labels."));
    } catch (error) {
      feedback.error(error);
    }
  }
  function open(l?: Label) {
    const name = textField("Name", { required: true, value: l?.name ?? "" });
    const color = textField("Color", { value: l?.color ?? "ededed", placeholder: "six hex digits" });
    const description = textField("Description", { value: l?.description ?? "", class: "w-lg" });
    fill(editBox, panel(form({ class: "form-row", onSubmit: () => void act(async () => {
      if (l) await api.labels.update({ ctx: ctx(), repo, id: l.id, name: name.value, color: color.value, description: description.value });
      else await api.labels.create({ ctx: ctx(), repo, name: name.value, color: color.value, description: description.value || undefined });
      clear(name);
      fill(editBox);
    }, { feedback, done: l ? "Label saved." : "Label created.", after: () => void load() }) },
      name, color, description, button(l ? "Save" : "Create", { type: "submit" }), textButton("Cancel", () => fill(editBox)))));
  }
  void load();
  return h("div", { class: "stack" }, feedback.element,
    canEdit && h("div", { class: "row toolbar" }, button("New label", { variant: "default", onClick: () => open() })),
    editBox, list.wrap, status);
}
