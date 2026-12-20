---
type: Playbook
title: Switch to the startfirstbyte Git and GitHub profile
description: How to select and verify the startfirstbyte profile before running Git and GitHub CLI operations in this repository.
tags: [development, git, github, profile]
status: stable
---

# Switch to the `startfirstbyte` Git and GitHub Profile

Always ensure Git and GitHub CLI (`gh`) operations in this repository (`startfirstbyte/strix-hub`) run under the `startfirstbyte` profile before pushing branches, creating or editing pull requests and issues, or inspecting private workflow runs.

This playbook applies to developers and coding agents working on machines that have multiple Git or GitHub accounts configured.

## Configuration Sources and Precedence

| Layer | Source | Precedence | Consumer |
| --- | --- | --- | --- |
| GitHub CLI active account | `gh` keyring / `~/.config/gh/hosts.yml` | Active `github.com` account selected by `gh auth switch` | `gh pr`, `gh issue`, `gh run`, `gh api`, and HTTPS `git` when using `gh` as credential helper |
| Git commit identity | `.git/config` (`--local`), `~/.gitconfig` (`--global`), system config | Local > Global > System | `git commit` (`user.name`, `user.email`) |
| Git remote transport | `.git/config` (`remote.origin.url`) and `~/.ssh/config` (for SSH host aliases) | Repo remote URL + matching SSH `Host` block | `git fetch`, `git pull`, `git push` |

## 1. Switch `gh` to `startfirstbyte`

Check which `github.com` account is currently active:

```sh
gh auth status --hostname github.com
```

### Interactive Shell (Developer)

Switch the active `gh` account to `startfirstbyte`:

```sh
gh auth switch --hostname github.com --user startfirstbyte
```

Verify that `startfirstbyte` is now active:

```sh
gh auth status --hostname github.com --active --json hosts --jq '.hosts["github.com"][0].login'
```

Expected output: `startfirstbyte`.

If `startfirstbyte` is not yet logged in on the machine, sign in first and re-run the check:

```sh
gh auth login --hostname github.com
```

### Automated Commands and Agents (Temporary Switch with Restore)

When an agent or script runs on a multi-account machine, capture the previously active `github.com` account, switch to `startfirstbyte` for the command, and restore the original account on exit so other repositories are unaffected:

```sh
prev_account="$(gh auth status --hostname github.com --active --json hosts --jq '.hosts["github.com"][0].login' 2>/dev/null || true)"
if [ -n "$prev_account" ] && [ "$prev_account" != "startfirstbyte" ]; then
  trap 'gh auth switch --hostname github.com --user "$prev_account" >/dev/null 2>&1 || true' EXIT
  gh auth switch --hostname github.com --user startfirstbyte
fi

# Run GitHub CLI or HTTPS Git commands for startfirstbyte/strix-hub here
gh pr status --repo startfirstbyte/strix-hub
```

Always pass `--repo startfirstbyte/strix-hub` to `gh` subcommands that accept it.

## 2. Verify Git Remote and SSH Transport

Confirm `origin` points to `startfirstbyte/strix-hub`:

```sh
git remote -v
```

Verify that the remote transport can authenticate against `startfirstbyte/strix-hub` before pushing:

```sh
git ls-remote --heads origin
```

- If `origin` uses an SSH URL (including a custom SSH `Host` alias in `~/.ssh/config`), ensure that host alias selects the SSH key authorized for `startfirstbyte` with `IdentitiesOnly yes`.
- If `origin` uses an HTTPS URL backed by `gh auth setup-git`, switching `gh` to `startfirstbyte` in Step 1 selects the matching token.

## 3. Verify Repository-Local Commit Identity

Check which `user.name` and `user.email` Git resolves in this repository and which file supplies them:

```sh
git config --show-origin --get-all user.name
git config --show-origin --get-all user.email
```

If the effective author comes from a global `~/.gitconfig` belonging to another profile, set a repository-local override in `.git/config` (untracked, stays local to your clone):

```sh
git config --local user.name "<your-startfirstbyte-name>"
git config --local user.email "<your-startfirstbyte-email>"
```

Do not commit personal usernames, personal email addresses, tokens, or machine-specific SSH key paths into repository files.

## Quick Verification Checklist

| Check | Command | Expected Result |
| --- | --- | --- |
| Active `gh` account | `gh auth status --hostname github.com --active --json hosts --jq '.hosts["github.com"][0].login'` | `startfirstbyte` |
| Remote repository | `git remote -v` | Points to `startfirstbyte/strix-hub` |
| Remote authentication | `git ls-remote --heads origin` | Lists remote branches without permission errors |
| Commit author | `git config --show-origin user.name && git config --show-origin user.email` | Resolves to the intended `startfirstbyte` identity |
| Working branch | `git branch --show-current` | The branch you mean to change. Check it before every commit and push instead of assuming the branch the turn started on |
| Post-command restore (agents) | `gh auth status --hostname github.com` | Previous default account is active again after the command exits |
