# Terms of service for the hosted Dispatch team server

> **Draft for review.** Written from the server's code and design documents on
> 2026-11-12 for Wyat and a lawyer to review, with proposed wording added on
> 2026-12-25. It is not legal advice and is not in force. The address and the
> effective date are still blank; `docs/legal/README.md` lists every choice
> and which ones are only proposed.

- **Provider:** Riffle Works LLC, a Michigan limited liability company,
  [ADDRESS] ("we", "us").
- **Effective date:** [EFFECTIVE DATE]
- **Contact:** hello@dispatch.foo

Dispatch and team.dispatch.foo are operated by Riffle Works LLC, a Michigan
limited liability company. "We", "us" and "our" mean Riffle Works LLC.

These terms are an agreement between you and us for the hosted Dispatch team
server at team.dispatch.foo (the "service"). If you use the service for an
organization, you accept them for that organization and confirm you may do so.
Our privacy policy, at team.dispatch.foo/privacy, says what we collect and
what we cannot see.

The sign-in page links these terms and the privacy policy and says that
signing in accepts them.

## 1. The service

The service is a team's always-on home for Dispatch. It:

- signs people in, and lets them make teams, invite members and sign in
  devices;
- stores what the team's devices share and passes it between them, in order;
- notes when a device connects and goes quiet, so its work can be handed on;
- counts seats and takes payment.

It does not run agents. Your agents run on your own machines, with your own
accounts and subscriptions with model providers such as Anthropic or OpenAI.
Those providers' terms apply to that use, and you pay them directly.

Everything your team shares is sealed on your devices with a key we never
have. We cannot read it, search it, or recover it for you.

## 2. Accounts and devices

- You sign in with a Linear account, or another sign-in we offer. You must
  keep that account secure; anyone who controls it can use the service as you.
- Your handle comes from that account the first time you sign in. Handles are
  not reused for anyone else.
- Each device you sign in to a team gets its own token. Keep the token file
  private. You and your team's admins can sign out any device from the team's
  page, which cuts it off at once.
- You are responsible for what happens under your account and your devices.
- You must be at least 18 to use the service, and use it for work or business.

## 3. Teams, seats and billing

- **Roles.** A team has admins and members, and always keeps at least one
  admin. Admins invite and remove members, make other members admins, sign
  out devices, export the team, delete it and manage payment. Any member may
  leave a team on their own, unless they are its only admin.
- **Seats.** Each member of a team is a seat. A team pays per seat through a
  Stripe subscription. When members join or leave, the subscription's seat
  count follows, and the prorated charge or credit goes on the next invoice.
  A team of up to 3 members is free. A team of 4 or more pays for every
  member. A subscribed team that drops to 3 or fewer stops paying: its
  subscription stays at zero seats, and the unused part of the month is
  credited to its later invoices. If it grows past 3 again, it is charged for
  every member from that day.
- **Price.** $15 a member a month, in US dollars, charged monthly in advance.
  The first five teams to subscribe pay $10 a member a month for 12 months
  from their first payment, then the standard price. Prices do not include
  sales tax or VAT. Where the law requires us to collect it, we add it to
  your invoice. We give at least 30 days' notice before raising the price
  you pay.
- **Payment.** Stripe takes payment and holds your payment details under its
  own terms. Admins manage payment through Stripe's billing portal.
- **Notice, then a pause, never deletion.** If a team has more members than
  seats, if a payment fails, or if a new team has more members than its free
  seats and no subscription, we tell the team on its page at team.dispatch.foo
  and, if it has a billing email with us, by email. After 14 days the team is
  paused: its devices can still read, export, and sign devices in and out, but
  cannot add new content (new projects, changes, snapshots, run logs or device
  invites) until the team pays or drops to the seats it has. Nothing is
  deleted because a team has not paid.
- **Cancelling.** An admin can cancel the subscription in Stripe's billing
  portal at any time. The team keeps its paid seats until the end of the
  month it has paid for, and is then treated as above.
- **Refunds.** If you ask within 14 days of your team's first payment, we
  refund that payment in full. After that we do not refund part of a month,
  including when members leave or a team is deleted, unless we charged you by
  mistake or the law requires it.
