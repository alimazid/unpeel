# Host-side watch that posts changed records to the Inbox

**Decision:** Not planned.

**Reason:** The store it was meant for (a claude.ai artifact database) has
no supported read for a script, so the watch would need a model in the loop
anyway. For script-readable sources the same behavior already exists: a
script Scheduled Task that diffs its own output and calls
`unpeel report --to super_agent`, and #96's check command for starting an
agent only when there is work.

**Prior requests:**
- #95
