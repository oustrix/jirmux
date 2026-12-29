# Pull requests through the REST API of Bitbucket

Replaces the asking of a chat in `2026-12-23-pull-requests-design.md`. Push and fetch stay with git.

## Why
The user does not want an agent between a button and Bitbucket.

## What
- Settings, section Bitbucket: server URL, HTTP access token (Keychain, account `bitbucket-token`), TLS switch; Connect checks before saving, Disconnect forgets both. A saved token is never sent to another address.
- The pull requests of the task's branches are asked for when the tab opens, and on Refresh (after the fetch), never by the 5 s poll. What was told is kept with the connection, so changing the connection forgets it.
- Asked only about repositories whose `origin` is on the configured host.
- "Create pull request" opens a form under the step: title (`KEY summary`; the name of the staging branch for a promotion), description (commits; for a promotion the keys of all tasks first), default reviewers as checkboxes. One POST on the user's click.
- A merged pull request whose source commit has all of the branch counts as merged, though git does not find the commits: a squash.

## Not
Merging, declining, approving, comments. Reading transcripts for pull requests goes away.

## Approaches
REST with an own token (picked); the token of the MCP server's files (no: not ours, their format may change); a chat (what is replaced).
