#!/bin/sh
# The browser `grok login --oauth` opens (BROWSER=<this file>): fetches the
# authorize URL from the recorder, which redirects to the client's loopback
# callback with a synthetic code, and follows that one redirect. Never a real
# browser, so the authorize URL never reaches auth.x.ai. Procedure: README.md.
exec curl -sS -o /dev/null --max-redirs 1 -L "$1"
