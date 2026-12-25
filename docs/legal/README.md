# Legal drafts

Drafts of the hosted service's privacy policy (`privacy.md`) and terms of
service (`terms.md`), written 2026-11-12 from this repository's code and docs
and from `dispatch-core`'s spec and key design. **Neither is in force.** Both
need Wyat's decisions below and a lawyer's review before they are published.

On 2026-12-25 `terms.md` got proposed wording for its open items, marked
**Proposed** below. A proposal is not a decision. `privacy.md` is unchanged,
and its items are still open.

The operator is Riffle Works LLC, a Michigan limited liability company
(formed 2026-12-20). Placeholders in square brackets (`[ADDRESS]`,
`[CONTACT EMAIL]`, `[EFFECTIVE DATE]`, `[GOVERNING LAW]`, and so on) are left
for those decisions.

## Every "Decide:" item

### Both documents

1. The address, contact email and effective date (the entity is decided:
   Riffle Works LLC). **Proposed in the terms:** hello@dispatch.foo. The
   address and the date are still open.
2. Minimum age (commonly 13, or 16 in parts of the EU), and whether the service
   is for business use only. **Proposed in the terms:** 18, for work or
   business.
3. How we notify users of changes, and how much notice. We keep no email
   address, so today the channels are the team page and what a core shows
   from the server. **Proposed in the terms:** the team page, and email to
   paying teams, at least 30 days before a change that reduces rights.

### Privacy policy

4. Whether the desktop app, the dispatch.foo website or the marketing site need
   their own policy or a section here (crash reports, update checks,
   analytics).
5. Whether Linear's `read` scope (used once for the viewer's id and name, then
   revoked) is the narrowest available and described accurately.
6. What Railway's edge logs (IP addresses, request details) and for how long.
7. How long the service's own request logs are kept.
8. Whether and how often the hosted service is backed up, where, and for how
   long; a deleted team survives in earlier backups until they expire.
9. Whether to sweep, after a set time, the records that today live for the
   life of the team: connection facts, signed-out device records, used
   invites, expired web sessions and expired sign-in codes. **Built for
   expired sessions and codes** (an hourly sweep deletes expired web sessions
   and expired device sign-in codes, `src/sweep.rs`); the rest still to
   decide.
10. How long a paused, unpaid team's sealed data is kept before deletion
    (today: forever).
11. Whether the subprocessor list (Railway, Stripe, GitHub, Linear) is
    complete (DNS, support email, error monitoring), and which region Railway
    hosts the data in.
12. How we answer legal requests for data, and whether we tell affected users.
13. Whether to keep the sale-or-merger clause and its wording.
14. Self-service gaps. **Built:** a member leaves a team on their own (its
    seat released as when an admin removes them), deletes their account, and
    downloads their own account data as JSON, on the website and through the
    API with a device token (`/api/team/leave`, `/api/account/delete`,
    `/api/account/export`). Leaving or deleting is refused while the person is
    a team's only admin; an admin can now make another member an admin.
    Deleting an account signs out its devices (each keeps only its id and
    team, so its row number is never reused), and deletes its web sessions, sign-in codes,
    sign-in methods and account row, and **frees its handle and provider
    ids**: anyone may take the handle, and the same GitHub or Linear account
    signs up afresh as a new account. Invites and teams that named the person
    keep their row but name `deleted`. Facts already on a team's line (which
    name the person's account id) stay with the team, like the rest of its
    line (item 9).
15. Whether deleting a team should also cancel its Stripe subscription.
    **Built:** deleting a team cancels a live subscription at Stripe at once
    (no proration or refund, see item 21), before anything is deleted; if
    Stripe refuses, nothing is deleted and the admin can try again. Also in
    the terms.
16. Which legal rights to list (GDPR / UK GDPR, California), legal bases for
    processing, supervisory-authority wording, and whether an EU or UK
    representative is needed.
17. Whether to describe the encryption before the key design's outside review
    (`dispatch-core` `docs/decisions/keys.md`), and how to report security
    issues.

