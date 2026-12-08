# 0001: TCP with TLS 1.3 as the transport

Status: accepted

## Context
Allay has tight binary size and memory budgets and must saturate a gigabit LAN.
QUIC offers multiplexing and connection migration but adds code size and CPU
cost in user space.

## Decision
Use TCP with TLS 1.3 (rustls), with one pipelined stream per session. Keep the
transport behind a trait.

## Consequences
Smaller and cheaper per byte. A network change breaks the connection, so resume
has to be reliable. QUIC can be added later behind the same trait.
