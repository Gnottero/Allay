# Allay protocol, version 1

Status: unreleased, may still change without notice.

## Transport

TCP, by default on port 47657, secured with TLS 1.3. The ALPN identifier is
`allay/1`. The receiver presents a self-signed certificate; the sender accepts
it only if the SHA-256 hash of its public key (SubjectPublicKeyInfo) matches
the expected fingerprint. One connection carries one transfer.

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
| 0 | Offer | sender | sender name, file count, folder count, total bytes, all top-level names |
| 1 | Accept | receiver | |
| 2 | Decline | receiver | reason |
| 3 | Dir | sender | path |
| 4 | File | sender | path, size, modification time (optional) |
| 5 | FileEnd | sender | BLAKE3 hash of the contents |
| 6 | Done | sender | |
| 7 | Complete | receiver | |
| 8 | Failed | receiver | reason |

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

## Paths

Paths are UTF-8, relative, with `/` separators. A receiver rejects empty, `.`
and `..` components, control characters, names over 255 bytes, paths over 4096
bytes and more than 64 components. Symbolic links are not transferred.
