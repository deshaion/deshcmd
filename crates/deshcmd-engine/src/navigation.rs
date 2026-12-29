use super::*;
use crate::read_pool::{Cancellation, ReadPool};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    tab: u64,
    revision: u64,
    independent: bool,
}

pub(super) struct Navigation {
    pool: ReadPool<Key, (Intent, io::Result<Option<Destination>>)>,
}

impl Navigation {
    pub(super) fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            pool: ReadPool::new(2, 8, wake),
        }
    }
}

enum Destination {
    Path(Location),
    History(usize),
    Reveal {
        location: Location,
        path: PathBuf,
        hidden: bool,
        preview: bool,
    },
}

struct Intent {
    lock: TabLock,
    focus: Option<u64>,
    open_tab: bool,
    background: bool,
    path: PathBuf,
    peer: Option<Peer>,
    quiet: bool,
    startup: bool,
}

struct Peer {
    tab: u64,
    revision: u64,
    path: Option<PathBuf>,
}

fn validate_directory(path: &Path, cancel: &Cancellation) -> io::Result<Option<Location>> {
    cancel.check()?;
    if path.is_dir() {
        cancel.check()?;
        return path
            .canonicalize()
            .map(|path| Some(Location::Directory(path)));
    }
    Ok(None)
}

fn validate_path(path: &Path, cancel: &Cancellation) -> io::Result<Location> {
    if let Some(location) = validate_directory(path, cancel)? {
        return Ok(location);
    }
    for file in path.ancestors() {
        cancel.check()?;
        if !is_archive(file) || !file.is_file() {
            continue;
        }
        let folder = path.strip_prefix(file).map_err(io::Error::other)?;
        if folder
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
        {
            return Err(io::Error::other("Invalid archive folder"));
        }
        return Ok(Location::Archive {
            file: file.into(),
            folder: folder.into(),
        });
    }
    Err(io::Error::other(format!(
        "{} is unavailable or is not a directory",
        crate::path_label(path)
    )))
}

fn resolve_reveal(
    location: Location,
    target: &Path,
    archive_member: bool,
    preview: bool,
    cancel: &Cancellation,
) -> io::Result<Option<Destination>> {
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::other("No target filename"))?;
    let selection = location.display_path().join(name);
    let hidden = if archive_member {
        name.to_string_lossy().starts_with('.')
    } else {
        listing::Entry::from_path(selection.clone(), &HashMap::new(), cancel)?.hidden
    };
    Ok(Some(Destination::Reveal {
        location,
        path: selection,
        hidden,
        preview,
    }))
}

fn resolve_path(base: &Path, home: &Path, path: &Path) -> PathBuf {
    if path == Path::new("~") {
        home.to_owned()
    } else if let Ok(suffix) = path.strip_prefix("~/") {
        home.join(suffix)
    } else {
        base.join(path)
    }
}

/// Complete the last component of a local directory path, keeping its typed
/// parent and appending a separator so the next component can be entered.
pub fn complete_directory_path(
    base: &Path,
    home: &Path,
    input: &str,
    cancel: &Cancellation,
) -> io::Result<Vec<String>> {
    const LIMIT: usize = 8;
    let input = input.trim_start();
    if input.is_empty() {
        return Ok(Vec::new());
    }
    let split = input.rfind(std::path::is_separator).map_or(0, |i| i + 1);
    let (parent, prefix) = input.split_at(split);
    let separator = parent
        .chars()
        .next_back()
        .unwrap_or(std::path::MAIN_SEPARATOR);
    let directory = resolve_path(base, home, Path::new(parent));
    let folded_prefix = cfg!(windows).then(|| prefix.to_lowercase());

    cancel.check()?;
    let mut matches = Vec::new();
    for entry in std::fs::read_dir(directory)? {
        cancel.check()?;
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !folded_prefix.as_ref().map_or_else(
            || name.starts_with(prefix),
            |prefix| name.to_lowercase().starts_with(prefix),
        ) || name.contains(['\r', '\n'])
        {
            continue;
        }
        let index = matches.partition_point(|item: &String| item.as_str() < name);
        if index == LIMIT
            || !entry
                .file_type()
                .is_ok_and(|kind| kind.is_dir() || kind.is_symlink() && entry.path().is_dir())
        {
            continue;
        }
        if matches.len() == LIMIT {
            matches.pop();
        }
        matches.insert(index, name.to_owned());
    }
    Ok(matches
        .into_iter()
        .map(|name| format!("{parent}{name}{separator}"))
        .collect())
}

impl Engine {
    /// Install a startup directory already resolved by a filesystem worker.
    pub fn apply_initial_directory(&mut self, side: Side, path: PathBuf) {
        self.tab_mut(side)
            .set_initial_location(Location::Directory(path));
        self.start_scans();
    }

