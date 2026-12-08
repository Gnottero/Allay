# 0005: aws-lc-rs as the TLS crypto backend

Status: accepted

## Context
rustls needs a crypto backend. The plan named `ring` for its size, but rustls
has deprecated it for lacking post-quantum key exchange. Measured on x86_64
with the loopback benchmark:

| | `ring` | `aws-lc-rs` |
|---|---|---|
| Release binary | 1.64 MB | 2.42 MB |
| Peak memory per process | 4.3 MB | 5.1 MB |
| Throughput | about 1.8 GB/s | about 1.6 GB/s |

## Decision
Use `aws-lc-rs` and prefer the hybrid key exchange X25519MLKEM768.

## Consequences
Traffic recorded today stays private even against a future quantum computer.
Both costs are within the project targets. Building needs a C compiler. Android
cross-compilation is untested and must be checked at the start of M4.
