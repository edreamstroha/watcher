use std::{
    collections::HashMap,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
};

use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use inotify::{EventMask, Inotify, WatchDescriptor, WatchMask};
use std::time::{Duration, Instant};

pub struct IgnoreRules {
    gitignore: Gitignore,
    defaults: GlobSet,
    root: PathBuf,
}

impl IgnoreRules {
    fn new(
        root: impl AsRef<Path>,
        ignore: Option<&str>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let root = root.as_ref().to_path_buf();

        let gitignore_path;
        if let Some(ignore) = ignore {
            gitignore_path = root.join(ignore);
        } else {
            gitignore_path = root.join(".gitignore");
        }

        let mut gitignore_builder = GitignoreBuilder::new(&root);

        if gitignore_path.exists() {
            gitignore_builder.add(&gitignore_path);
        }
        let gitignore = gitignore_builder.build()?;

        // some default ignores
        let mut defaults_builder = GlobSetBuilder::new();
        for pat in [
            "**/.*",
            "**/target/**",
            "**/node_modules/**",
            "**/dist/**",
            "**/build/**",
        ] {
            defaults_builder.add(Glob::new(pat)?);
        }
        let defaults = defaults_builder.build()?;

        Ok(Self {
            gitignore,
            defaults,
            root,
        })
    }

    fn should_ignore(&self, path: &Path, is_dir: bool) -> bool {
        let rel = path.strip_prefix(&self.root).unwrap_or(path);

        // ignoring git directories and files
        if rel == Path::new(".git") || rel.starts_with(".git") {
            return true;
        }

        if self.gitignore.matched(rel, is_dir).is_ignore() {
            return true;
        }

        self.defaults.is_match(rel)
    }
}

#[derive(Debug)]
struct PendingMove {
    wd: WatchDescriptor,
    child_path: std::path::PathBuf,
    at: Instant,
}

fn child_dirs(path: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut dirs = Vec::new();

    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            dirs.push(entry.path());
        }
    }

    Ok(dirs)
}

pub fn add_to_watch(
    inotify: &mut Inotify,
    ignore_rules: &IgnoreRules,
    watch_map: &mut HashMap<WatchDescriptor, PathBuf>,
    path: PathBuf,
) -> Result<(), Box<dyn std::error::Error>> {
    if !path.is_dir() {
        return Err("dir is not a directory".into());
    }

    if ignore_rules.should_ignore(&path, true) {
        return Ok(());
    }

    let wd = inotify
        .watches()
        .add(
            &path,
            WatchMask::CREATE
                | WatchMask::MOVED_TO
                | WatchMask::DELETE
                | WatchMask::MOVED_FROM
                | WatchMask::MODIFY
                | WatchMask::CLOSE_WRITE
                | WatchMask::ATTRIB
                | WatchMask::DELETE_SELF
                | WatchMask::MOVE_SELF,
        )
        .expect("failed to add to watch");
    watch_map.insert(wd, path.clone());

    for child in child_dirs(&path)? {
        add_to_watch(inotify, ignore_rules, watch_map, child)?;
    }

    Ok(())
}

fn remove_from_watch(
    inotify: &mut Inotify,
    wd: WatchDescriptor,
    watch_map: &mut HashMap<WatchDescriptor, PathBuf>,
) {
    inotify
        .watches()
        .remove(wd.clone())
        .expect("failed to remove from watch");
    watch_map.remove(&wd);
}

