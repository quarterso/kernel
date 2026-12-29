#!/bin/bash
# repos.sh FOLDER: makes a folder of small repositories as one has them after some weeks with agents, for pictures of
# `kernel --repos FOLDER`: one ahead, one behind, one never pushed, one on no branch, and two worktrees beside their
# repository. Local Git only, with a bare repository as the remote. The names are made up.
set -euo pipefail
top=${1:?FOLDER}
[ ! -e "$top" ] || { echo "repos.sh: $top is there already; it makes a new folder only" >&2; exit 64; }
g() { git -c user.name=Demo -c user.email=demo@example.com -c commit.gpgsign=false -c init.defaultBranch=main "$@"; }
c() { echo "$2" > "$1/$2.ts"; g -C "$1" add -A; g -C "$1" commit -q -m "$3"; }
mkdir -p "$top/remotes" "$top/work"
for r in engine site bench; do g init -q --bare "$top/remotes/$r.git"; done
w=$top/work
g clone -q "$top/remotes/engine.git" "$w/engine" 2>/dev/null
c "$w/engine" cost "Add the cost cap"; g -C "$w/engine" push -q -u origin main
g clone -q "$top/remotes/engine.git" "$w/engine-old" 2>/dev/null
c "$w/engine" probe "Probe for the auth gap"; g -C "$w/engine" push -q
g -C "$w/engine-old" fetch -q
c "$w/engine" retry "Retry once on a timeout"
g -C "$w/engine" worktree add -q -b fix/cost-cap "$w/wt-fix-cost-cap"
c "$w/wt-fix-cost-cap" cap "Raise the cap to 50"
g -C "$w/engine" worktree add -q -b agent/flaky-test "$w/wt-flaky-test"
g clone -q "$top/remotes/site.git" "$w/site" 2>/dev/null
c "$w/site" index "First page"; g -C "$w/site" push -q -u origin main
g -C "$w/site" switch -q -c site/redesign
c "$w/site" hero "New hero"; c "$w/site" pricing "Pricing table"
echo "draft" > "$w/site/notes.md"
g clone -q "$top/remotes/bench.git" "$w/bench" 2>/dev/null
c "$w/bench" run "Runner"; g -C "$w/bench" push -q -u origin main
g -C "$w/bench" checkout -q --detach HEAD
mkdir -p "$w/plans"; g init -q "$w/plans"; c "$w/plans" q1 "Plan"
echo "made $w"
