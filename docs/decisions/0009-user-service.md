# 0009: A systemd user service tied to the graphical session

Status: accepted

## Context
The service should start by itself and be able to use the clipboard and the
browser, which need the session's display. Those leave processes behind that
must outlive a restart of the service.

## Decision
A user unit wanted by, ordered after and part of `graphical-session.target`, by
which time a desktop has handed the display's variables to systemd. Under a
service (`INVOCATION_ID` is set) `wl-copy` and `xdg-open` are each started with
`systemd-run --user --scope`, outside the service's control group. Each scope is
given a fixed description: the default is the command line, which systemd logs.

`KillMode=process` would also have spared them, but they would stay counted as
part of the service, and systemd advises against it. The unit has no sandboxing,
which a browser started from it would inherit.

The service writes received text to its output, except when that output is the
journal.

## Consequences
Compositors that never reach `graphical-session.target` have to start the unit
themselves. Distributions without systemd can run `allay daemon` as before.
