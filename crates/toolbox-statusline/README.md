# toolbox-statusline

Standalone cross-platform status line renderer (`sean-toolbox-statusline`) for
Claude Code and Antigravity CLI (`agy`).

## Design

- **Zero host/UI coupling**: does not link Slint, SQLite, or IPC and does not
  require `sean-toolbox` to be running.
- **Fail-silent**: never writes errors to stderr and always exits with code `0`.
- **Bounded git status with atomic v2 cache**: reads cached git branch and dirty
  count from `${CLAUDE_CONFIG_DIR:-~/.claude}/state/statusline/git/<fnv1a>`,
  falls back directly to `.git/HEAD` (including linked worktree `gitdir:` files)
  when the cache file is transiently locked or cold scans time out, and spawns a
  detached single-flight `--refresh-git` worker on cache expiry.
- **Live WezTerm user-var sync**: publishes `agent.model`, `agent.model_id`,
  `agent.effort`, and rebuilt `agent.restore_argv` in a detached `--sync-wezterm`
  worker when running inside an owned WezTerm pane.

## Modes

- `sean-toolbox-statusline`: read Claude Code JSON payload from stdin.
- `sean-toolbox-statusline --agy`: read Antigravity CLI (`agy`) JSON payload from stdin.
- `sean-toolbox-statusline --refresh-git <cwd> <cache_path> <lock_dir>`: internal background git refresh worker.
- `sean-toolbox-statusline --sync-wezterm <mode> <config_dir> <pane> <session_id> <model_display> <model_id> <effort>`: internal background WezTerm sync worker.
