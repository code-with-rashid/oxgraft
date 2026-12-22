# Billing service — operator’s guide

The service reads “billing.toml” at start‑up and again on SIGHUP.

## Retries

Set `retries` to 3 – the default – unless support asks otherwise.
A value of 0 turns retries off; don’t go above 10.

## Timeouts

Requests time out after 30 s — see “network” below.
