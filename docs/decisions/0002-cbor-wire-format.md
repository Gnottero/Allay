# 0002: CBOR for the wire format

Status: accepted

## Context
Peers will run different versions, so messages must be able to gain fields
without breaking older ones. The format should be compact and need no code
generation.

## Decision
Encode messages as CBOR with `minicbor`. Negotiate the major version with ALPN
and optional features with capability flags.

## Consequences
Field indices are permanent once released. Golden-byte tests guard against
accidental changes.
