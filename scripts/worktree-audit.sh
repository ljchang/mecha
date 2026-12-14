#!/usr/bin/env bash
# What each git worktree of this checkout holds, and which are safe to remove.
# Read-only: it prints a table and deletes nothing. A worktree with a built
# `target/` is tens of gigabytes, they pile up one per session, and the disk
# has filled from them; the question this answers is "which of these is
# finished", from git and GitHub rather than from memory.
#
# Usage: scripts/worktree-audit.sh [--base <ref>] [--no-size] [--no-pr] [repo]
#   --base     the ref "merged" is judged against (default origin/main;
#              `git fetch` first, or merged work reads as still ahead)
#   --no-size  skip `du`, which is the slow part on a full disk
#   --no-pr    skip the one `gh pr list` call (offline, or no gh login)
#
# Output is tab-separated, largest first (with --no-size, in no order):
#   bucket  size  ahead  dirty  untracked  ignored  age_days  pr  branch  path
#
# `ignored` counts gitignored paths that cannot be rebuilt: everything
# ignored except build output (REBUILT below). A local `mecha.toml`, a
# `.mecha/`, a `results/` are in no commit, and go with the worktree.
#
# The bucket is advice, never permission. Another session may be working in
# a worktree this calls `remove`; `ListAgents` and the owner say who is live.
#   keep     uncommitted tracked edits, files never added (untracked, or
#            ignored and not build output), a merge or rebase in flight, a
#            lock, an open pull request — or a worktree git could not read
#            (`keep:unknown`), which is not a clean one
#   remove   its pull request merged, or every commit is already in the base
#            and the branch has had a pull request
#   empty    no commit the base lacks and no pull request: just created, or
#            merged some way GitHub did not record. Look before removing
#   missing  git lists the worktree and its directory is gone;
#            `git worktree prune` forgets it
#   stale    commits the base lacks, no open pull request. `age_days` says
#            how long since the last commit; deleting only its `target/`
#            reclaims the space and loses nothing
set -u

base=origin/main
size=1
pr=1
while [ $# -gt 0 ]; do
	case "$1" in
	--base)
		[ $# -ge 2 ] || { echo "error: --base needs a ref" >&2; exit 2; }
		base=$2
		shift 2
		;;
	--no-size) size=0; shift ;;
	--no-pr) pr=0; shift ;;
	-h | --help) sed -n '2,/^set -u/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
	-*) echo "error: unknown option: $1" >&2; exit 2 ;;
	*) break ;;
	esac
done

repo=${1:-$(git rev-parse --show-toplevel 2>/dev/null)}
[ -n "$repo" ] || { echo "error: not in a git repository; pass its path" >&2; exit 1; }
cd "$repo" || exit 1
git rev-parse --verify --quiet "$base^{commit}" >/dev/null ||
	{ echo "error: no such base ref: $base" >&2; exit 1; }

# branch<TAB>STATE<TAB>number, newest pull request first, so the first match
# for a branch is its latest. An unreadable answer is said, not read as
# "no pull requests": every branch would then look abandoned. A branch
# whose pull request is older than the newest 5000 reads as having none,
# which can cost it `remove` and never grants it.
prs=
if [ "$pr" = 1 ]; then
	if ! prs=$(gh pr list --state all --limit 5000 \
		--json headRefName,state,number \
		--jq '.[] | [.headRefName, .state, .number] | @tsv' 2>/dev/null); then
		echo "warn: gh pr list failed; the pr column is unknown, and no bucket rests on it" >&2
		pr=0
	fi
fi

# Ignored paths a build puts back. Anything else ignored is somebody's.
REBUILT='(^|/)(target|target-musl|\.cargo-musl|\.venv|node_modules|__pycache__)/?$|^web/dist(-demo)?/$|^website/(build|\.docusaurus)/$'

now=$(date +%s)
main_wt=$(git worktree list --porcelain | awk '/^worktree /{print substr($0, 10); exit}')

