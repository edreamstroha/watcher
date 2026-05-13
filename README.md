# watcher

Small recursive file watcher for Linux using `inotify`.  
When changes are detected, it runs a shell command with debounce.

## Features

- Recursively watches subdirectories.
- Adds/removes watches for created, moved, and deleted directories.
- Debounces bursty events before running the command.
- Supports `.gitignore`-based filtering.
- Ignores `.git` and common editor temp files (`4913`, `*.swp`, `*~`, etc.).
- Supports config file mode or CLI mode.

## Requirements

- Linux (uses `inotify`)
- Rust toolchain

## Build

```bash
cargo build --release
```

Binary path:

```bash
target/release/watcher
```

## Usage

CLI mode (when `.watcher.config` is not present):

```bash
watcher --run "echo changed"
watcher --dir . --run "pytest -q"
watcher --dir /path/to/project --run "make test" --ignore-file .gitignore
```

Flags:

- `-d, --dir`: directory to watch (defaults to current directory if omitted or `.`)
- `-r, --run`: command to run on changes
- `-i, --ignore-file`: ignore file path relative to `dir` (default `.gitignore`)

## Config File Mode

If `.watcher.config` exists in the current working directory, it is used instead of CLI values.

File name:

```text
.watcher.config
```

Format:

```env
DIR=.
RUN=echo changed
IGNORE_FILE=.gitignore
```

Rules:

- `RUN` is required when `.watcher.config` exists.
- If `.watcher.config` exists, CLI flags are ignored.

## Notes

- Commands are executed via `sh -c "<RUN>"`.
- Command output is inherited from the watcher process (`stdout`/`stderr` shown directly).
