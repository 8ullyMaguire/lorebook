# Guest access, trust levels and self-governance — lorebook

Status: **proposal**, from the owner's request of 2026-10-16. It records intent in this repo's own
terms; nothing here is implemented. The estate-wide standard (items GS-1…GS-5, every setting
configurable, defaults and firewalls) is:

    secondbrain/10-Projects/2026-10-16-guest-access-trust-and-self-governance.md

This file is the site-specific half: what exists here today, what this site adopts, and the
firewalls that differ from the standard because this site is not the same shape as the others.

Stack: Rust + Svelte UI (ui/).

## Where lorebook stands today (measured 2026-10-16)

- accounts exist; no role or trust columns
- no guest identity, no consent gate

## What this site adopts

- GS-3 now; GS-1/GS-2 when it has multi-user user-generated content; GS-4/GS-5 not applicable yet

## Config deltas (everything else is the standard's default)

- `consent.version`
- `consent.categories`

## Firewalls specific to this site

- Consent is the only item that applies to a library/reading tool with no community: ask, store, honour the refusal, and stop there. Adopting a jury here would be ceremony.

## Order of work

GS-3 only, for now. The standard's §9 explains the ordering: consent first, because the guest
identity *is* a cookie and the gate has to exist before the thing it gates; the fold second, because
offering guest access without it creates work to clean up later.

## If this is implemented

Every step needs a test that fails without it, and the numbers belong in this file when they
are real — the estate's rule is that a claim of done carries the command that proves it. The
two items in the standard that nothing in this repo has yet are the elastic trust rule (§4)
and the jury drawn from the eligible pool (§5): both are cheap to fake and therefore need a
test that would pass for the wrong reason to be written, and killed, on purpose.
