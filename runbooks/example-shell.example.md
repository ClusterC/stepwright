---
state: lastNode, lastFileCount
---

EXAMPLE RUNBOOK (safe: shell reads only — no browser, no network, no side effects)

Steps:
1. Use the shell tool to run `node --version`.
2. Use the shell tool to list the file names in this folder (the folder holding `runbooks/`).
   Count them, including files in subfolders if listing them is easy.
3. Use the shell tool to report the free space on the drive this project sits on.
4. Report all three findings in one short paragraph.
5. In the result block's "state", set lastNode to the Node version string (for example
   "v22.17.0") and lastFileCount to the number of files you counted.
