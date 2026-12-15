# NinoCut Ideas

This file defines how ideas for NinoCut are captured, triaged, answered, and
moved into the roadmap. It is the rules file for the inbox in `ideas/`. The
engineering contract is in `AGENTS.md`; committed scope is in `ROADMAP.md`.

## Quick start

1. Open `ideas/NinoCut Ideas.exe`.
2. Click **New idea**, fill in title, details, and why it matters, then **Send idea**.
3. The app writes one Markdown file to `ideas/YYYY-MM-DD-slug.md`.
4. Agents read `ideas.md` and every `ideas/*.md` at the start of a work session.
5. Read the **Triage** tab in the app and answer questions in **Conversation**.
6. Accepted ideas are added to `ROADMAP.md`. Rejected ideas stay here with a reason.

## Ownership

- `ideas/` belongs to the user. Only the user creates new ideas.
- Agents never add feature ideas, wishlist items, or TODOs to `ideas/`.
- Agents never delete, rewrite, reorder, or shorten user text.
- The app writes the user's idea content and user replies. Agents may update
  `Status`, `Updated`, the `Triage` section, and append agent entries to
  `Conversation`.
- The user may edit title, details, and why in the app, and reply in
  `Conversation`. The app does not change `Status`.

## Folder layout

```text
ideas.md                     these rules
ideas/                       one Markdown file per idea + the local app
  NinoCut Ideas.exe          local inbox window (HTML embedded, offline)
  YYYY-MM-DD-slug.md         one idea
tools/ideas-app/             app source; not copied into the runtime folder
  src/                       Rust server and Markdown store
  ui/index.html              the HTML/CSS/JS interface embedded in the EXE
```

The runtime folder intentionally contains only the EXE and idea Markdown files.
The HTML source stays in the repository for maintenance and future hosting.

## Idea file format

Every idea is one UTF-8 Markdown file. The app writes and preserves this shape:

```md
# Idea: A short title

- Status: new
- Created: 2026-12-14T22:11:45+01:00
- Updated: 2026-12-14T22:11:45+01:00

## Details

What should NinoCut do?

## Why it matters

What problem does it solve?

## Triage

_No triage yet._

## Conversation

_No replies yet._
```

Rules:

- The first line is `# Idea: <title>`. The file name is the stable ID.
- `Status` and `Updated` are maintained by agents. The app creates files with
  `Status: new`.
- `Details` and `Why it matters` are user-owned.
- `Triage` is agent-owned. It holds the decision or exactly one clarifying
  question.
- `Conversation` is append-only for both sides. Replies use
  `### YYYY-MM-DD HH:MM - user` or `### YYYY-MM-DD HH:MM - agent`.
- Do not rename an accepted file when its title changes; IDs must stay stable.
- Keep hand edits in the same shape so the app can parse the idea.

## Status values

| Status | Meaning |
| --- | --- |
| `new` | User created the idea; no triage yet |
| `needs clarification` | One focused question is waiting in `Triage` |
| `accepted` | Placed in `ROADMAP.md`; `Triage` names the milestone |
| `rejected` | Out of scope or conflicts with a product constraint |

The app displays these four values. Unknown values are shown as-is, so an agent
should stick to the list.

## What the user does

- **Create:** open the app, click **New idea**, fill the form, click **Send idea**.
- **Inspect:** use the inbox filter and search. The tabs show the idea, the
  agent's triage, and the conversation.
- **Edit:** click **Edit idea** to change title, details, or why. The agent's
  triage and the conversation are preserved.
- **Reply:** open **Conversation**, write a response, and click **Send reply**.
  This is how a `needs clarification` question gets answered.
- **Rules:** click **Rules** in the top bar to read this file inside the app.
- **Quit:** use **Quit app** in the Rules window. The local server stops.

## Agent triage protocol

At the start of every work session that touches NinoCut, and before any roadmap
or planning change, an agent must:

1. Read this file.
2. Read every `ideas/*.md`.
3. Triage each file whose status is `new`, or whose user text or conversation
   changed since the last triage.
4. Decide:
   - **Accepted:** add a concise deliverable to the matching milestone in
     `ROADMAP.md` (or the post-1.0 backlog), set `Status: accepted`, update
     `Updated`, and write a short `Triage` note naming the milestone.
   - **Needs clarification:** append exactly one focused question to `Triage`,
     set `Status: needs clarification`, update `Updated`, and do not change the
     roadmap yet.
   - **Rejected:** explain the conflicting constraint or non-goal in `Triage`,
     set `Status: rejected`, and update `Updated`.
5. If the user replied to a question, re-evaluate instead of asking again.
6. Report the result to the user: idea, decision, and destination.
7. Never implement an idea before it appears in `ROADMAP.md`.

Agents may append to `Conversation` to keep a visible thread, but the decision
and the question belong in `Triage`. Do not silently drop an idea.

## Accepted ideas and the roadmap

- Adding an idea to `ROADMAP.md` records a commitment to scope, not a promise of
  immediate implementation.
- Milestones are worked in order. An accepted idea may land in a later milestone
  or remain in the post-1.0 backlog.
- If roadmap constraints change, an agent may move an accepted item, but must
  update the idea's `Triage` note and explain why.

## Editing and synchronization

- The app reads the Markdown files on every refresh (about every 15 seconds) and
  after each save.
- The app writes through a local loopback server with a per-session token. It does
  not use a cloud service.
- If an agent and the app edit the same file at the same time, the last writer
  wins. Avoid editing an idea while an agent is actively triaging it; refresh
  the app afterwards.
- The app binds only to `127.0.0.1` and exits after the window has been idle for
  about three minutes, or immediately via **Quit app**.
- The EXE contains the UI. No Node.js, Python, browser extension, or network
  connection is required.

## GitHub and hosting note

A static GitHub Pages version cannot write Markdown files into a repository
without a backend or the GitHub API, so the local EXE is the supported interface
for now. The HTML/CSS/JS source remains at `tools/ideas-app/ui/index.html` for a
future hosted adapter, but that adapter is not part of the current build.

## Related documents

- `AGENTS.md` - engineering invariants, build rules, and the same triage workflow
- `ROADMAP.md` - milestones and the post-1.0 backlog
- `CHANGELOG.md` - changes to the app, the inbox, and the rules