audit_one() {
	local path=$1 branch=$2 locked=$3
	local ahead dirty untracked ignored last age gitdir state='' num='' prcol=- bucket sz=-
	local status unknown=0

	if [ ! -d "$path" ]; then
		printf 'missing\t-\t-\t-\t-\t-\t-\t-\t%s\t%s\n' "$branch" "$path"
		return
	fi
	ahead=$(git -C "$path" rev-list --count "$base..HEAD" 2>/dev/null) || { ahead='?'; unknown=1; }
	# One `git status`, its exit status and its warnings both read: a status
	# that failed, or that could not look inside a directory, has not shown
	# the worktree clean, and unknown must never land in `remove`.
	# `--ignored=matching` names an ignored directory once and does not
	# walk it, so `target/` costs one line.
	if status=$(git -C "$path" status --porcelain --ignored=matching 2>&1) &&
		! printf '%s\n' "$status" | grep -q '^warning: '; then
		dirty=$(printf '%s\n' "$status" | grep -vc -e '^??' -e '^!!' -e '^$')
		untracked=$(printf '%s\n' "$status" | grep -c '^??')
		ignored=$(printf '%s\n' "$status" | sed -n 's/^!! //p' | grep -Evc "$REBUILT")
	else
		dirty='?'
		untracked='?'
		ignored='?'
		unknown=1
	fi
	last=$(git -C "$path" log -1 --format=%ct 2>/dev/null) || last=
	if [ -n "$last" ]; then age=$(((now - last) / 86400)); else age='?'; fi
	gitdir=$(git -C "$path" rev-parse --absolute-git-dir 2>/dev/null)

	if [ "$pr" = 1 ] && [ "$branch" != "(detached)" ]; then
		IFS=$'\t' read -r _ state num < <(printf '%s\n' "$prs" | awk -F'\t' -v b="$branch" '$1 == b {print; exit}')
		[ -n "${state:-}" ] && prcol="$state#$num"
	fi
	[ "$pr" = 0 ] && prcol='?'

	if [ "$unknown" = 1 ]; then
		bucket=keep:unknown
	elif [ "$dirty" -gt 0 ]; then
		bucket=keep:uncommitted
	elif [ "$untracked" -gt 0 ]; then
		# Commits outlive a removed worktree, in the shared .git. Tracked
		# edits and files never added are the two things that do not.
		bucket=keep:untracked
	elif [ "$ignored" -gt 0 ]; then
		bucket=keep:ignored
	elif [ -e "$gitdir/MERGE_HEAD" ] || [ -d "$gitdir/rebase-merge" ] || [ -d "$gitdir/rebase-apply" ]; then
		bucket=keep:mid-merge
	elif [ "$locked" = 1 ]; then
		bucket=keep:locked
	elif [ "${state:-}" = OPEN ]; then
		bucket=keep:open-pr
	elif [ "${state:-}" = MERGED ]; then
		bucket=remove
	elif [ "$ahead" = 0 ] && [ -n "${state:-}" ]; then
		bucket=remove
	elif [ "$ahead" = 0 ]; then
		bucket=empty
	else
		bucket=stale
	fi

	if [ "$size" = 1 ]; then
		sz=$(du -sk "$path" 2>/dev/null | cut -f1)
		[ -n "$sz" ] || sz=-
	fi
	printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' \
		"$bucket" "$sz" "$ahead" "$dirty" "$untracked" "$ignored" "$age" "$prcol" "$branch" "$path"
}

rows=$(
	git worktree list --porcelain | awk '
		/^worktree /  { path = substr($0, 10); branch = "(detached)"; locked = 0 }
		/^branch /    { branch = substr($0, 8); sub("^refs/heads/", "", branch) }
		/^locked/     { locked = 1 }
		/^$/          { if (path != "") print path "\t" branch "\t" locked; path = "" }
		END           { if (path != "") print path "\t" branch "\t" locked }
	' | {
		while IFS=$'\t' read -r path branch locked; do
			[ "$path" = "$main_wt" ] && continue
			audit_one "$path" "$branch" "$locked" &
			# Eight at a time: `du` over a built tree is the cost, and the
			# disk is one device.
			while [ "$(jobs -rp | wc -l)" -ge 8 ]; do wait -n; done
		done
		wait
	}
)

printf 'bucket\tsize\tahead\tdirty\tuntracked\tignored\tage_days\tpr\tbranch\tpath\n'
[ -n "$rows" ] || exit 0
printf '%s\n' "$rows" | sort -t$'\t' -k2,2nr | awk -F'\t' -v OFS='\t' '
	$2 != "-" { $2 = sprintf("%.1fG", $2 / 1048576) }
	{ print }'
