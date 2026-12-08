# 0006: Pairing by comparing a code

Status: accepted

## Context
Two devices must learn each other's public keys over a network that may have an
attacker on it, with no certificate authority and, between computers, no camera
to scan a QR code.

## Decision
The devices connect with TLS and each person compares a six digit code. The code
covers both public keys, a value exported from the TLS session and a random
number from each side. The connecting side commits to its number before seeing
the other. Nothing is stored unless both people confirm, and no option skips the
question. Pairing has its own ALPN identifier and messages.

## Consequences
A man in the middle holds two sessions and sees two codes that it cannot steer,
so each attempt succeeds with a chance of one in a million. This relies on the
person actually comparing. QR pairing for Android comes with the app.