pub fn start_watcher(
    dir: &str,
    run: &str,
    ignore_file: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut inotify = Inotify::init().expect("error while initializing inotify");
    let ignore_rules = IgnoreRules::new(dir, ignore_file)?;

    let mut watch_map: HashMap<WatchDescriptor, PathBuf> = HashMap::new();
    let mut pending_moves: HashMap<u32, PendingMove> = HashMap::new();

    let move_ttl = Duration::from_millis(300);

    // signal for debouncer
    let (tx, rx) = mpsc::channel();
    spawn_debouncer(run.to_string(), dir.to_string(), rx);

    add_to_watch(
        &mut inotify,
        &ignore_rules,
        &mut watch_map,
        PathBuf::from(dir),
    )?;

    let mut buffer = [0; 1024];
    loop {
        let events = inotify
            .read_events_blocking(&mut buffer)
            .expect("Error while reading events");

        for event in events {
            // println!("{:?}", event);

            let wd = event.wd.clone();

            // skipping noisy files
            if should_ignore_event_name(event.name.as_deref()) {
                continue;
            }

            // change events
            let is_change = event.mask.intersects(
                EventMask::CREATE
                    | EventMask::MOVED_TO
                    | EventMask::DELETE
                    | EventMask::MOVED_FROM
                    | EventMask::MODIFY
                    | EventMask::CLOSE_WRITE
                    | EventMask::ATTRIB
                    | EventMask::DELETE_SELF
                    | EventMask::MOVE_SELF,
            );
            if is_change {
                // signal to debouncer
                let _ = tx.send(());
            }

            // statuses that need maintenance
            // new entries to the watch map
            if event
                .mask
                .intersects(EventMask::CREATE | EventMask::MOVED_TO)
            {
                if event.mask.contains(EventMask::ISDIR) {
                    if let Some(name) = event.name.as_ref() {
                        if let Some(base) = watch_map.get(&event.wd) {
                            let path = base.join(name);

                            // removing move to and move from pairs (cookies)
                            if event.mask.contains(EventMask::MOVED_TO) && event.cookie != 0 {
                                pending_moves.remove(&event.cookie);
                            }

                            let _ = add_to_watch(&mut inotify, &ignore_rules, &mut watch_map, path);
                        }
                    }
                }
            }

            // handle move from events (cookies)
            if event.mask.contains(EventMask::MOVED_FROM)
                && event.mask.contains(EventMask::ISDIR)
                && event.cookie != 0
            {
                if let Some(name) = event.name.as_ref() {
                    if let Some(parent) = watch_map.get(&wd) {
                        let child_path = parent.join(name);
                        if event.cookie != 0 {
                            pending_moves.insert(
                                event.cookie,
                                PendingMove {
                                    wd: wd.clone(),
                                    child_path,
                                    at: Instant::now(),
                                },
                            );
                        }
                    }
                }
            }

            // remove entries from the watch map
            if event.mask.contains(EventMask::DELETE) && event.mask.contains(EventMask::ISDIR) {
                if let Some(name) = event.name.as_ref() {
                    if let Some(parent) = watch_map.get(&wd) {
                        let child_path = parent.join(name);

                        // find the child's watch descriptor by path
                        if let Some((child_wd, _)) = watch_map
                            .iter()
                            .find(|(_, p)| **p == child_path)
                            .map(|(wd, p)| (wd.clone(), p.clone()))
                        {
                            remove_from_watch(&mut inotify, child_wd, &mut watch_map);
                        }
                    }
                }
            }

            if event
                .mask
                .intersects(EventMask::DELETE_SELF | EventMask::MOVE_SELF)
            {
                // watched directory itself is gone/moved
                remove_from_watch(&mut inotify, event.wd, &mut watch_map);
            }

            let now = Instant::now();
            let mut expired_cookies = Vec::new();

            for (cookie, pending) in &pending_moves {
                if now - pending.at >= move_ttl {
                    expired_cookies.push(*cookie);
                }
            }

            for cookie in expired_cookies {
                if let Some(pending) = pending_moves.remove(&cookie) {
                    if let Some((child_wd, _)) = watch_map
                        .iter()
                        .find(|(_, p)| **p == pending.child_path)
                        .map(|(w, p)| (w.clone(), p.clone()))
                    {
                        remove_from_watch(&mut inotify, child_wd, &mut watch_map);
                    }
                }
            }
        }
    }
}

fn spawn_debouncer(run: String, dir: String, rx: mpsc::Receiver<()>) {
    thread::spawn(move || {
        let debounce = Duration::from_millis(200);
        let mut dirty = false;
        let mut last_event = Instant::now();

        loop {
            // Wait briefly for a new event signal.
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(()) => {
                    dirty = true;
                    last_event = Instant::now();
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if dirty && last_event.elapsed() >= debounce {
                        dirty = false;

                        let status = Command::new("sh")
                            .arg("-c")
                            .arg(&run)
                            .current_dir(&dir)
                            .stdin(Stdio::inherit())
                            .stdout(Stdio::inherit())
                            .stderr(Stdio::inherit())
                            .status();

                        if let Err(e) = status {
                            eprintln!("failed to run command: {e}");
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });
}

fn is_temp_name(name: &OsStr) -> bool {
    let s = name.to_string_lossy();

    s == "4913"
        || s.starts_with(".#")
        || s.ends_with(".swp")
        || s.ends_with(".swo")
        || s.ends_with('~')
        || s.ends_with(".tmp")
        || s.ends_with(".temp")
}

fn should_ignore_event_name(name: Option<&OsStr>) -> bool {
    match name {
        Some(n) => is_temp_name(n),
        None => false,
    }
}
