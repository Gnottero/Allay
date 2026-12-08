# 0005: ring as the TLS crypto backend

Status: accepted for now, open to revision

## Context
rustls needs a crypto backend. `ring` is small, but rustls has deprecated it
for lacking post-quantum key exchange. Measured on x86_64 with the loopback
benchmark:

| | `ring` | `aws-lc-rs` |
|---|---|---|
| Release binary | 1.64 MB | 2.41 MB |
| Peak memory per process | 4.3 MB | 5.0 MB |
| Throughput | about 1.8 GB/s | about 1.6 GB/s |

Both are within the project targets. Android cross-compilation has not been
tried with either.

## Decision
Keep `ring`, as planned.

## Consequences
Someone recording traffic today could decrypt it with a future quantum
computer. Changing backend does not change the protocol, because TLS negotiates
the key exchange.
