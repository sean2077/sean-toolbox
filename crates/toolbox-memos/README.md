# toolbox-memos

Local storage, search (with Chinese pinyin & frecency ranking), dynamic template
expansion, lightweight syntax highlighting, ZIP/JSON backup, and GitHub private
repository synchronization for Sean Toolbox's memo quick-paste feature.

## Layout

Under the configured memo root directory:

- `repo/` — Git-synchronized working tree:
  - `meta.json` — storage schema version
  - `items/<uuid>.json` — one JSON file per synced memo item (or purged tombstone)
  - `images/<sha256>.png` — content-addressed lossless PNG images
- `local/` — machine-local state excluded from Git:
  - `usage.json` — local frecency counters (`use_count`, `last_used_at`)
  - `local_items/<uuid>.json` — `local_only` memos never pushed to Git
  - `local_images/<sha256>.png` — images referenced only by `local_only` memos
  - `sync_state.json` — last sync timestamp, pending-push flag, last error
  - `memos.lock` — exclusive single-writer file lock