    pub fn request_initial_directory(&mut self, side: Side, path: PathBuf) {
        let intent = Intent {
            lock: TabLock::Normal,
            focus: None,
            open_tab: false,
            background: false,
            path,
            peer: None,
            quiet: true,
            startup: true,
        };
        let _ = self.submit_navigation(side, intent, |intent, cancel| {
            cancel.check()?;
            if !intent.path.is_dir() {
                return Ok(None);
            }
            cancel.check()?;
            intent
                .path
                .canonicalize()
                .map(|path| Some(Destination::Path(Location::Directory(path))))
        });
    }

    fn resolve_path(&self, side: Side, path: &Path) -> PathBuf {
        resolve_path(self.tab(side).base(), &self.home, path)
    }

    fn capture_peer(&self, side: Side, path: Option<PathBuf>) -> Peer {
        let tab = self.tab(side.other());
        Peer {
            tab: tab.id,
            revision: tab.nav_revision,
            path,
        }
    }

    pub(super) fn navigate(
        &mut self,
        side: Side,
        path: &Path,
        new_tab: bool,
        background: bool,
        linked: bool,
    ) -> io::Result<()> {
        let peer = (self.settings.linked && linked && !background && !new_tab)
            .then(|| self.capture_peer(side, None));
        self.request_path(side, path, new_tab, background, peer, true, false)
    }

