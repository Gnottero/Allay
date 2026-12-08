# 0003: Use an existing VPN for long distance

Status: accepted

## Context
Reaching a device over the internet needs NAT traversal and usually relay
servers. Tools such as Tailscale and WireGuard already solve this.

## Decision
Allay connects to saved addresses, including VPN ones. It ships no relay, NAT
traversal or VPN of its own.

## Consequences
Much less code and no infrastructure to run. Long-distance transfer requires
the user to set up a VPN.
