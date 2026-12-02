-- When false (the default), the base SHA of an open pull request moves only
-- when its head branch changes. When true, it also follows the base branch.
ALTER TABLE repos ADD COLUMN pr_base_follows_branch boolean NOT NULL DEFAULT false;