    pub(super) fn follow_document_link(
        &mut self,
        side: Side,
        document: &Path,
        destination: &str,
    ) -> io::Result<()> {
        if self
            .tab(side)
            .current()
            .is_none_or(|entry| entry.path != document || entry.archive.is_some())
        {
            return Ok(());
        }
        let relative = document_image::relative_path(destination).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected a relative file link within the document folder",
            )
        })?;
        let root = document
            .parent()
            .ok_or_else(|| io::Error::other("No document folder"))?
            .to_owned();
        let target = root.join(&relative);
        let folder = target
            .parent()
            .ok_or_else(|| io::Error::other("No link target folder"))?
            .to_owned();
        self.submit_reveal(side, folder, false, move |intent, cancel| {
            cancel.check()?;
            let root = root.canonicalize()?;
            let file = document_image::open_document_file(&root, &relative).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("Cannot follow {}: {error}", crate::path_label(&relative)),
                )
            })?;
            if !file.metadata()?.is_file() {
                return Err(io::Error::other(
                    "Document link target is not a regular file",
                ));
            }
            cancel.check()?;
            let parent = intent.path.canonicalize()?;
            if !parent.starts_with(&root) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Document link leaves its folder",
                ));
            }
            resolve_reveal(Location::Directory(parent), &target, false, true, cancel)
        })?;
        self.tab_mut(side).pending_link_source = Some(document.to_owned());
        Ok(())
    }

    pub(super) fn reveal(
        &mut self,
        side: Side,
        hit: search::Hit,
        background: bool,
        preview: bool,
    ) -> io::Result<()> {
        let target = hit.display_path();
        let parent = target
            .parent()
            .ok_or_else(|| io::Error::other("No containing directory"))?
            .to_owned();
        self.submit_reveal(side, parent, background, move |intent, cancel| {
            let location = validate_path(&intent.path, cancel)?;
            resolve_reveal(location, &target, hit.member.is_some(), preview, cancel)
        })
    }

    fn submit_reveal(
        &mut self,
        side: Side,
        path: PathBuf,
        background: bool,
        validate: impl FnOnce(&Intent, &Cancellation) -> io::Result<Option<Destination>>
        + Send
        + 'static,
    ) -> io::Result<()> {
        if !background {
            self.focus_revision += 1;
        }
        let intent = Intent {
            lock: self.tab(side).saved.lock,
            focus: (!background).then_some(self.focus_revision),
            open_tab: background,
            background,
            path,
            peer: None,
            quiet: false,
            startup: false,
        };
        self.submit_navigation(side, intent, validate)
    }

    pub(super) fn navigate_without_focus(&mut self, side: Side, path: &Path) -> io::Result<()> {
        self.request_path(side, path, false, false, None, false, false)
    }

    pub(super) fn navigate_bookmark(
        &mut self,
        side: Side,
        path: &Path,
        opposite: Option<PathBuf>,
    ) -> io::Result<()> {
        let peer = opposite.map(|opposite| {
            self.capture_peer(side, Some(self.resolve_path(side.other(), &opposite)))
        });
        self.request_path(side, path, false, false, peer, true, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn request_path(
        &mut self,
        side: Side,
        path: &Path,
        open_tab: bool,
        background: bool,
        peer: Option<Peer>,
        focus: bool,
        linked_directory: bool,
    ) -> io::Result<()> {
        if focus && !background {
            self.focus_revision += 1;
        }
        let intent = Intent {
            lock: self.tab(side).saved.lock,
            focus: (focus && !background).then_some(self.focus_revision),
            open_tab,
            background,
            path: self.resolve_path(side, path),
            peer,
            quiet: linked_directory,
            startup: false,
        };
        self.submit_navigation(side, intent, move |intent, cancel| {
            if linked_directory {
                validate_directory(&intent.path, cancel)
                    .map(|location| location.map(Destination::Path))
            } else {
                validate_path(&intent.path, cancel)
                    .map(|location| Some(Destination::Path(location)))
            }
        })
    }

    pub(super) fn request_history(
        &mut self,
        side: Side,
        exact: Option<usize>,
        backwards: bool,
    ) -> io::Result<()> {
        let tab = self.tab(side);
        let range: Box<dyn Iterator<Item = usize>> = if let Some(index) = exact {
            Box::new(std::iter::once(index))
        } else if backwards {
            Box::new((0..tab.history_index).rev())
        } else {
            Box::new(tab.history_index + 1..tab.history.len())
        };
        let candidates: Vec<_> = range
            .filter_map(|index| {
                let location = &tab.history.get(index)?.location;
                if exact.is_none() && location == tab.location() {
                    return None;
                }
                let (path, archive) = match location {
                    Location::Archive { file, .. } => (file.as_path(), true),
                    _ => (location.base(), false),
                };
                Some((index, path.to_owned(), archive))
            })
            .collect();
        let Some((index, path, _)) = candidates.first() else {
            self.tab_mut(side).cancel_navigation();
            return Ok(());
        };
        let preview = match &tab.history[*index].location {
            Location::Directory(path) if tab.location() != &tab.history[*index].location => {
                Some(path.clone())
            }
            _ => None,
        };
        self.focus_revision += 1;
        let intent = Intent {
            lock: self.tab(side).saved.lock,
            focus: Some(self.focus_revision),
            open_tab: false,
            background: false,
            path: path.clone(),
            peer: None,
            quiet: false,
            startup: false,
        };
        self.submit_navigation(side, intent, move |_, cancel| {
            for (index, path, archive) in candidates {
                cancel.check()?;
                if if archive {
                    path.is_file()
                } else {
                    path.is_dir()
                } {
                    return Ok(Some(Destination::History(index)));
                }
            }
            if exact.is_some() {
                Err(io::Error::other("This history location is unavailable"))
            } else {
                Ok(None)
            }
        })?;
        self.tab_mut(side).cached_history = preview;
        Ok(())
    }

    fn submit_navigation(
        &mut self,
        side: Side,
        intent: Intent,
        validate: impl FnOnce(&Intent, &Cancellation) -> io::Result<Option<Destination>>
        + Send
        + 'static,
    ) -> io::Result<()> {
        let independent = intent.open_tab && intent.background;
        let key = if independent {
            self.ids += 1;
            Key {
                tab: self.tab(side).id,
                revision: self.ids,
                independent,
            }
        } else {
            let tab = self.tab_mut(side);
            tab.cancel_navigation();
            tab.pending_navigation = Some(intent.path.clone());
            Key {
                tab: tab.id,
                revision: tab.nav_revision,
                independent,
            }
        };
        self.retain_navigation();
        let reserve = if independent { 2 } else { 0 };
        if self
            .navigation
            .pool
            .submit_reserving(key, reserve, move |cancel| {
                let result = validate(&intent, cancel);
                (intent, result)
            })
        {
            Ok(())
        } else {
            if !independent {
                self.tab_mut(side).cancel_navigation();
            }
            Err(io::Error::other("Too many pending navigation requests"))
        }
    }

    pub(super) fn retain_navigation(&mut self) {
        let active = self.panes.each_ref().map(|pane| pane.tab().id);
        for pane in &mut self.panes {
            for tab in &mut pane.tabs {
                if !active.contains(&tab.id) && tab.pending_navigation.is_some() {
                    tab.cancel_navigation();
                }
            }
        }
        self.navigation.pool.retain(|key| {
            self.panes.iter().any(|pane| {
                if key.independent {
                    pane.tabs.iter().any(|tab| tab.id == key.tab)
                } else {
                    let tab = pane.tab();
                    tab.id == key.tab && tab.nav_revision == key.revision
                }
            })
        });
    }

    pub(super) fn install_navigation(&mut self) {
        for (key, (mut intent, result)) in self.navigation.pool.drain() {
            let Some(side) = Side::ALL.into_iter().find(|&side| {
                let pane = self.pane(side);
                if key.independent {
                    pane.tabs.iter().any(|tab| tab.id == key.tab)
                } else {
                    let tab = pane.tab();
                    tab.id == key.tab && tab.nav_revision == key.revision
                }
            }) else {
                continue;
            };
            if !key.independent {
                let tab = self.tab_mut(side);
                tab.pending_navigation = None;
                tab.cached_history = None;
                if let Some(source) = tab.pending_link_source.take() {
                    if tab.current().is_none_or(|entry| entry.path != source) {
                        continue;
                    }
                    if let Ok(Some(Destination::Reveal { location, path, .. })) = &result {
                        // Moving the cursor within a listing must preserve its marks.
                        if tab.location() == location {
                            if tab.visible_position(path).is_some() {
                                tab.pending_reveal = Some((path.clone(), true));
                            } else {
                                self.notice = Some(format!(
                                    "Target is unavailable or excluded: {}",
                                    crate::path_label(path)
                                ));
                            }
                            continue;
                        }
                        // Keep a marked listing available when leaving its directory.
                        intent.open_tab = !tab.selected.is_empty();
                    }
                }
            }
            match result {
                Ok(Some(destination)) => {
                    if !key.independent {
                        self.tab_mut(side).deferred_recovery = None;
                    }
                    self.commit_navigation(side, intent, destination);
                }
                Err(error) if !intent.quiet => self.notice = Some(error.to_string()),
                _ => {}
            }
        }
    }

    pub(super) fn finish_reveals(&mut self) {
        for side in Side::ALL {
            let tab = self.tab_mut(side);
            let Some((path, _)) = tab.pending_reveal.as_ref() else {
                continue;
            };
            let visible = tab.visible_position(path).is_some();
            if !visible
                && (tab.busy()
                    || tab.dirty
                    || (tab.installed_view.is_none() && tab.error.is_none()))
            {
                continue;
            }
            let (path, preview) = tab.pending_reveal.take().unwrap();
            if visible {
                tab.select(&path, Select::Cursor, false);
                tab.cursor_restored = true;
                if preview && self.settings.active == side {
                    self.revealed_preview = Some(side);
                }
            } else {
                tab.cursor = None;
                tab.cursor_position = None;
                self.notice = Some(format!(
                    "Target is unavailable or excluded: {}",
                    crate::path_label(&path)
                ));
            }
        }
    }

    fn commit_navigation(&mut self, side: Side, intent: Intent, destination: Destination) {
        if intent.startup {
            if let Destination::Path(location) = destination {
                self.tab_mut(side).set_initial_location(location);
            }
            return;
        }
        let tab = self.tab(side);
        let previous = tab.base().to_owned();
        let before = tab.location();
        let (location, history, reveal) = match destination {
            Destination::Path(location) => (location, None, None),
            Destination::History(index) => (tab.history[index].location.clone(), Some(index), None),
            Destination::Reveal {
                location,
                path,
                hidden,
                preview,
            } => {
                let options = view_options(&self.settings, &self.ignore, tab);
                if !options.shown_name(&display_name(&path), hidden) {
                    self.notice = Some(format!(
                        "Target is excluded by panel visibility settings: {}",
                        crate::path_label(&path)
                    ));
                    return;
                }
                (location, None, Some((path, preview)))
            }
        };
        let changed = &location != before;
        let parent_focus =
            reveal
                .as_ref()
                .map(|(path, _)| path.clone())
                .or_else(|| match &location {
                    Location::Directory(path) if history.is_some() => {
                        tab.entry_in_parent(path).map(Path::to_owned)
                    }
                    Location::Directory(path) => tab
                        .entry_in_parent(&intent.path)
                        .or_else(|| tab.entry_in_parent(path))
                        .and_then(Path::file_name)
                        .map(|name| path.join(name)),
                    Location::Archive { file, folder } => match before {
                        Location::Archive {
                            file: previous_file,
                            folder: previous_folder,
                        } if previous_file == file && previous_folder.parent() == Some(folder) => {
                            Some(file.join(previous_folder))
                        }
                        _ => None,
                    },
                    _ => None,
                });
        let locked = matches!(intent.lock, TabLock::Locked | TabLock::NewTab);
        let opens_tab = intent.open_tab
            || (locked
                && changed
                && (location.base() != previous
                    || matches!(location, Location::Archive { .. })
                    || matches!(before, Location::Archive { .. })));
        let can_focus = intent.focus == Some(self.focus_revision);
        let entered_via = history.map_or_else(
            || matches!(location, Location::Directory(_)).then(|| intent.path.clone()),
            |index| tab.history[index].entered_via.clone(),
        );
        let peer_path = intent.peer.and_then(|peer| {
            let other = self.tab(side.other());
            if other.id != peer.tab
                || other.nav_revision != peer.revision
                || other.pending_navigation.is_some()
            {
                return None;
            }
            if let Some(path) = peer.path {
                return Some((path, false));
            }
            let Location::Directory(path) = &location else {
                return None;
            };
            if opens_tab
                || !self.settings.linked
                || matches!(other.location(), Location::Archive { .. })
            {
                return None;
            }
            if previous.parent() == Some(path) {
                other.base().parent().map(|path| (path.to_owned(), true))
            } else {
                path.strip_prefix(&previous)
                    .ok()
                    .map(|suffix| (other.base().join(suffix), true))
            }
        });
        let tab = if opens_tab {
            let mut saved = default_tab(location.base().to_owned());
            if history.is_none() || matches!(location, Location::Archive { .. }) {
                saved.location = location;
            }
            let index = self.pane(side).tabs.len();
            self.add_tab(side, saved, true);
            if !intent.background {
                if can_focus {
                    self.switch_tab(side, index);
                } else if intent.focus.is_none() {
                    self.select_tab(side, index);
                }
            }
            &mut self.pane_mut(side).tabs[index]
        } else {
            if can_focus {
                self.settings.active = side;
            }
            let tab = self.tab_mut(side);
            if changed
                && let Some(path) = tab
                    .pending_cursor
                    .as_ref()
                    .or_else(|| tab.current().map(|entry| &entry.path))
            {
                let position = (tab.location().clone(), path.clone());
                tab.recent_cursors
                    .retain(|(location, _)| location != &position.0);
                if tab.recent_cursors.len() == 128 {
                    tab.recent_cursors.remove(0);
                }
                tab.recent_cursors.push(position);
            }
            if let Some(index) = history {
                tab.history_index = index;
            }
            tab.set_location(location, history.is_none());
            tab
        };
        tab.pending_reveal = reveal;
        if !intent.background || opens_tab {
            let parent_focus = parent_focus.or_else(|| {
                tab.recent_cursors
                    .iter()
                    .find(|(location, _)| changed && location == tab.location())
                    .map(|(_, path)| path.clone())
            });
            if let Some((path, position)) = parent_focus
                .as_ref()
                .and_then(|path| tab.visible_position(path).map(|position| (path, position)))
            {
                tab.cursor = Some(path.clone());
                tab.cursor_position = Some(position);
                tab.cursor_restored = true;
            }
            tab.pending_cursor = parent_focus;
        }
        if opens_tab || history.is_none() && changed {
            tab.history[tab.history_index].entered_via = entered_via;
        }
        if let Some((path, linked_directory)) = peer_path {
            let _ = self.request_path(
                side.other(),
                &path,
                false,
                false,
                None,
                false,
                linked_directory,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(engine: &mut Engine, done: impl Fn(&Engine) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(engine) {
            engine.poll();
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
    }

    fn document_fixture() -> (tempfile::TempDir, Engine, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for name in ["start.md", "target.md", "other.md"] {
            std::fs::write(root.join(name), "test").unwrap();
        }
        std::fs::create_dir(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/next.md"), "test").unwrap();
        let mut engine = Engine::new(
            root.clone(),
            [root.clone(), root.clone()],
            Settings::default(),
            || {},
        );
        wait(&mut engine, |e| !e.tab(Side::Left).busy());
        engine.dispatch(Command::Select(
            Side::Left,
            root.join("start.md"),
            Select::Cursor,
        ));
        (dir, engine, root)
    }

    #[test]
    fn document_link_preserves_marks() {
        let (_dir, mut engine, root) = document_fixture();
        engine.dispatch(Command::MarkAll(Side::Left));
        let marked = engine.tab(Side::Left).selected.clone();
        assert!(!marked.is_empty());
        engine.dispatch(Command::FollowDocumentLink {
            side: Side::Left,
            document: root.join("start.md"),
            destination: "target.md".into(),
        });
        wait(&mut engine, |e| !e.tab(Side::Left).busy());
        assert_eq!(
            engine.tab(Side::Left).current().unwrap().path,
            root.join("target.md")
        );
        assert_eq!(engine.tab(Side::Left).selected, marked);
        engine.dispatch(Command::FollowDocumentLink {
            side: Side::Left,
            document: root.join("target.md"),
            destination: "docs/next.md".into(),
        });
        wait(&mut engine, |e| !e.tab(Side::Left).busy());
        assert_eq!(
            engine.tab(Side::Left).current().unwrap().path,
            root.join("docs/next.md")
        );
        assert_eq!(engine.pane(Side::Left).tabs[0].selected, marked);
    }

    #[test]
    fn document_link_yields_to_newer_selection_before_poll() {
        let (_dir, mut engine, root) = document_fixture();
        engine.dispatch(Command::FollowDocumentLink {
            side: Side::Left,
            document: root.join("start.md"),
            destination: "docs/next.md".into(),
        });
        engine.dispatch(Command::Select(
            Side::Left,
            root.join("other.md"),
            Select::Cursor,
        ));
        wait(&mut engine, |e| !e.tab(Side::Left).busy());
        engine.poll();
        assert_eq!(
            engine.tab(Side::Left).current().unwrap().path,
            root.join("other.md")
        );
        assert_eq!(engine.take_revealed_preview(), None);
    }
    #[test]
    fn follows_local_document_links_in_the_source_pane() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let sub = root.join("docs");
        std::fs::create_dir(&sub).unwrap();
        let source = root.join("start.md");
        let target = sub.join("Café notes.md");
        std::fs::write(&source, "").unwrap();
        std::fs::write(&target, "").unwrap();
        let mut engine = Engine::new(
            root.clone(),
            [root.clone(), root.clone()],
            Settings::default(),
            || {},
        );
        wait(&mut engine, |e| !e.tab(Side::Left).busy());
        engine.dispatch(Command::Select(Side::Left, source.clone(), Select::Cursor));
        assert_eq!(engine.tab(Side::Left).current().unwrap().path, source);
        let follow = |engine: &mut Engine, destination: &str| {
            engine.dispatch(Command::FollowDocumentLink {
                side: Side::Left,
                document: source.clone(),
                destination: destination.into(),
            });
            wait(engine, |e| !e.tab(Side::Left).busy());
        };
        follow(&mut engine, "docs/missing.md");
        assert_eq!(engine.tab(Side::Left).current().unwrap().path, source);
        for invalid in [
            "https://example.com/notes.md",
            "docs/%2e%2e/../outside.md",
            "#heading",
        ] {
            follow(&mut engine, invalid);
            assert_eq!(engine.tab(Side::Left).current().unwrap().path, source);
        }
        follow(&mut engine, "docs/Caf%C3%A9%20notes.md");
        assert_eq!(engine.tab(Side::Left).current().unwrap().path, target);
        assert_eq!(engine.tab(Side::Right).base(), root);
        assert_eq!(engine.take_revealed_preview(), Some(Side::Left));
    }

    fn gated(
        engine: &mut Engine,
        path: PathBuf,
        peer: Option<Peer>,
    ) -> (mpsc::Sender<()>, mpsc::Receiver<bool>) {
        let (release, gate) = mpsc::channel();
        let (started, starts) = mpsc::channel();
        let (finished, finishes) = mpsc::channel();
        engine.focus_revision += 1;
        engine
            .submit_navigation(
                Side::Left,
                Intent {
                    lock: TabLock::Normal,
                    focus: Some(engine.focus_revision),
                    open_tab: false,
                    background: false,
                    path,
                    peer,
                    quiet: false,
                    startup: false,
                },
                move |intent, token| {
                    started.send(()).unwrap();
                    gate.recv_timeout(Duration::from_secs(5)).unwrap();
                    finished.send(token.cancelled()).unwrap();
                    Ok(Some(Destination::Path(Location::Directory(
                        intent.path.clone(),
                    ))))
                },
            )
            .unwrap();
        starts.recv_timeout(Duration::from_secs(5)).unwrap();
        (release, finishes)
    }

    #[test]
    fn slow_validation_preserves_marks_and_newer_peer_navigation() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let [left, right] = [root.join("left"), root.join("right")];
        for path in [&left, &right] {
            std::fs::create_dir_all(path.join("child")).unwrap();
        }
        std::fs::create_dir(right.join("newer")).unwrap();
        std::fs::write(left.join("marked.txt"), "marked").unwrap();
        let mut engine = Engine::new(
            root,
            [left.clone(), right.clone()],
            Settings::default(),
            || {},
        );
        wait(&mut engine, |e| {
            Side::ALL.into_iter().all(|side| !e.tab(side).busy())
        });
        engine.dispatch(Command::MarkAll(Side::Left));
        engine.settings.linked = true;
        let peer = engine.capture_peer(Side::Left, None);
        let (release, finish) = gated(&mut engine, left.join("child"), Some(peer));
        assert_eq!(engine.tab(Side::Left).base(), left);
        assert_eq!(engine.tab(Side::Left).selected_bytes(), 6);
        engine.dispatch(Command::Navigate {
            side: Side::Right,
            path: "newer".into(),
            new_tab: false,
            background: false,
        });
        wait(&mut engine, |e| !e.tab(Side::Right).busy());
        release.send(()).unwrap();
        assert!(!finish.recv_timeout(Duration::from_secs(5)).unwrap());
        wait(&mut engine, |e| !e.tab(Side::Left).busy());
        assert_eq!(engine.tab(Side::Right).base(), right.join("newer"));
        assert_eq!(engine.settings.active, Side::Right);
        assert_eq!(engine.tab(Side::Left).base(), left.join("child"));
    }

    #[test]
    fn newer_failure_cancels_old_success_and_restore_invalidates_intent() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let older = root.join("older");
        std::fs::create_dir(&older).unwrap();
        let mut engine = Engine::new(
            root.clone(),
            [root.clone(), root.clone()],
            Settings::default(),
            || {},
        );
        let (release, finish) = gated(&mut engine, older.clone(), None);
        engine.dispatch(Command::Navigate {
            side: Side::Left,
            path: "missing".into(),
            new_tab: false,
            background: false,
        });
        wait(&mut engine, |e| !e.tab(Side::Left).busy());
        assert!(
            engine
                .notice
                .as_ref()
                .is_some_and(|s| s.contains("missing"))
        );
        assert_eq!(engine.tab(Side::Left).history().count(), 1);
        release.send(()).unwrap();
        assert!(finish.recv_timeout(Duration::from_secs(5)).unwrap());
        let (release, finish) = gated(&mut engine, older, None);
        let old_id = engine.tab(Side::Left).id;
        engine.dispatch(Command::RestoreTabs(engine.snapshot().panes));
        release.send(()).unwrap();
        assert!(finish.recv_timeout(Duration::from_secs(5)).unwrap());
        wait(&mut engine, |e| !e.tab(Side::Left).busy());
        assert_ne!(engine.tab(Side::Left).id, old_id);
        assert_eq!(engine.tab(Side::Left).base(), root);
    }

    #[test]
    fn closing_a_tab_and_overlapping_history_cannot_commit_obsolete_requests() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let child = root.join("child");
        std::fs::create_dir(&child).unwrap();
        let mut engine = Engine::new(
            root.clone(),
            [root.clone(), root.clone()],
            Settings::default(),
            || {},
        );
        let side = Side::Left;
        engine.dispatch(Command::NewTab(side));
        let (release, finish) = gated(&mut engine, child.clone(), None);
        engine.dispatch(Command::CloseTab(side, 1));
        release.send(()).unwrap();
        assert!(finish.recv_timeout(Duration::from_secs(5)).unwrap());
        wait(&mut engine, |engine| !engine.tab(side).busy());
        assert_eq!(engine.pane(side).tabs.len(), 1);
        assert_eq!(engine.tab(side).base(), root);
        engine.dispatch(Command::Navigate {
            side,
            path: child.clone(),
            new_tab: false,
            background: false,
        });
        wait(&mut engine, |engine| !engine.tab(side).busy());

        // Forward at the committed history tip supersedes the uncommitted Back.
        engine.dispatch(Command::Back(side));
        assert!(engine.tab(side).pending_navigation().is_some());
        engine.dispatch(Command::Forward(side));
        wait(&mut engine, |engine| !engine.tab(side).busy());
        assert_eq!(engine.tab(side).base(), child);
        assert_eq!(engine.tab(side).history().count(), 2);
        engine.dispatch(Command::Back(side));
        wait(&mut engine, |engine| !engine.tab(side).busy());
        assert_eq!(engine.tab(side).base(), root);
        assert!(engine.tab(side).can_forward());
    }

    #[test]
    fn startup_directory_validation_keeps_independent_fallbacks_and_no_extra_history() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let folder = root.join("valid");
        std::fs::create_dir(&folder).unwrap();
        let mut engine = Engine::new(
            root.clone(),
            [root.clone(), root.clone()],
            Settings::default(),
            || {},
        );
        engine.request_initial_directory(Side::Left, folder.clone());
        engine.request_initial_directory(Side::Right, root.join("missing"));
        wait(&mut engine, |engine| {
            Side::ALL.into_iter().all(|side| !engine.tab(side).busy())
        });
        assert_eq!(engine.tab(Side::Left).base(), folder);
        assert_eq!(engine.tab(Side::Left).saved.home, folder);
        assert!(!engine.tab(Side::Left).can_back());
        assert_eq!(engine.tab(Side::Right).base(), root);
        assert!(engine.notice.is_none());
    }
    #[test]
    fn review_matching_locked_pane_selects_the_destination_without_stealing_focus() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let left = root.join("left");
        let right = root.join("right");
        for path in [&left, &right] {
            std::fs::create_dir(path).unwrap();
        }
        let mut engine = Engine::new(
            root,
            [left.clone(), right.clone()],
            Settings::default(),
            || {},
        );
        engine.dispatch(Command::LockTab(Side::Right, 0, TabLock::Locked));
        engine.dispatch(Command::MatchPanes);
        wait(&mut engine, |e| {
            Side::ALL.into_iter().all(|side| !e.tab(side).busy())
        });
        assert_eq!(engine.pane(Side::Right).tabs.len(), 2);
        assert_eq!(engine.tab(Side::Right).base(), left);
        assert_eq!(engine.pane(Side::Right).tabs[0].base(), right);
        assert_eq!(engine.settings.active, Side::Left);
    }

    #[test]
    fn review_paired_bookmark_selects_the_new_tab_in_a_locked_peer() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let left = root.join("left");
        let right = root.join("right");
        std::fs::create_dir(&left).unwrap();
        std::fs::create_dir(&right).unwrap();
        let mut engine = Engine::new(
            root.clone(),
            [root.clone(), root],
            Settings::default(),
            || {},
        );
        engine.dispatch(Command::LockTab(Side::Right, 0, TabLock::NewTab));
        engine.dispatch(Command::AddBookmark(Bookmark {
            name: "Pair".into(),
            path: left.clone(),
            opposite: Some(right.clone()),
            group: String::new(),
        }));
        engine.dispatch(Command::OpenBookmark(0));
        wait(&mut engine, |e| {
            Side::ALL.into_iter().all(|side| !e.tab(side).busy())
        });
        assert_eq!(engine.tab(Side::Left).base(), left);
        assert_eq!(engine.tab(Side::Right).base(), right);
        assert_eq!(engine.settings.active, Side::Left);
    }

    #[test]
    fn review_linked_directory_navigation_does_not_open_a_peer_archive() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let left = root.join("left");
        let right = root.join("right");
        std::fs::create_dir_all(left.join("reports.zip")).unwrap();
        std::fs::create_dir(&right).unwrap();
        std::fs::write(right.join("reports.zip"), []).unwrap();
        let mut engine = Engine::new(
            root,
            [left.clone(), right.clone()],
            Settings {
                linked: true,
                ..Settings::default()
            },
            || {},
        );
        engine.dispatch(Command::Navigate {
            side: Side::Left,
            path: "reports.zip".into(),
            new_tab: false,
            background: false,
        });
        wait(&mut engine, |e| {
            Side::ALL.into_iter().all(|side| !e.tab(side).busy())
        });
        assert_eq!(engine.tab(Side::Left).base(), left.join("reports.zip"));
        assert_eq!(
            engine.tab(Side::Right).location(),
            &Location::Directory(right.clone())
        );

        engine.dispatch(Command::Navigate {
            side: Side::Right,
            path: "reports.zip".into(),
            new_tab: false,
            background: false,
        });
        wait(&mut engine, |e| !e.tab(Side::Right).busy());
        assert!(
            matches!(engine.tab(Side::Right).location(), Location::Archive { file, .. } if file == &right.join("reports.zip"))
        );
    }

    #[test]
    fn review_scan_recovery_waits_for_navigation_and_only_applies_on_failure() {
        for valid in [true, false] {
            let fixture = tempfile::tempdir().unwrap();
            let root = fixture.path().canonicalize().unwrap();
            let current = root.join("current");
            let next = root.join("next");
            std::fs::create_dir(&current).unwrap();
            std::fs::write(current.join("marked.txt"), "selected").unwrap();
            if valid {
                std::fs::create_dir(&next).unwrap();
            }
            let mut engine = Engine::new(
                root.clone(),
                [current.clone(), root.clone()],
                Settings::default(),
                || {},
            );
            let side = Side::Left;
            wait(&mut engine, |e| !e.tab(side).busy());
            engine.dispatch(Command::MarkAll(side));

            let (release, gate) = mpsc::channel();
            engine
                .submit_navigation(
                    side,
                    Intent {
                        lock: TabLock::Normal,
                        focus: None,
                        open_tab: false,
                        background: false,
                        path: next.clone(),
                        peer: None,
                        quiet: false,
                        startup: false,
                    },
                    move |intent, cancel| {
                        gate.recv_timeout(Duration::from_secs(5)).unwrap();
                        validate_path(&intent.path, cancel)
                            .map(|path| Some(Destination::Path(path)))
                    },
                )
                .unwrap();
            std::fs::remove_dir_all(&current).unwrap();
            engine.dispatch(Command::Refresh);
            wait(&mut engine, |e| !e.tab(side).loading);
            assert_eq!(engine.tab(side).pending_navigation(), Some(next.as_path()));
            assert_eq!(engine.tab(side).base(), current);
            assert_eq!(engine.tab(side).marked_count(), 1);
            release.send(()).unwrap();
            wait(&mut engine, |e| !e.tab(side).busy());
            assert_eq!(engine.tab(side).base(), if valid { next } else { root });
        }
    }

    #[test]
    fn path_completion_resolves_parents_and_returns_only_matching_folders() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let base = root.join("base");
        let home = root.join("home");
        let folder = home.join("reports");
        std::fs::create_dir_all(folder.join("April notes")).unwrap();
        std::fs::create_dir(folder.join("August")).unwrap();
        std::fs::write(folder.join("April.txt"), "").unwrap();
        std::fs::create_dir(&base).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(folder.join("April notes"), folder.join("April link")).unwrap();

        let cancel = Cancellation::default();
        let absolute = format!(
            "{}{sep}Ap",
            crate::path_label(&folder),
            sep = std::path::MAIN_SEPARATOR
        );
        for input in [absolute.as_str(), "~/reports/Ap", "../home/reports/Ap"] {
            let matches = complete_directory_path(&base, &home, input, &cancel).unwrap();
            let (parent, _) = input.rsplit_once(std::path::is_separator).unwrap();
            let separator = input
                .chars()
                .rev()
                .find(|&ch| std::path::is_separator(ch))
                .unwrap();
            let expected = format!("{parent}{separator}April notes{separator}");
            assert_eq!(matches.last(), Some(&expected));
            #[cfg(unix)]
            assert_eq!(matches, [format!("{parent}/April link/"), expected]);
            #[cfg(not(unix))]
            assert_eq!(matches, [expected]);
        }

        for i in (0..12).rev() {
            std::fs::create_dir(base.join(format!("item-{i:02}"))).unwrap();
        }
        let matches = complete_directory_path(&base, &home, "item-", &cancel).unwrap();
        assert_eq!(matches.len(), 8);
        assert_eq!(matches[7], format!("item-07{}", std::path::MAIN_SEPARATOR));
        assert!(
            complete_directory_path(&base, &home, "other", &cancel)
                .unwrap()
                .is_empty()
        );
        assert!(complete_directory_path(&base, &home, "missing/other", &cancel).is_err());
        cancel.cancel();
        assert_eq!(
            complete_directory_path(&base, &home, "item-", &cancel)
                .unwrap_err()
                .kind(),
            io::ErrorKind::Interrupted
        );
    }
}
