# 0008: A history without message contents

Status: accepted

## Context
The service and the `send` and `receive` commands should all remember what was
transferred, without a database. Text sent between one's own devices is often a
password, a one-time code or a private link.

## Decision
One JSON object per line, appended under a file lock to `history` in the state
folder, readable by its owner only. Writer and reader are written by hand and
cover only what we write. For text, only the size is recorded. The receiver
records nothing it refused, so unpaired devices cannot write to its disk. At
1 MiB the file is renamed to `history.1`, replacing the previous one.

## Consequences
No new dependency. A link received earlier cannot be recovered from the history.
Entries older than about 1 to 2 MiB of history are lost. A transfer cut short
by stopping Allay itself is not recorded.