- **Deleting a team** cancels its subscription at once. If the subscription
  cannot be cancelled, the team is not deleted and the admin can try again.

## 4. Acceptable use

Do not use the service to:

- break the law, or store or pass on content you have no right to;
- get into accounts, teams or devices that are not yours, or test the
  service's security without our written permission;
- send more than the service's limits allow, or try to get around them (for
  example, a device may send at most 50 messages a second and one message may
  be at most 8 MiB);
- disrupt the service or other teams;
- spread malware, or use the service where US sanctions forbid it;
- resell the hosted service to others.

Because we cannot read team content, we cannot check it. You are responsible
for what your team stores. Report abuse to hello@dispatch.foo. We may suspend
a team or account that we have good reason to believe breaks these terms.

## 5. Your content

What your team shares through the service is yours. You give us only the right
to store it, copy it as needed to run and back up the service, and send it to
your team's devices. We cannot read it, because it is sealed with a key only
your devices hold.

This means:

- if your team loses every device and its recovery phrase, nobody, including
  us, can recover the team's content;
- a person removed from a team keeps whatever their devices already had;
- we cannot take content down by reading it; we can only act on what we can
  see, such as accounts and teams.

Account, team, device and billing data are described in the privacy policy.

## 6. Export and self-hosting

A team admin can export the team's sealed data at any time, including while the
team is paused, and import it into another Dispatch server.

The server software is source-available under the Elastic License 2.0. You may
run it for your own team, at any size, without paying us and without a license
key. Under that license you may not offer it to others as a hosted or managed
service, and you may not remove its licensing notices. A server you run
yourself is not covered by these terms or by any promise in them; the Elastic
License 2.0 applies to the software.

The `dispatch-core` program on your devices is under its own license (Apache
License 2.0 today), not these terms.

## 7. Availability and no warranty

We try to keep the service running but do not promise that it will be
available, fast or free of errors. It is a single point of coordination for
your team: while it is down, devices cannot take claims or hand work to each
other, though they keep working and queue what they send. We may change or
stop parts of the service. If we shut the service down, we give at least 60
days' notice and keep export available until then. We answer questions by
email and do not promise a response time.

THE SERVICE IS PROVIDED "AS IS" AND "AS AVAILABLE", WITHOUT WARRANTIES OF ANY
KIND, WHETHER EXPRESS OR IMPLIED, INCLUDING MERCHANTABILITY, FITNESS FOR A
PARTICULAR PURPOSE AND NON-INFRINGEMENT, TO THE EXTENT THE LAW ALLOWS.

## 8. Limits of liability

TO THE EXTENT THE LAW ALLOWS, WE ARE NOT LIABLE FOR ANY INDIRECT, INCIDENTAL,
SPECIAL, CONSEQUENTIAL OR PUNITIVE DAMAGES, OR FOR LOST PROFITS, DATA OR
GOODWILL. OUR TOTAL LIABILITY FOR ANY CLAIM ABOUT THE SERVICE IS LIMITED TO
THE GREATER OF WHAT YOUR TEAM PAID US IN THE 12 MONTHS BEFORE THE CLAIM AND
$100.

We are not responsible for what your agents do on your machines, for your use
of model providers, or for data lost because keys or recovery phrases were
lost.

## 9. Termination

- You may stop using the service at any time. An admin may delete a team from
  its page, which deletes everything the team stored on the service and
  cancels its subscription. You may delete your own account from the
  website, unless you are a team's only admin.
- We may suspend or end your access if you break these terms, if the law
  requires it, or if your use puts the service or other teams at risk. Where
  we can, we will tell you first and give the team 30 days to export. We
  delete the team's data after that.
- Sections 5, 8 and 10 survive termination.

## 10. Governing law and disputes

These terms are governed by the laws of the State of Michigan. Disputes go to
the state and federal courts located in Michigan.

## 11. Changes to these terms

We may change these terms. We will post the new version with a new effective
date and, at least 30 days before a change that reduces your rights takes
effect, tell teams on their team page and paying teams by email. If you keep
using the service after that, the new terms apply.

## 12. Contact

Riffle Works LLC, [ADDRESS], hello@dispatch.foo.
