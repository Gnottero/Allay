#!/bin/sh
# "Send with Allay" under Scripts in the context menu of GNOME Files.
PATH="$HOME/.local/bin:$PATH"
# Outside local folders (Recent, Trash, network places) the names given are not
# files here, and could match others.
[ -n "$NAUTILUS_SCRIPT_SELECTED_FILE_PATHS" ] || set --
exec allay send --pick -- "$@"
