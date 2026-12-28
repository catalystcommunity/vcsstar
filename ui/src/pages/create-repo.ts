import { api, ctx } from "../api";
import { button, checkBox, comboBox, fill, form, h, textField } from "../dom";
import type { Org } from "../generated/types.gen.ts";
import { act, Feedback, panel } from "../ui";

export function createRepoPanel(orgs: Org[], navigate: (path: string) => void) {
  const choices = orgs.filter((o) => o.viewerRole === "member" || o.viewerRole === "admin" || o.viewerRole === "owner");
  if (!choices.length) return null;
  const orgBox = comboBox("Organization", choices.map((o) => o.name), { required: true, value: choices[0]!.name });
  const name = textField("Repository name", { required: true, autocapitalize: "none", spellcheck: false });
  const options = [
    { value: "org", label: "Organization", description: "Members of the organization" },
    { value: "private", label: "Private", description: "Only people with a grant" },
    { value: "public", label: "Public", description: "Anyone, read only" },
  ];
  const visibility = comboBox("Visibility", options, { value: "org" });
  const selectedOrg = () => choices.length === 1 ? choices[0]! : choices.find((o) => o.name === orgBox.value);
  const syncBox = h("div");
  const sync = checkBox("");
  function selectOrg() {
    const org = selectedOrg();
    const owner = org?.githubOwner;
    // A personal organization has one member, so "Organization" is not a
    // choice there. GitHub sync needs the owner's own credential: opt in.
    visibility.options = org?.personal ? options.slice(1) : options;
    visibility.value = org?.personal ? "private" : "org";
    sync.checked = Boolean(owner) && !org?.personal;
    sync.textContent = owner ? `Create and sync an empty repository on GitHub under ${owner}` : "";
    fill(syncBox, owner && sync);
  }
  orgBox.addEventListener("change", selectOrg);
  selectOrg();
  const feedback = new Feedback();
  const submit = button("Create repository", { type: "submit" });
  return panel(h("h3", null, "New repository"), feedback.element, form({ onSubmit: async () => {
    if (submit.disabled) return;
    submit.disabled = true;
    try {
      await act(async () => {
        const repo = await api.repos.create({ ctx: ctx(), org: selectedOrg()!.name, name: name.value,
          visibility: visibility.value, syncToGithub: sync.checked });
        navigate(`/${repo.org}/${repo.name}`);
      }, { feedback });
    } finally { submit.disabled = false; }
  } }, choices.length > 1 && orgBox, name, visibility, syncBox, submit));
}