### Terms of service

18. How people accept the terms. **Built:** the sign-in page says "By
    signing in you accept the terms of service and the privacy policy", linking
    `/terms` and `/privacy`, which serve these two files as written. Decide
    whether that is enough (versus a checkbox) once the drafts are final.
19. Price per seat, currency, billing period, and sales tax or VAT.
    **Proposed:** $15 a member a month in US dollars, $10 for 12 months for
    the first five teams, tax added where the law requires it.
20. Free seats (`DISPATCH_FREE_SEATS`, default 0) and whether there is a free
    trial. **Proposed:** free up to 3 members, every member paid for from 4,
    no trial. **Built:** a team within the free size is not offered Checkout,
    and a subscribed team that drops to it is charged for no seats.
    `DISPATCH_FREE_SEATS` must be set to 3 for this to match.
21. Refunds, including prorated seats and a team deleted mid-period.
    **Proposed:** the first payment in full if asked within 14 days, then no
    refund for part of a month.
22. How long a paused team's data is kept (same as 10). **Proposed:** nothing
    is deleted for not paying, as today.
23. Additional prohibited uses (malware, sanctions) and an abuse-report
    process. **Proposed:** both named, reports to hello@dispatch.foo.
24. What we may do with a team or account that breaks the terms, given that we
    cannot inspect content. **Proposed:** suspend it.
25. Confirm `dispatch-core`'s license (Apache-2.0 in its repository) and
    whether the desktop app needs its own terms.
26. Any uptime, backup or support commitment, for example for paying teams or a
    dedicated instance. **Proposed:** none.
27. Notice before shutting the service down, with export kept available.
    **Proposed:** 60 days.
28. The liability cap (the `[12]` months and `[AMOUNT]`), a customer
    indemnity, and how consumer law limits these clauses. **Proposed:** the
    greater of 12 months' payments and $100, no indemnity.
29. The notice and export window before ending a team's access, and what
    happens to its data afterwards. **Proposed:** 30 days to export where we
    can, then deletion.
30. Governing law, venue, arbitration and a class action waiver.
    **Proposed:** Michigan law and courts, no arbitration clause or waiver.

## Facts the drafts rely on

Checked in the code on 2026-11-12. If any changes, the drafts must change too.

- Sign-in: GitHub `read:user`, Linear `read` (PKCE, token revoked at once);
  only the provider's id, login and name are kept (`src/auth/`). No email.
- Secrets (web sessions, invites, device codes and tokens) are stored as
  SHA-256 hashes (`src/accounts/mod.rs`). Web sessions last 30 days, membership
  invites 7 days, device codes 15 minutes.
- Run logs are deleted after 30 days by an hourly sweep
  (`src/home/runlog.rs`, `src/sweep.rs`). The same sweep deletes expired web
  sessions and expired device sign-in codes. Nothing else expires on its own.
- Silence is two minutes without a message (`src/home/presence.rs`);
  connected, silent, removed, revoked and lead facts are written in the clear
  to `line.db` and kept for the life of the team.
- Billing keeps Stripe's customer, subscription and item ids, paid seats and
  status (`src/billing/`). Grace is 14 days; paused teams can read, export and
  change the device list; nothing is deleted for not paying.
- The log (`src/log.rs`) holds only server-chosen words, ids and numbers: no
  params, sealed values, tokens, cookies, queries, invite-link secrets or IP
  addresses. Per-IP rate-limit counts live in memory only (`src/http/limits.rs`).
- Team export is admin-only and sealed; team delete cancels a live Stripe
  subscription, then removes the team's accounts rows and its directory
  (`src/web/team_exit.rs`, `src/app.rs`). A person's own export holds their
  account rows and the line's facts about their devices, never a secret or
  sealed content; deleting an account removes its rows
  (`src/accounts/self_service.rs`, `src/self_service.rs`). `accounts.db` and
  each `team.db` overwrite deleted rows (`secure_delete`).
- The server is Elastic-2.0 (`LICENSE`).
