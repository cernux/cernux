# Sourced by the scripts that mount the repository in a container (needs ROOT): sets RO_MOUNTS,
# given after the repository's own mount (-v "$ROOT:/work" "${RO_MOUNTS[@]}").
# What runs inside is code of many dependencies (build.rs, npm packages), so:
#  * .git, scripts/ and .cache/tools are read-only: it cannot plant git hooks, nor change the
#    scripts and programs that run on this computer;
#  * the GitHub token of the maintainer's gh (.cache/gh-token), when there is one, is not visible.
RO_MOUNTS=(-v "$ROOT/scripts:/work/scripts:ro")
if [ -e "$ROOT/.git" ]; then RO_MOUNTS+=(-v "$ROOT/.git:/work/.git:ro"); fi
if [ -d "$ROOT/.cache/tools" ]; then RO_MOUNTS+=(-v "$ROOT/.cache/tools:/work/.cache/tools:ro"); fi
if [ -e "$ROOT/.cache/gh-token" ]; then RO_MOUNTS+=(-v "/dev/null:/work/.cache/gh-token:ro"); fi
