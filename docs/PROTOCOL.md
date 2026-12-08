# Allay protocol, version 1

Status: unreleased, may still change without notice.

## Transport

TCP, by default on port 47657, secured with TLS 1.3. **Both ends present a
self-signed certificate** and prove they hold its key. No certificate authority
is involved. A device is identified by its fingerprint, the SHA-256 hash of its
public key (SubjectPublicKeyInfo). What a fingerprint is trusted for is decided
by each side:

- A sender continues only if the receiver is paired, or has the fingerprint the
  user supplied.
- A receiver accepts a paired sender without asking. Others are refused, unless
  it was made visible, and then a person decides.

The ALPN identifier names the protocol: `allay/1` for transfers and
`allay-pair/1` for pairing. A connection carries one of either.

## Frames

| Bytes | Meaning |
|---|---|
| 1 | Kind: `0` control, `1` data |
| 4 | Payload length, big-endian |
| n | Payload |

Control payloads are at most 64 KiB, data payloads at most 256 KiB.

## Messages

Control payloads are CBOR, encoded by `minicbor`: an array of the variant
number and an array of its fields.

| # | Message | From | Fields |
|---|---|---|---|
| 0 | Offer | sender | sender name, file count, folder count, total bytes, all top-level names, sender addresses (optional), transfer id (optional) |
| 1 | Accept | receiver | receiver addresses (optional), resume point (optional) |
| 2 | Decline | receiver | reason |
| 3 | Dir | sender | path |
| 4 | File | sender | path, size, modification time (optional), offset (optional) |
| 5 | FileEnd | sender | BLAKE3 hash of the contents |
| 6 | Done | sender | |
| 7 | Complete | receiver | |
| 8 | Failed | receiver | reason |
| 9 | Text | sender | sender name, text of at most 32 KiB |

`Offer` is nested: its single field is the array of the values listed.

## Transfer

```
sender                      receiver
  Offer            ->
                   <-       Accept | Decline
  Dir              ->
  File             ->
  data ...         ->
  FileEnd          ->
  ...
  Done             ->
                   <-       Complete
```

Items are sent without waiting for replies, so small files cost no round trips.
The receiver may send `Failed` at any moment after `Accept`.

The names in the offer are what the user approves. Every path in `Dir` and
`File` must start with one of them, or the receiver abandons the transfer.

## Text

A connection may carry `Text` instead of an offer. The receiver answers
`Complete` once it has taken it, or `Decline`. The same trust rules apply.

## Resuming

The transfer id is chosen by the sender and must change when the list of items,
their sizes or their modification times change. Allay uses BLAKE3 in key
derivation mode, context `allay 1 transfer id`, over every item in the order
sent.

A receiver that kept part of an interrupted transfer with the same id from the
same sender puts a resume point in `Accept`: the number of items it already has,
and the length and BLAKE3 hash of what it has of the next one. The sender omits
those items. If its file still begins with the same bytes, it sends `File` with
`offset` set to that length and only the rest of the contents; otherwise it
sends the whole file. `FileEnd` always hashes the whole file.

Allay keeps partial transfers only from paired devices, for 7 days.

## Paths

Paths are UTF-8, relative, with `/` separators. A receiver rejects empty, `.`
and `..` components, control characters, names over 255 bytes, paths over 4096
bytes and more than 64 components. Symbolic links are not transferred.

## Pairing

Frames as above, control kind only, with a separate set of messages. A is the
device that connected, B the one that accepted.

| # | Message | From | Fields |
|---|---|---|---|
| 0 | Commit | A | H(Na) |
| 1 | Nonce | B | Nb |
| 2 | Reveal | A | Na |
| 3 | Confirm | both | whether the person saw matching codes |
| 4 | Details | both | device name, a discovery key made for this pairing, addresses (optional) |

B aborts if Na does not match the commitment. Both then show the code and send
`Confirm`. `Details` is sent only by a side that has received a positive
`Confirm`, and a device is remembered only once the peer's `Details` arrive.

All hashes are BLAKE3 in key derivation mode:

- H(Na): context `allay 1 pairing commitment`, input Na.
- Code: context `allay 1 pairing code`, input `E || fpA || fpB || Na || Nb`.
  The first 8 bytes, as a big-endian integer, modulo 1,000,000.

E is 32 bytes of TLS exporter output with label `EXPORTER-allay-pairing` and no
context. Na and Nb are 32 random bytes.

## Addresses

Paired devices tell each other where they can be reached, as literal
`ip:port` strings, in `Details`, `Offer` and `Accept`. They are never sent to
unpaired devices, and receivers of them keep at most 8 well formed ones. A
sender tries every address it knows at once and accepts only the expected
fingerprint, so a wrong or hostile address cannot redirect a transfer.

## Discovery

A receiving device registers the mDNS service `_allay._tcp.local.` under a
random instance name, with these TXT entries:

| Key | Value |
|---|---|
| `n` | random nonce, 32 hex digits, new on every start |
| `t0` to `t3` | tags, 16 hex digits each, concatenated, 15 per entry |
| `name`, `fp` | device name and fingerprint, only while visible |

There is one tag per paired device: the first 16 hex digits of keyed BLAKE3,
with the discovery key made for that pairing as key and the ASCII nonce as
input. A listener holding the key recognises the device; others see random
values, though the number of tags reveals roughly how many devices it is paired
with. Nothing announced is authenticated.
